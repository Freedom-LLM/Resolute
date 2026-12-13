use std::net::IpAddr;
use std::sync::Arc;

use serde_json::Value;

use crate::daemon::protocol::{ClientMessage, ServerMessage};

pub fn ask_the_daemon(client: &Arc<crate::cli::client::Client>) -> Result<Value, String> {
    client.request(&ClientMessage::Dashboard, |frame| match frame {
        ServerMessage::Reply { data } => Some(Ok(data.clone())),
        ServerMessage::Error { message } => Some(Err(message.clone())),
        _ => None,
    })
}

pub struct Here<'a> {
    pub ssh_connection: Option<&'a str>,
    pub scheme: &'a str,
    pub fingerprint: Option<&'a str>,
}

fn the_address_ssh_reached(ssh_connection: Option<&str>) -> Option<IpAddr> {
    ssh_connection?
        .split_whitespace()
        .nth(2)?
        .parse::<IpAddr>()
        .ok()
        .map(|address| address.to_canonical())
        .filter(|address| !address.is_loopback())
}

fn listens_on(bind: &str, home: Option<IpAddr>, address: IpAddr) -> bool {
    if home == Some(address) {
        return true;
    }
    match bind.parse::<IpAddr>() {
        Ok(IpAddr::V4(any)) if any.is_unspecified() => address.is_ipv4(),
        Ok(IpAddr::V6(any)) if any.is_unspecified() => true,
        Ok(bound) => bound == address,
        Err(_) => false,
    }
}

