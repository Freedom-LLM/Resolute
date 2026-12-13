const MANUAL: &str = include_str!("../docs/manual.md");

#[test]
fn parallel_configuration_keeps_the_session_home_writable_and_names_route_limits() {
    let environment = MANUAL.split_once("### What a tool's environment holds").unwrap().1.split_once("### ").unwrap().0;
    for claim in [
        "HOME stays writable and persistent within the session",
        "`.parallel/` and `.parallelrc`",
        "read-only empty objects",
        "reset at each launch",
        "home-quarantine",
        "XDG_CONFIG_HOME",
        "XDG_CONFIG_DIRS",
        "path containing a `..` component is refused before launch",
        "operator uses a path without parent components or removes that pass-through entry",
        "record-env",
        "citation",
        "operator runs `sem` in their own terminal",
        "On every Landlock-only route",
        "does not remove that race",
        "ABI 3",
        "no bridge-port grant",
        "background job",
        "operator repairs the session scratch HOME",
    ] {
        assert!(environment.contains(claim), "missing parallel HOME boundary: {claim}");
    }
    assert!(!environment.contains("HOME is read-only"));
    eprintln!("measured the manual's writable HOME contract, parallel exceptions, launch-reset repair and Landlock residual");
}
