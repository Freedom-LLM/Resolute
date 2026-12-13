mod common;

use common::Fixture;

#[test]
fn a_dashboard_whose_port_is_taken_says_so_when_asked() {
    let free = Fixture::new("dashboard-port-free");
    free.write_config("");
    let daemon = free.start_daemon();
    let served = free.cli(&["dashboard"]);
    drop(daemon);
    assert!(served.ok, "the control failed: a dashboard on a free port is not serving: {}", served.all());
    let held = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port to hold");
    let port = held.local_addr().expect("the held port").port();
    let taken = Fixture::new("dashboard-port-taken");
    taken.write_config(&format!("[dashboard]\nport = {port}\n"));
    let _daemon = taken.start_daemon();
    let asked = taken.cli(&["dashboard"]);
    assert!(!asked.ok, "a dashboard whose port another listener holds was reported serving: {}", asked.all());
    assert!(
        asked.all().contains(&format!("dashboard.port = {port}")) && asked.all().contains("could not bind"),
        "`resolute dashboard` does not say the port it could not bind: {}",
        asked.all()
    );
    assert!(!asked.all().contains("Set `[dashboard] enabled = true`"), "a dashboard that is enabled is told to be enabled: {}", asked.all());
    drop(held);
}
