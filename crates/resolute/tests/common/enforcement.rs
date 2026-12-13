#![allow(dead_code)]

pub const REQUIRE: &str = "RESOLUTE_REQUIRE_SANDBOX";

pub const REQUIRE_PRIVATE_TERMS: &str = "RESOLUTE_REQUIRE_PRIVATE_TERMS";

pub const REQUIRE_PACKAGES: &str = "RESOLUTE_REQUIRE_PACKAGES";

pub const REQUIRE_BUILD_IMAGE: &str = "RESOLUTE_REQUIRE_BUILD_IMAGE";

pub const REQUIRE_BROWSER: &str = "RESOLUTE_REQUIRE_BROWSER";

pub const REQUIRE_NOTICES: &str = "RESOLUTE_REQUIRE_NOTICES";

pub fn asked_for(variable: &str) -> bool {
    std::env::var(variable).is_ok_and(|set| set != "0")
}

pub fn required() -> bool {
    asked_for(REQUIRE)
}

fn report(variable: &str, half: &str, reason: &str, run: &str, required: bool) {
    assert!(
        !required,
        "{variable} asks this run to measure {half}, and it stood down instead: \
         {reason}"
    );
    eprintln!("{half} is not measured here: {reason}. Run {run} for it.");
}

pub fn stand_down(half: &str, why: Option<&str>, run: &str, required: bool) {
    let reason = why.unwrap_or_default();
    assert!(
        !reason.is_empty(),
        "{half} is not available and this host gives no reason, so nothing here \
         says whether it is the host or the sandbox that will not do it"
    );
    report(REQUIRE, half, reason, run, required);
}

pub fn stood_down(half: &str, why: Option<&str>, run: &str) {
    stand_down(half, why, run, required());
}

pub fn may_stand_down(variable: &str, half: &str, why: &str, run: &str) {
    report(variable, half, why, run, asked_for(variable));
}

pub fn free_bytes(path: &std::path::Path) -> u64 {
    let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
    let mut space = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the terminated path and writable output meet statvfs requirements.
    assert_eq!(unsafe { libc::statvfs(path.as_ptr(), space.as_mut_ptr()) }, 0);
    // SAFETY: statvfs succeeded and initialized the structure.
    let space = unsafe { space.assume_init() };
    space.f_bavail.saturating_mul(space.f_frsize)
}

pub const SCRATCH_FLOOR: u64 = 21 * 1024 * 1024 * 1024 / 2;

pub fn scratch_short_of(writes: u64) -> Option<String> {
    let scratch = resolute::storage::scratch::root();
    let bytes = free_bytes(&scratch);
    (bytes < writes.saturating_add(SCRATCH_FLOOR)).then(|| format!("{} has {bytes} bytes free, and this row writes {writes} bytes there, which would leave less than the 10.5 GiB floor; the operator frees scratch space and retries", scratch.display()))
}

pub fn processor_time() -> std::time::Duration {
    let mut at = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: at is a valid timespec the call fills; the thread clock needs no other state.
    assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut at) }, 0, "the thread clock could not be read");
    std::time::Duration::new(at.tv_sec.max(0) as u64, at.tv_nsec.clamp(0, 999_999_999) as u32)
}
