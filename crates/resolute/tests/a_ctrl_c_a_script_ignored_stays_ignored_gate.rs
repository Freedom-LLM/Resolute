use std::sync::Arc;
use std::sync::atomic::AtomicBool;

fn disposition() -> libc::sighandler_t {
    // SAFETY: reading SIGINT's disposition into a zeroed sigaction this test owns.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGINT, std::ptr::null(), &mut now);
        now.sa_sigaction
    }
}

fn set(handler: libc::sighandler_t) {
    // SAFETY: setting SIGINT to a default or ignored disposition with a zeroed sigaction.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handler;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
    }
}

#[test]
fn ctrl_c_handling_keeps_what_the_process_was_started_with() {
    set(libc::SIG_IGN);
    let held = resolute::cli::interrupt::stops_the_turn(Arc::new(AtomicBool::new(false)));
    let while_held = disposition();
    drop(held);
    let after = disposition();

    set(libc::SIG_DFL);
    let held = resolute::cli::interrupt::stops_the_turn(Arc::new(AtomicBool::new(false)));
    let control_while_held = disposition();
    drop(held);
    let control_after = disposition();

    assert_ne!(
        control_while_held,
        libc::SIG_DFL,
        "the control failed: a run started with Ctrl-C at its default took no handler, so the rows below measure nothing"
    );
    assert_eq!(control_after, libc::SIG_DFL, "the control failed: the default was not put back");
    assert_eq!(
        while_held,
        libc::SIG_IGN,
        "a run its shell started with Ctrl-C ignored, a background job, took a Ctrl-C meant for the job in front"
    );
    assert_eq!(after, libc::SIG_IGN, "a run started with Ctrl-C ignored was left killable by Ctrl-C");
}