pub fn render(data: &Value, here: &Here<'_>) -> String {
    use crate::daemon::dashboard::{LAUNCH_FRAGMENT, LOOPBACK, authority_with_port, bind_is_every_interface, bind_is_loopback};
    let url = data.get("url").and_then(Value::as_str).unwrap_or_default();
    let port = data.get("port").and_then(Value::as_u64).unwrap_or_default();
    let bind = data.get("bind").and_then(Value::as_str).unwrap_or_default();
    let home = data.get("home").and_then(Value::as_str).and_then(|held| held.parse::<IpAddr>().ok());
    let unfound = data.get("home_unfound").and_then(Value::as_str).filter(|said| !said.is_empty());
    let fragment = url.find(LAUNCH_FRAGMENT).map(|at| &url[at..]).unwrap_or_default();
    let reached = the_address_ssh_reached(here.ssh_connection);
    let live_fingerprint = data.get("fingerprint").and_then(Value::as_str);
    let here = &Here {
        ssh_connection: here.ssh_connection,
        scheme: match data.get("fingerprint") {
            Some(Value::String(_)) => "https",
            Some(Value::Null) => "http",
            _ => here.scheme,
        },
        fingerprint: live_fingerprint.or(here.fingerprint),
    };
    let chosen = match reached.filter(|address| listens_on(bind, home, *address)) {
        Some(address) => Some(address.to_string()),
        None => match home {
            Some(address) => Some(address.to_string()),
            None if !bind_is_loopback(bind) && !bind_is_every_interface(bind) && !bind.is_empty() => Some(bind.to_string()),
            None => None,
        },
    };
    let port = u16::try_from(port).unwrap_or_default();
    let loopback_too = listens_on(bind, home, IpAddr::from([127, 0, 0, 1]));
    let on_this_machine = |host: &str| format!("http://{}/{fragment}", authority_with_port(host, port));
    let row = |out: &mut String, label: &str, value: &str| out.push_str(&format!("  {label:<18}  {value}\n"));
    let link = |out: &mut String, label: &str, value: &str| out.push_str(&format!("  {label}:\n{value}\n"));
    let mut out = String::from("DASHBOARD\n");
    match &chosen {
        Some(host) => {
            link(&mut out, "From this network", &format!("{}://{}/{fragment}", here.scheme, authority_with_port(host, port)));
            if loopback_too {
                link(&mut out, "On this machine", &on_this_machine(LOOPBACK));
            }
        }
        None => link(&mut out, "Address", url),
    }
    match home {
        Some(address) => row(&mut out, "Listening", &format!("{bind}:{port}, {}", authority_with_port(&address.to_string(), port))),
        None => row(&mut out, "Listening", &format!("{bind}:{port}")),
    }
    let preferred = crate::daemon::dashboard::PREFERRED_PORT;
    let how = data
        .get("how")
        .and_then(Value::as_str)
        .and_then(crate::daemon::dashboard::Bound::parse);
    let port_row = match how {
        None if port != preferred => Some(format!("{port} (not {preferred}; reason not reported)")),
        None => None,
        Some(crate::daemon::dashboard::Bound::Preferred) => None,
        Some(crate::daemon::dashboard::Bound::Remembered) => Some(format!("{port} (fixed: dashboard.port)")),
        Some(crate::daemon::dashboard::Bound::Ascending) => Some(format!("{port} (ports before it were taken)")),
        Some(crate::daemon::dashboard::Bound::Asked) => Some(format!(
            "{port} (dashboard.port = 0: another next time; keep one: resolute config set dashboard.port <port>)"
        )),
        Some(crate::daemon::dashboard::Bound::Kernel) => Some(format!("{port} (every preferred port was taken; asked the kernel)")),
    };
    if let Some(port_row) = port_row {
        row(&mut out, "Port", &port_row);
    }
    let mut notices: Vec<String> = Vec::new();
    if let Some(host) = &chosen
        && let Some(address) = reached.filter(|address| address.to_string() != *host)
    {
        notices.push(format!(
            "SSH reached {address}; the dashboard does not listen there, so the link names {host}. \
             To serve it there: `resolute config set dashboard.bind {address}`, then `resolute daemon restart`."
        ));
    }
    if let Some(reissued) = data.get("reissued").and_then(Value::as_str) {
        notices.push(format!("The certificate changed: {reissued}"));
    }
    if let Some(said) = unfound {
        notices.push(said.to_string());
    }
    if bind_is_every_interface(bind) && chosen.is_none() {
        notices.push(format!(
            "Bound to {bind}: answers on every address this machine has. From another machine: replace {LOOPBACK} \
             with this machine's address and keep the rest, `#t=` included. Names it is reached by: `dashboard.served_as`."
        ));
    }
    if let Some(host) = chosen.as_deref().filter(|_| here.scheme == "http") {
        notices.push(format!("Plain HTTP on {host}: traffic on that network is clear text."));
    }
    if !notices.is_empty() {
        out.push_str("\nNOTICES\n");
        for notice in &notices {
            out.push_str(&format!("  - {notice}\n"));
        }
    }
    if let Some(fingerprint) = here.fingerprint.filter(|_| chosen.is_some()) {
        out.push_str(&format!(
            "\nCERTIFICATE\n  SHA-256  {fingerprint}\n  First visit: the browser warns. Verify:\n    \
             1. Browser padlock > Certificate details > SHA-256.\n    2. Compare with the value above.\n    3. Mismatch: close the page.\n"
        ));
    }
    if !fragment.is_empty() {
        let minutes = crate::daemon::browser::LAUNCH_LINK_LIFETIME.as_secs() / 60;
        out.push_str(&format!(
            "\nLINK RULES\n  - Expires {minutes} minutes after it is printed.\n  - Works once. After it is opened, it cannot be reused.\n"
        ));
        if chosen.is_some() && loopback_too {
            out.push_str("  - Both links share one sign-in: the first one opened works.\n");
        }
        out.push_str("  - Another browser: run `resolute dashboard` again for a new link.\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn link_of(rendered: &str) -> &str {
        rendered.lines().nth(2).unwrap_or_default()
    }

    fn plain(data: &Value) -> String {
        render(data, &Here { ssh_connection: None, scheme: "http", fingerprint: None })
    }

    #[test]
    fn an_address_on_every_interface_is_printed_as_one_that_opens_here() {
        let rendered = plain(&json!({
            "url": "http://127.0.0.1:1776/#t=abcdef",
            "bind": "0.0.0.0",
            "port": 1776,
        }));
        assert!(
            rendered.contains("http://127.0.0.1:1776/#t=abcdef"),
            "the address printed is one no browser opens: {rendered}"
        );
        assert!(
            rendered.contains("every address this machine has"),
            "an operator is told nothing about reaching it from another machine: \
             {rendered}"
        );
        assert!(
            rendered.contains("served_as"),
            "an operator reaching it by a name is not told what to set: {rendered}"
        );
        let bound = format!("{}:{}", "0.0.0.0", 1776);
        assert!(
            rendered.contains(&bound),
            "what the daemon actually bound is not printed: {rendered}"
        );
    }

    #[test]
    fn an_address_served_over_https_prints_its_fingerprint_and_not_clear_text() {
        let rendered = plain(&json!({
            "url": "http://127.0.0.1:1776/#t=abcdef",
            "bind": "10.0.0.10",
            "port": 1776,
            "fingerprint": "AB:CD:EF",
        }));
        assert!(rendered.contains("SHA-256  AB:CD:EF"), "the fingerprint to compare with the browser is not printed: {rendered}");
        assert!(rendered.contains("First visit: the browser warns"), "the operator is not told what the browser will say: {rendered}");
        assert!(!rendered.contains("clear text"), "an HTTPS listener is described as plain: {rendered}");
        assert!(link_of(&rendered) == "https://10.0.0.10:1776/#t=abcdef", "the daemon serves HTTPS and the link printed is not https: {rendered}");
        let changed = plain(&json!({
            "url": "https://10.0.0.10:1776/",
            "bind": "10.0.0.10",
            "port": 1776,
            "fingerprint": "AB:CD:EF",
            "reissued": "the certificate does not name 10.0.0.11.",
        }));
        assert!(changed.contains("The certificate changed: the certificate does not name 10.0.0.11."), "a reissued certificate is not said: {changed}");
        assert!(!rendered.contains("The certificate changed"), "a kept certificate is said to have changed: {rendered}");
    }

    #[test]
    fn an_address_on_the_wire_is_printed_with_what_crosses_it() {
        let rendered = plain(&json!({
            "url": "http://10.0.0.10:1776/#t=abcdef",
            "bind": "10.0.0.10",
            "port": 1776,
        }));
        assert!(
            rendered.contains("clear text"),
            "an operator on a network is not told the traffic is readable: {rendered}"
        );
        let loopback = plain(&json!({
            "url": "http://127.0.0.1:1776/#t=abcdef",
            "bind": "127.0.0.1",
            "port": 1776,
        }));
        assert!(
            !loopback.contains("clear text") && !loopback.contains("every address"),
            "a dashboard that never leaves this machine is warned about anyway: \
             {loopback}"
        );
    }

    #[test]
    fn it_prints_the_port_that_was_bound() {
        let rendered = plain(&json!({
            "url": "http://127.0.0.1:1782/",
            "bind": "127.0.0.1",
            "port": 1782,
        }));
        assert!(rendered.contains("http://127.0.0.1:1782/"));
        assert!(rendered.contains("1782"));
        assert!(
            !rendered.contains("http://127.0.0.1:1776/"),
            "it printed the preferred port as the address when another was bound"
        );
    }

    #[test]
    fn the_reason_a_port_was_bound_is_the_one_the_daemon_reports() {
        let at = |port: u64, how: &str| {
            plain(&json!({
                "url": format!("http://127.0.0.1:{port}/"),
                "bind": "127.0.0.1",
                "port": port,
                "how": how,
            }))
        };

        let remembered = at(1782, "remembered");
        assert!(
            !remembered.contains("was taken") && !remembered.contains("were taken"),
            "a port bound straight from the recorded value was reported as a \
             fallback from a port nothing tried:\n{remembered}"
        );
        assert!(
            remembered.contains("fixed: dashboard.port"),
            "the operator is not told where the port came from:\n{remembered}"
        );

        let ascending = at(1783, "ascending");
        assert!(
            ascending.contains("were taken"),
            "a port reached by trying the ones before it does not say so:\n{ascending}"
        );

        let kernel = at(45231, "kernel");
        assert!(
            kernel.contains("asked the kernel"),
            "a port the kernel chose does not say so:\n{kernel}"
        );

        let asked = at(45231, "asked");
        assert!(
            !asked.contains("was taken") && !asked.contains("were taken"),
            "an operator who asked for whichever port is free is told every port \
             was taken:\n{asked}"
        );
        assert!(
            asked.contains("dashboard.port = 0") && asked.contains("another next time"),
            "an operator who asked for whichever port is free is not told the \
             address will move:\n{asked}"
        );

        let preferred = at(
            u64::from(crate::daemon::dashboard::PREFERRED_PORT),
            "preferred",
        );
        assert!(
            !preferred.contains("  Port") && !preferred.contains("NOTICES"),
            "the ordinary case carries an explanation nobody needs:\n{preferred}"
        );
    }

    #[test]
    fn a_daemon_that_does_not_say_which_port_it_tried_is_not_answered_for() {
        let silent = plain(&json!({
            "url": "http://127.0.0.1:1782/",
            "bind": "127.0.0.1",
            "port": 1782,
        }));
        assert!(
            !silent.contains("was taken") && !silent.contains("were taken"),
            "a cause was invented for a daemon that reported none:\n{silent}"
        );
        assert!(
            silent.contains("reason not reported"),
            "the operator is not told the reason is unavailable:\n{silent}"
        );
    }

    #[test]
    fn a_port_that_is_not_the_preferred_one_is_explained() {
        let moved = plain(&json!({
            "url": "http://127.0.0.1:1782/",
            "bind": "127.0.0.1",
            "port": 1782,
            "how": "ascending",
        }));
        assert!(moved.contains("were taken"), "{moved}");
        let ordinary = plain(&json!({
            "url": "http://127.0.0.1:1776/",
            "bind": "127.0.0.1",
            "port": 1776,
            "how": "preferred",
        }));
        assert!(
            !ordinary.contains("taken"),
            "it explained a fallback that did not happen: {ordinary}"
        );
    }
    #[test]
    fn every_link_is_a_whole_line_that_fits_eighty_columns() {
        let secret = crate::daemon::browser::mint_a_launch_secret().unwrap();
        let rendered = render(
            &json!({
                "url": format!("http://127.0.0.1:65535/#t={secret}"),
                "bind": "127.0.0.1",
                "port": 65535,
                "how": "remembered",
                "home": "255.255.255.255",
                "home_unfound": null,
                "fingerprint": "3F:9A",
            }),
            &Here { ssh_connection: None, scheme: "https", fingerprint: None },
        );
        let links: Vec<&str> = rendered.lines().filter(|line| line.contains("#t=")).collect();
        assert_eq!(links.len(), 2, "both links were not printed: {rendered}");
        for line in links {
            assert!(line.starts_with("http"), "a link shares its line with something else: {line:?}");
            assert!(line.ends_with(&secret), "a link does not end with its secret: {line:?}");
            assert!(line.len() <= 80, "a link is {} columns and an 80-column terminal breaks it: {line}", line.len());
        }
    }

    fn home_reply() -> Value {
        json!({
            "url": "http://127.0.0.1:1776/#t=abcdef",
            "bind": "127.0.0.1",
            "port": 1776,
            "how": "preferred",
            "home": "10.0.0.20",
            "home_unfound": null,
        })
    }

    #[test]
    fn over_ssh_the_link_names_the_address_the_session_reached_when_the_daemon_listens_there() {
        let rendered = render(&home_reply(), &Here { ssh_connection: Some("10.0.0.5 51234 10.0.0.20 22"), scheme: "https", fingerprint: Some("AB:CD:EF") });
        assert!(link_of(&rendered) == "https://10.0.0.20:1776/#t=abcdef", "{rendered}");
        let lines: Vec<&str> = rendered.lines().collect();
        let labeled = lines.iter().position(|line| *line == "  On this machine:").expect("the loopback link has no label");
        assert_eq!(lines.get(labeled + 1).copied(), Some("http://127.0.0.1:1776/#t=abcdef"), "the loopback link is not printed under its label: {rendered}");
        assert!(rendered.contains("10.0.0.20:1776") && rendered.contains("127.0.0.1:1776, 10.0.0.20:1776"), "{rendered}");
        assert!(rendered.contains("SHA-256  AB:CD:EF"), "the fingerprint to compare is not printed: {rendered}");
        assert!(!rendered.contains("clear text"), "an https link was warned of as plain HTTP: {rendered}");
        let everywhere = render(
            &json!({"url": "http://127.0.0.1:1776/#t=abcdef", "bind": "0.0.0.0", "port": 1776, "how": "preferred"}),
            &Here { ssh_connection: Some("10.0.0.9 51234 10.0.0.7 22"), scheme: "http", fingerprint: None },
        );
        assert!(link_of(&everywhere) == "http://10.0.0.7:1776/#t=abcdef", "a daemon on every address was not linked at the address ssh reached: {everywhere}");
    }

    #[test]
    fn an_ssh_address_the_daemon_does_not_listen_on_falls_to_the_home_address_and_says_so() {
        let rendered = render(&home_reply(), &Here { ssh_connection: Some("100.64.1.2 51234 100.101.102.103 22"), scheme: "http", fingerprint: None });
        assert!(link_of(&rendered) == "http://10.0.0.20:1776/#t=abcdef", "{rendered}");
        assert!(rendered.contains("SSH reached 100.101.102.103") && rendered.contains("dashboard.bind"), "{rendered}");
        assert!(rendered.contains("clear text"), "a plain HTTP link on the network was not warned of: {rendered}");
        let unseen = render(&home_reply(), &Here { ssh_connection: None, scheme: "http", fingerprint: None });
        assert!(link_of(&unseen) == "http://10.0.0.20:1776/#t=abcdef", "without ssh the home address was not the link: {unseen}");
        assert!(!unseen.contains("SSH reached"), "{unseen}");
    }

    #[test]
    fn a_home_bind_that_found_no_address_prints_the_loopback_link_and_why() {
        let rendered = render(
            &json!({
                "url": "http://127.0.0.1:1776/#t=abcdef",
                "bind": "127.0.0.1",
                "port": 1776,
                "how": "preferred",
                "home": null,
                "home_unfound": "`dashboard.bind = \"home\"` found no home-network address: this machine has no IPv4 default route. Set `dashboard.bind`",
            }),
            &Here { ssh_connection: Some("10.0.0.5 51234 10.0.0.20 22"), scheme: "https", fingerprint: Some("AB:CD") },
        );
        assert!(link_of(&rendered) == "http://127.0.0.1:1776/#t=abcdef", "{rendered}");
        assert!(rendered.contains("no IPv4 default route") && rendered.contains("Set `dashboard.bind`"), "{rendered}");
        assert!(!rendered.contains("SHA-256"), "a loopback link was given a certificate to compare: {rendered}");
        let desk = render(
            &json!({"url": "http://127.0.0.1:1776/#t=abcdef", "bind": "127.0.0.1", "port": 1776, "how": "preferred"}),
            &Here { ssh_connection: None, scheme: "https", fingerprint: Some("AB:CD") },
        );
        assert!(link_of(&desk) == "http://127.0.0.1:1776/#t=abcdef" && !desk.contains("NOTICES") && !desk.contains("CERTIFICATE"), "a dashboard kept on this machine carries more than its link and its rules: {desk}");
    }
}
