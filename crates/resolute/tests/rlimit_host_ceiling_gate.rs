use resolute::sandbox::run::{Confinement, confined};

const POLICY_OPEN_FILES: u64 = 256;
const HOST_CEILING: u64 = 64;

#[test]
fn a_tool_still_runs_where_the_host_caps_open_files_below_the_policy_ceiling() {
    let cwd = resolute::storage::scratch::root();
    let before = confined(
        "/bin/sh",
        &["-c", "echo control"],
        &cwd,
        Confinement::standard(),
        &resolute::security::egress::Allowlist::default(),
    )
    .expect("a confined tool must spawn on an ordinary host");
    assert_eq!(before.exit_code, Some(0));
    assert!(
        String::from_utf8_lossy(&before.stdout).contains("control"),
        "{:?}",
        String::from_utf8_lossy(&before.stdout)
    );

    const _: () = assert!(HOST_CEILING < POLICY_OPEN_FILES);
    // SAFETY: `limit` is fully initialized and outlives the call; lowering a
    // hard limit is always permitted for an unprivileged process.
    unsafe {
        let limit = libc::rlimit {
            rlim_cur: HOST_CEILING as libc::rlim_t,
            rlim_max: HOST_CEILING as libc::rlim_t,
        };
        assert_eq!(
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit),
            0,
            "lowering the test process hard limit must work, or this test proves nothing"
        );
    }

    let done = confined(
        "/bin/sh",
        &["-c", "ulimit -n; echo ran"],
        &cwd,
        Confinement::standard(),
        &resolute::security::egress::Allowlist::default(),
    )
    .expect(
        "a confined tool must still spawn where the host's hard limit is under \
         the declared number",
    );

    let out = String::from_utf8_lossy(&done.stdout);
    assert_eq!(
        done.exit_code,
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&done.stderr)
    );
    assert!(out.contains("ran"), "{out}");

    let reported: u64 = out
        .lines()
        .next()
        .expect("ulimit -n printed nothing")
        .trim()
        .parse()
        .expect("ulimit -n is a number here");
    assert_eq!(
        reported, HOST_CEILING,
        "the tool must run under the host's ceiling — not unlimited, and not \
         the policy ceiling of 256, which this host cannot grant"
    );
}
