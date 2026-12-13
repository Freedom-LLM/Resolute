use std::cell::RefCell;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

#[cfg(test)]
thread_local! {
    static BOUND: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::from_secs(1800)) };
    static CLOCK: RefCell<Option<TestClock>> = const { RefCell::new(None) };
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct TestClock(Arc<Mutex<Duration>>);

#[cfg(test)]
impl TestClock {
    pub(crate) fn advance(&self, by: Duration) { *self.0.lock().unwrap_or_else(|why| why.into_inner()) += by; }
    pub(crate) fn elapsed(&self) -> Duration { *self.0.lock().unwrap_or_else(|why| why.into_inner()) }
}

#[cfg(test)]
pub(crate) struct TestTicker { running: Arc<AtomicBool>, worker: Option<std::thread::JoinHandle<()>> }
#[cfg(test)]
impl TestTicker {
    pub(crate) fn stop(mut self) { self.finish(); }
    fn finish(&mut self) { self.running.store(false, Ordering::SeqCst); if let Some(worker) = self.worker.take() { let _ = worker.join(); } }
}
#[cfg(test)]
impl Drop for TestTicker { fn drop(&mut self) { self.finish(); } }
#[cfg(test)]
impl TestClock {
    pub(crate) fn ticking(&self) -> TestTicker {
        let running = Arc::new(AtomicBool::new(true)); let tick = running.clone(); let clock = self.clone();
        let worker = std::thread::spawn(move || {
            while tick.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
                if tick.load(Ordering::SeqCst) { clock.advance(Duration::from_millis(10)); }
            }
        });
        TestTicker { running, worker: Some(worker) }
    }
}

#[cfg(test)]
pub(crate) fn with_bound<T>(bound: Duration, run: impl FnOnce() -> T) -> T {
    struct Restore(Duration);
    impl Drop for Restore { fn drop(&mut self) { BOUND.with(|held| held.set(self.0)); } }
    let _restore = Restore(BOUND.with(|held| held.replace(bound)));
    run()
}

#[cfg(test)]
pub(crate) fn with_clock<T>(bound: Duration, clock: TestClock, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<TestClock>);
    impl Drop for Restore { fn drop(&mut self) { CLOCK.with(|held| { held.replace(self.0.take()); }); } }
    let _restore = Restore(CLOCK.with(|held| held.replace(Some(clock))));
    with_bound(bound, run)
}

#[derive(Clone)]
struct Clock {
    origin: Instant,
    pause: Arc<Mutex<ClockPause>>,
    #[cfg(test)]
    manual: Option<TestClock>,
}

#[derive(Default)]
struct ClockPause { depth: usize, total: Duration, started: Duration }

