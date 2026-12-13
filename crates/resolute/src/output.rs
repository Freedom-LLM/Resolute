use std::io::Write;

pub fn stdout(arguments: std::fmt::Arguments<'_>) {
    #[cfg(test)]
    {
        std::print!("{arguments}");
    }
    #[cfg(not(test))]
    {
        let result = std::io::stdout().lock().write_fmt(arguments);
        finish_write(result);
    }
}

pub fn stderr(arguments: std::fmt::Arguments<'_>) {
    #[cfg(test)]
    {
        std::eprint!("{arguments}");
    }
    #[cfg(not(test))]
    {
        let message = std::fmt::format(arguments);
        let delivered = diagnostic_to(message.as_bytes(), std::io::stderr().lock(), |message| std::io::stdout().lock().write_all(message).is_ok());
        if !delivered { DELIVERY_FAILED.store(true, std::sync::atomic::Ordering::SeqCst); }
    }
}

std::thread_local! { static WHAT_THE_ACT_TOLD: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) }; }

struct ActTelling(Option<Vec<String>>);

impl Drop for ActTelling {
    fn drop(&mut self) {
        let outer = self.0.take();
        WHAT_THE_ACT_TOLD.with(|held| *held.borrow_mut() = outer);
    }
}

pub fn tell_whoever_acted(said: &str) {
    let held_for_the_act = WHAT_THE_ACT_TOLD.with(|held| held.borrow_mut().as_mut().map(|told| told.push(said.to_string())).is_some());
    if !held_for_the_act {
        stderr(format_args!("{said}\n"));
    }
}

pub fn with_what_the_act_told<T>(act: impl FnOnce() -> T) -> (T, Vec<String>) {
    let _restore = ActTelling(WHAT_THE_ACT_TOLD.with(|held| held.replace(Some(Vec::new()))));
    let out = act();
    let told = WHAT_THE_ACT_TOLD.with(|held| held.replace(None)).unwrap_or_default();
    (out, told)
}

static DELIVERY_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn diagnostic_to(message: &[u8], mut primary: impl Write, alternate: impl FnOnce(&[u8]) -> bool) -> bool {
    let result = primary.write_all(message);
    drop(primary);
    match result {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => alternate(message),
        Err(_) => false,
    }
}

fn exit_after_delivery(code: std::process::ExitCode, failed: bool) -> std::process::ExitCode {
    if failed { std::process::ExitCode::FAILURE } else { code }
}

pub fn command_exit_code(code: std::process::ExitCode) -> std::process::ExitCode {
    exit_after_delivery(code, DELIVERY_FAILED.load(std::sync::atomic::Ordering::SeqCst))
}

fn finish_write(result: std::io::Result<()>) {
    if let Err(error) = result
        && error.kind() != std::io::ErrorKind::BrokenPipe
    {
        panic!("failed writing output: {error}");
    }
}

#[macro_export]
macro_rules! print {
    ($($argument:tt)*) => { $crate::output::stdout(format_args!($($argument)*)) };
}

#[macro_export]
macro_rules! println {
    () => { $crate::output::stdout(format_args!("\n")) };
    ($($argument:tt)*) => { $crate::output::stdout(format_args!("{}\n", format_args!($($argument)*))) };
}

#[macro_export]
macro_rules! eprint {
    ($($argument:tt)*) => { $crate::output::stderr(format_args!($($argument)*)) };
}

#[macro_export]
macro_rules! eprintln {
    () => { $crate::output::stderr(format_args!("\n")) };
    ($($argument:tt)*) => { $crate::output::stderr(format_args!("{}\n", format_args!($($argument)*))) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_an_act_tells_is_held_for_that_act_and_its_holder_is_put_back() {
        let ((), outer) = super::with_what_the_act_told(|| {
            super::tell_whoever_acted("first of the outer act");
            let ((), inner) = super::with_what_the_act_told(|| super::tell_whoever_acted("the inner act"));
            assert_eq!(inner, vec!["the inner act".to_string()], "the inner act's notice was not held for it alone");
            super::tell_whoever_acted("second of the outer act");
        });
        let unwound = std::panic::catch_unwind(|| super::with_what_the_act_told(|| panic!("an act that panics")));
        let held_after = super::WHAT_THE_ACT_TOLD.with(|held| held.borrow().is_some());
        assert_eq!(outer, vec!["first of the outer act".to_string(), "second of the outer act".to_string()], "the outer act lost a notice around an inner one");
        assert!(unwound.is_err(), "the control failed: the act did not panic");
        assert!(!held_after, "a holder was left in place after the acts ended, so later notices on this thread would never be printed");
    }

    #[test]
    fn a_diagnostic_has_one_fallback_and_failed_delivery_cannot_return_success() {
        struct Broken;
        impl std::io::Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> { Err(std::io::ErrorKind::BrokenPipe.into()) }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }
        let mut alternate = Vec::new();
        assert!(super::diagnostic_to(b"refused", Broken, |message| { alternate.extend_from_slice(message); true }));
        assert_eq!(alternate.as_slice(), b"refused");
        let delivered = super::diagnostic_to(b"refused", Broken, |message| std::io::Write::write_all(&mut Broken, message).is_ok());
        assert!(!delivered);
        let previous = super::DELIVERY_FAILED.swap(!delivered, std::sync::atomic::Ordering::SeqCst);
        let status = super::command_exit_code(std::process::ExitCode::SUCCESS);
        super::DELIVERY_FAILED.store(previous, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(status, std::process::ExitCode::FAILURE);
        assert_eq!(super::exit_after_delivery(std::process::ExitCode::SUCCESS, !delivered), std::process::ExitCode::FAILURE);
        assert_eq!(super::exit_after_delivery(std::process::ExitCode::SUCCESS, false), std::process::ExitCode::SUCCESS);
        assert_eq!(super::exit_after_delivery(std::process::ExitCode::FAILURE, false), std::process::ExitCode::FAILURE);
    }

    #[test]
    fn a_notice_written_to_a_full_or_hung_up_stderr_does_not_end_the_process() {
        struct Failing(i32);
        impl std::io::Write for Failing {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> { Err(std::io::Error::from_raw_os_error(self.0)) }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }
        assert!(super::diagnostic_to(b"notice", Vec::new(), |_| true), "the control failed: a notice to a working stderr was not delivered");
        for (kind, errno) in [("ENOSPC", libc::ENOSPC), ("EIO", libc::EIO)] {
            let mut fell_back = false;
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::diagnostic_to(b"notice", Failing(errno), |_| { fell_back = true; true })));
            assert!(matches!(outcome, Ok(false)), "a notice written to a stderr that fails with {kind} ended the process instead of being counted as undelivered: {outcome:?}");
            assert!(!fell_back, "a notice to a stderr that fails with {kind} went to stdout, which a script reads as data");
        }
    }

    #[test]
    fn a_closed_output_pipe_is_an_ordinary_write_result() {
        super::finish_write(Ok(()));
        super::finish_write(Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe)));
    }

    #[test]
    fn capture_probe() {
        super::stdout(format_args!("captured-output-probe\n"));
        super::stderr(format_args!("captured-error-probe\n"));
    }

    #[test]
    fn passing_unit_output_is_captured_unless_requested() {
        for requested in [false, true] {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command.env_remove("RUST_TEST_NOCAPTURE").args(["--exact", "output::tests::capture_probe"]);
            if requested { command.arg("--nocapture"); }
            let output = command.output().unwrap();
            assert!(output.status.success());
            let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            for marker in ["captured-output-probe", "captured-error-probe"] {
                assert_eq!(text.contains(marker), requested, "unit output capture changed: {text}");
            }
        }
    }

}