impl Clock {
    fn new() -> Self {
        Self { origin: Instant::now(), pause: Arc::new(Mutex::new(ClockPause::default())), #[cfg(test)] manual: CLOCK.with(|held| held.borrow().clone()) }
    }
    fn raw(&self) -> Duration {
        #[cfg(test)]
        if let Some(clock) = &self.manual { return clock.elapsed(); }
        self.origin.elapsed()
    }
    fn now(&self) -> Duration {
        let pause = self.pause.lock().unwrap_or_else(|why| why.into_inner());
        let raw = self.raw();
        raw.saturating_sub(pause.total).saturating_sub(if pause.depth == 0 { Duration::ZERO } else { raw.saturating_sub(pause.started) })
    }
    fn paused(&self) -> bool { self.pause.lock().unwrap_or_else(|why| why.into_inner()).depth != 0 }
}

struct Timing { last: Duration }

struct Activity {
    timing: Mutex<Timing>,
    clock: Clock,
    bound: Duration,
    canceled: Arc<AtomicBool>,
    expired: AtomicBool,
    finished: AtomicBool,
    parent: Option<Arc<Activity>>,
    upstream: Option<Arc<AtomicBool>>,
    session_cancel: Option<Arc<AtomicBool>>,
}

thread_local! { static ACTIVE: RefCell<Option<Arc<Activity>>> = const { RefCell::new(None) }; }

#[derive(Clone)]
pub(crate) struct Carried(Option<Arc<Activity>>);
pub(crate) struct Entered(Option<Arc<Activity>>);
pub(crate) fn carry() -> Carried { Carried(ACTIVE.with(|held| held.borrow().clone())) }
impl Carried { pub(crate) fn enter(self) -> Entered { Entered(ACTIVE.with(|held| held.replace(self.0))) } }
impl Drop for Entered { fn drop(&mut self) { ACTIVE.with(|held| { held.replace(self.0.take()); }); } }

fn inherited_expiry(activity: &Activity) -> bool {
    activity.parent.as_ref().is_some_and(|parent| parent.expired.load(Ordering::SeqCst) || inherited_expiry(parent))
}

fn expire(activity: &Activity) -> bool {
    let timing = activity.timing.lock().unwrap_or_else(|why| why.into_inner());
    if inherited_expiry(activity) || (!activity.clock.paused() && activity.clock.now().saturating_sub(timing.last) >= activity.bound) {
        activity.expired.store(true, Ordering::SeqCst);
        activity.canceled.store(true, Ordering::SeqCst);
    }
    activity.expired.load(Ordering::SeqCst)
}

pub(crate) struct Watch { activity: Arc<Activity>, previous: Option<Arc<Activity>>, worker: Option<std::thread::JoinHandle<()>> }
impl Watch {
    pub(crate) fn start(upstream: Option<Arc<AtomicBool>>) -> std::io::Result<Self> {
        #[cfg(test)]
        let bound = BOUND.with(std::cell::Cell::get);
        #[cfg(not(test))]
        let bound = Duration::from_secs(1800);
        let previous = ACTIVE.with(|held| held.borrow().clone());
        let clock = previous.as_ref().map(|parent| parent.clock.clone()).unwrap_or_else(Clock::new);
        let mut session_cancel = upstream.clone();
        let mut ancestor = previous.clone();
        while let Some(parent) = ancestor {
            if session_cancel.as_ref().is_some_and(|flag| Arc::ptr_eq(flag, &parent.canceled)) { session_cancel = parent.session_cancel.clone(); }
            ancestor = parent.parent.clone();
        }
        let activity = Arc::new(Activity {
            timing: Mutex::new(Timing { last: clock.now() }), clock, bound,
            canceled: Arc::new(AtomicBool::new(upstream.as_ref().is_some_and(|flag| flag.load(Ordering::SeqCst)))),
            expired: AtomicBool::new(false), finished: AtomicBool::new(false), parent: previous.clone(), upstream: upstream.clone(), session_cancel,
        });
        let watching = activity.clone();
        let worker = std::thread::Builder::new().name("turn-idle-watch".into()).spawn(move || {
            while !watching.finished.load(Ordering::SeqCst) {
                if stopped(&watching) {
                    watching.canceled.store(true, Ordering::SeqCst);
                    break;
                }
                if expire(&watching) { break; }
                std::thread::sleep(Duration::from_millis(25));
            }
        })?;
        ACTIVE.with(|held| { held.replace(Some(activity.clone())); });
        Ok(Self { activity, previous, worker: Some(worker) })
    }
    #[cfg(test)]
    pub(crate) fn cancellation(&self) -> Arc<AtomicBool> { self.activity.canceled.clone() }
    pub(crate) fn finish(mut self) -> bool { self.stop(); expire(&self.activity) }
    fn stop(&mut self) {
        self.activity.finished.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}
impl Drop for Watch {
    fn drop(&mut self) { self.stop(); ACTIVE.with(|held| { held.replace(self.previous.take()); }); }
}

pub(crate) fn foreground_cancellation(fallback: Option<Arc<AtomicBool>>) -> Option<Arc<AtomicBool>> {
    ACTIVE.with(|held| held.borrow().as_ref().map(|activity| activity.canceled.clone())).or(fallback)
}

pub(crate) fn session_cancellation(fallback: Option<Arc<AtomicBool>>) -> Option<Arc<AtomicBool>> {
    ACTIVE.with(|held| held.borrow().as_ref().map(|activity| activity.session_cancel.clone())).unwrap_or(fallback)
}

fn stopped(activity: &Activity) -> bool {
    if activity.canceled.load(Ordering::SeqCst) || activity.upstream.as_ref().is_some_and(|flag| flag.load(Ordering::SeqCst)) { return true; }
    activity.parent.as_ref().is_some_and(|parent| stopped(parent))
}

pub(crate) fn canceled() -> bool {
    ACTIVE.with(|held| held.borrow().as_ref().is_some_and(|activity| {
        if stopped(activity) { activity.canceled.store(true, Ordering::SeqCst); true } else { false }
    }))
}

pub(crate) fn progress() { progress_reporter()(); }
pub(crate) fn progress_reporter() -> impl Fn() + Clone {
    let activity = ACTIVE.with(|held| held.borrow().clone());
    move || {
        let mut activity = activity.clone();
        while let Some(current) = activity {
            if !current.finished.load(Ordering::SeqCst) {
                let mut timing = current.timing.lock().unwrap_or_else(|why| why.into_inner());
                let now = current.clock.now();
                if !current.clock.paused() && now.saturating_sub(timing.last) >= current.bound {
                    current.expired.store(true, Ordering::SeqCst);
                    current.canceled.store(true, Ordering::SeqCst);
                } else if !current.expired.load(Ordering::SeqCst) {
                    timing.last = now;
                }
            }
            activity = current.parent.clone();
        }
    }
}

pub(crate) struct Paused(Option<Clock>);
pub(crate) fn pause_for_operator(attended: bool) -> Paused {
    let clock = ACTIVE.with(|held| held.borrow().as_ref().map(|activity| activity.clock.clone())).filter(|_| attended);
    if let Some(clock) = &clock {
        let mut pause = clock.pause.lock().unwrap_or_else(|why| why.into_inner());
        if pause.depth == 0 { pause.started = clock.raw(); }
        pause.depth += 1;
    }
    Paused(clock)
}
impl Drop for Paused {
    fn drop(&mut self) {
        if let Some(clock) = &self.0 {
            let mut pause = clock.pause.lock().unwrap_or_else(|why| why.into_inner());
            pause.depth -= 1;
            if pause.depth == 0 { let waited = clock.raw().saturating_sub(pause.started); pause.total += waited; }
        }
    }
}

pub(crate) fn deadline() -> Option<Instant> {
    ACTIVE.with(|held| held.borrow().as_ref().and_then(|activity| {
        let timing = activity.timing.lock().unwrap_or_else(|why| why.into_inner());
        (!activity.clock.paused()).then(|| Instant::now() + activity.bound.saturating_sub(activity.clock.now().saturating_sub(timing.last)))
    }))
}

pub(crate) fn wait_deadline() -> Option<Instant> {
    ACTIVE.with(|held| held.borrow().as_ref().and_then(|activity| {
        let timing = activity.timing.lock().unwrap_or_else(|why| why.into_inner());
        if activity.clock.paused() { return None; }
        let margin = (activity.bound / 4).min(Duration::from_millis(100));
        Some(Instant::now() + activity.bound.saturating_sub(activity.clock.now().saturating_sub(timing.last)).saturating_sub(margin))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_keeps_its_own_session_stop_and_observes_its_parents_idle_stop() {
        let clock = TestClock::default();
        with_clock(Duration::from_millis(700), clock.clone(), || {
            let parent_stop = Arc::new(AtomicBool::new(false));
            let child_stop = Arc::new(AtomicBool::new(false));
            let parent = Watch::start(Some(parent_stop.clone())).unwrap();
            with_bound(Duration::from_secs(1800), || {
                let child = Watch::start(Some(child_stop.clone())).unwrap();
                assert!(Arc::ptr_eq(&session_cancellation(None).unwrap(), &child_stop));
                clock.advance(Duration::from_millis(701));
                assert!(expire(&parent.activity));
                for _ in 0..400 {
                    if child.cancellation().load(Ordering::SeqCst) { break; }
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(child.cancellation().load(Ordering::SeqCst), "a silent child did not observe its parent's idle stop");
                assert!(canceled());
                assert!(child.finish(), "the child lost its parent idle cause and would run ordinary background-job cleanup");
            });
            assert!(!parent_stop.load(Ordering::SeqCst));
            assert!(!child_stop.load(Ordering::SeqCst));
            assert!(parent.finish());
        });
    }

    #[test]
    fn an_attended_parent_question_pauses_a_running_childs_clock() {
        let clock = TestClock::default();
        with_clock(Duration::from_millis(700), clock.clone(), || {
            let parent = Watch::start(None).unwrap();
            let child = Watch::start(None).unwrap();
            let parent_scope = Carried(Some(parent.activity.clone())).enter();
            let question = pause_for_operator(true);
            clock.advance(Duration::from_secs(60));
            assert!(!expire(&child.activity));
            drop(question);
            drop(parent_scope);
            assert!(!child.finish());
            assert!(!parent.finish());
        });
    }

    #[test]
    fn background_flag_holders_do_not_keep_the_watch_thread_alive() {
        let upstream = Arc::new(AtomicBool::new(false));
        let watch = Watch::start(Some(upstream.clone())).unwrap();
        let held = watch.cancellation();
        let activity = Arc::downgrade(&watch.activity);
        assert!(!watch.finish());
        std::thread::sleep(Duration::from_millis(150));
        let ended = activity.upgrade().is_none();
        upstream.store(true, Ordering::SeqCst);
        drop(held);
        assert!(ended, "the finished turn left its watch thread forwarding cancellation to background holders");
    }

    #[test]
    fn an_attended_question_pauses_the_idle_clock_but_not_session_cancellation() {
        let clock = TestClock::default();
        let upstream = Arc::new(AtomicBool::new(false));
        with_clock(Duration::from_millis(700), clock.clone(), || {
            let watch = Watch::start(Some(upstream.clone())).unwrap();
            clock.advance(Duration::from_millis(500));
            let question = pause_for_operator(true);
            clock.advance(Duration::from_secs(60));
            assert!(!expire(&watch.activity));
            assert!(deadline().is_none());
            drop(question);
            clock.advance(Duration::from_millis(199));
            assert!(!expire(&watch.activity));
            upstream.store(true, Ordering::SeqCst);
            assert!(canceled(), "an attended question suppressed the operator's stop");
            assert!(!watch.finish());
        });
    }

    #[test]
    fn a_question_without_an_operator_does_not_pause_the_idle_clock() {
        let clock = TestClock::default();
        with_clock(Duration::from_millis(700), clock.clone(), || {
            let watch = Watch::start(None).unwrap();
            let _question = pause_for_operator(false);
            clock.advance(Duration::from_millis(701));
            assert!(watch.finish());
        });
    }

    #[test]
    fn the_default_clock_expires_on_real_elapsed_time() {
        with_bound(Duration::from_millis(20), || {
            let watch = Watch::start(None).unwrap();
            std::thread::sleep(Duration::from_millis(30));
            assert!(watch.finish());
        });
    }

    #[test]
    fn original_cancellation_is_seen_before_the_watch_thread_wakes() {
        let upstream = Arc::new(AtomicBool::new(false));
        let watch = Watch::start(Some(upstream.clone())).unwrap();
        upstream.store(true, Ordering::SeqCst);
        assert!(canceled());
        assert!(watch.cancellation().load(Ordering::SeqCst));
        assert!(!watch.finish());
    }

    #[test]
    fn a_childs_progress_keeps_its_parent_turn_alive() {
        let clock = TestClock::default();
        with_clock(Duration::from_millis(400), clock.clone(), || {
            let parent = Watch::start(None).unwrap();
            let scope = carry();
            let cancellation = parent.cancellation();
            std::thread::spawn(move || {
                let _scope = scope.enter();
                let child = Watch::start(Some(cancellation)).unwrap();
                for _ in 0..12 { clock.advance(Duration::from_millis(75)); progress(); }
                assert!(!child.finish());
            }).join().unwrap();
            assert!(!parent.finish(), "the parent ignored its progressing child");
        });
    }

    #[test]
    fn background_calls_keep_session_cancellation_after_the_turn_finishes() {
        let upstream = Arc::new(AtomicBool::new(false));
        let watch = Watch::start(Some(upstream.clone())).unwrap();
        let background = session_cancellation(Some(watch.cancellation())).unwrap();
        assert!(!watch.finish());
        std::thread::sleep(Duration::from_millis(150));
        upstream.store(true, Ordering::SeqCst);
        let by = Instant::now() + Duration::from_secs(2);
        while !background.load(Ordering::SeqCst) && Instant::now() < by { std::thread::sleep(Duration::from_millis(5)); }
        assert!(background.load(Ordering::SeqCst), "finishing the turn disconnected its background calls from the session's stop");
    }
}
