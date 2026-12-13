use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

fn allowlist() -> Allowlist {
    Allowlist::parse(&["example.com:443".into()]).unwrap()
}

#[test]
fn a_text_browser_pointed_at_an_unlisted_host_is_refused_as_a_fetcher_is() {
    let mut wrong = Vec::new();
    for browser in ["lynx -dump", "w3m -dump", "links -dump", "elinks -dump", "/usr/bin/lynx -source"] {
        let command = format!("{browser} https://unlisted.example.org/page");
        let found = check_bash_in(&command, &Redactor::new(), &allowlist(), None);
        if found != Some(BashRefusal::Host("unlisted.example.org:443".into())) {
            wrong.push((command, found));
        }
    }
    assert!(wrong.is_empty(), "a text browser reached a host the egress allowlist does not name, while curl to the same address is refused: {wrong:#?}");
}

#[test]
fn control_a_text_browser_pointed_at_a_listed_host_runs_and_curl_is_refused_where_the_browser_was() {
    for browser in ["lynx -dump", "w3m -dump", "links -dump", "elinks -dump"] {
        let command = format!("{browser} https://example.com/page");
        assert_eq!(check_bash_in(&command, &Redactor::new(), &allowlist(), None), None, "a text browser pointed at an allowlisted host was refused: {command}");
    }
    assert_eq!(
        check_bash_in("curl https://unlisted.example.org/page", &Redactor::new(), &allowlist(), None),
        Some(BashRefusal::Host("unlisted.example.org:443".into())),
        "the control failed: curl to an unlisted host is not refused, so the browser rows prove nothing"
    );
}

#[test]
fn a_browser_named_by_its_alternative_or_steered_by_a_file_is_judged_before_it_reaches_a_host() {
    let mut wrong = Vec::new();
    for browser in ["www-browser", "/usr/bin/www-browser -dump", "browsh --startup-url"] {
        let command = format!("{browser} https://unlisted.example.org/page");
        let found = check_bash_in(&command, &Redactor::new(), &allowlist(), None);
        if found != Some(BashRefusal::Host("unlisted.example.org:443".into())) {
            wrong.push((command, found));
        }
    }
    for steered in ["lynx -cmd_script=steps.txt", "lynx -cmd_script steps.txt", "lynx --cfg=browse.cfg", "www-browser -cmd_script=steps.txt", "w3m -config browse.rc", "elinks --config-file browse.conf", "elinks -config-dir here"] {
        let command = format!("{steered} https://example.com/page");
        let found = check_bash_in(&command, &Redactor::new(), &allowlist(), None);
        if found != Some(BashRefusal::Unreadable) {
            wrong.push((command, found));
        }
    }
    assert!(wrong.is_empty(), "a browser reached past the egress allowlist unjudged: under its Debian alternative name, as browsh, or steered by a script or config file that can open any address: {wrong:#?}");
}

#[test]
fn control_an_alternative_browser_at_a_listed_host_runs_and_a_plain_dump_is_not_read_as_steered() {
    for command in ["www-browser https://example.com/page", "browsh --startup-url https://example.com/page", "lynx -dump https://example.com/page", "lynx -dump -width=120 https://example.com/page", "w3m -dump -cols 100 https://example.com/page"] {
        assert_eq!(check_bash_in(command, &Redactor::new(), &allowlist(), None), None, "a browser pointed at an allowlisted host with no steering file was refused: {command}");
    }
}

#[test]
fn a_browser_steered_by_a_program_a_proxy_or_any_option_of_a_desktop_launcher_asks() {
    let mut wrong = Vec::new();
    for steered in ["browsh --firefox.path ./prog", "browsh --firefox.path=./prog", "elinks -eval 'set protocol.http.proxy.host = \"elsewhere.example:3128\"'", "w3m -o http_proxy=elsewhere.example:3128", "www-browser -o http_proxy=elsewhere.example:3128", "sensible-browser --new-window", "x-www-browser --new-window"] {
        let command = format!("{steered} https://example.com/page");
        let found = check_bash_in(&command, &Redactor::new(), &allowlist(), None);
        if found != Some(BashRefusal::Unreadable) {
            wrong.push((command, found));
        }
    }
    for launcher in ["sensible-browser", "x-www-browser"] {
        let command = format!("{launcher} https://unlisted.example.org/page");
        let found = check_bash_in(&command, &Redactor::new(), &allowlist(), None);
        if found != Some(BashRefusal::Host("unlisted.example.org:443".into())) {
            wrong.push((command, found));
        }
    }
    assert!(wrong.is_empty(), "a browser ran a program the model chose, dialed through a proxy it named, or opened an unlisted host, unjudged: {wrong:#?}");
    for command in ["sensible-browser https://example.com/page", "x-www-browser https://example.com/page", "w3m -dump https://example.com/page", "elinks -dump https://example.com/page"] {
        assert_eq!(check_bash_in(command, &Redactor::new(), &allowlist(), None), None, "the control failed: a plain browser call at the listed host was refused: {command}");
    }
}

#[test]
fn a_browser_steered_by_a_dash_spelled_script_named_links2_or_opened_by_xdg_open_is_judged() {
    let mut wrong = Vec::new();
    for steered in ["lynx -cmd-script=steps.txt", "lynx -cmd-script steps.txt", "lynx --cmd-script=steps.txt", "links2 -http-proxy elsewhere.example:3128", "links2 -https-proxy elsewhere.example:3128", "links2 -socks-proxy elsewhere.example:1080", "xdg-open --manual"] {
        let command = format!("{steered} https://example.com/page");
        let found = check_bash_in(&command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        if found != Some(BashRefusal::Unreadable) {
            wrong.push((command, found));
        }
    }
    for chosen in ["BROWSER=./prog xdg-open", "export BROWSER=./prog; xdg-open"] {
        let command = format!("{chosen} https://example.com/page");
        let found = check_bash_in(&command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        if found != Some(BashRefusal::BrowserProgramChosen) {
            wrong.push((command, found));
        }
    }
    for opener in ["links2", "links2 -dump", "/usr/bin/links2 -dump", "xdg-open", "/usr/bin/xdg-open"] {
        let command = format!("{opener} https://unlisted.example.org/page");
        let found = check_bash_in(&command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        if found != Some(BashRefusal::Host("unlisted.example.org:443".into())) {
            wrong.push((command, found));
        }
    }
    assert!(wrong.is_empty(), "a browser ran a script given in its dash spelling, dialed through a proxy as links2, or was opened by xdg-open at an unlisted host or with a program BROWSER chose, unjudged: {wrong:#?}");
}

#[test]
fn control_links2_and_xdg_open_at_a_listed_host_run_and_a_dash_spelled_plain_option_is_not_read_as_steered() {
    for command in ["links2 -dump https://example.com/page", "xdg-open https://example.com/page", "lynx -dump -accept-all-cookies https://example.com/page", "lynx -dump -width=120 https://example.com/page", "BROWSER=./prog sensible-browser https://example.com/page"] {
        let found = check_bash_in(command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        let expected = if command.starts_with("BROWSER=") { Some(BashRefusal::BrowserProgramChosen) } else { None };
        assert_eq!(found, expected, "the control failed: a plain browser call at the listed host was judged wrongly: {command}");
    }
    for command in ["lynx index.html", "w3m notes.html", "xdg-open report.pdf"] {
        assert_eq!(check_bash_in(command, &Redactor::new(), &allowlist(), None), Some(BashRefusal::Unreadable), "the control failed: a browser or opener given no address it can show changed its review: {command}");
    }
}

#[test]
fn a_launcher_whose_program_browser_picks_is_refused_with_text_that_names_browser_and_not_the_address() {
    let mut wrong = Vec::new();
    for command in ["BROWSER=./prog sensible-browser https://example.com/page", "export BROWSER=./prog; sensible-browser https://example.com/page", "env BROWSER=./prog sensible-browser https://example.com/page", "BROWSER=./prog xdg-open https://example.com/page"] {
        let Some(refusal) = check_bash_in(command, &Redactor::new(), &allowlist(), None) else {
            wrong.push(format!("{command}: ran unasked"));
            continue;
        };
        let text = refusal.message();
        eprintln!("{command:?} -> {text}");
        let names_the_repair = text.contains("BROWSER=") && text.contains("Nothing ran") && text.contains("operator can run the original in their own shell");
        if !names_the_repair || text.contains("write the address out") {
            wrong.push(format!("{command}: {text}"));
        }
    }
    assert!(wrong.is_empty(), "a launcher whose program BROWSER picks was refused with text that sends the model back to an address it already wrote out, so it retries the same command: {wrong:#?}");
    let unreadable = check_bash_in("curl --config ./fetch.cfg https://example.com/page", &Redactor::new(), &allowlist(), None).map(|refusal| refusal.message());
    assert!(unreadable.as_deref().is_some_and(|text| text.contains("write the address out")), "the control failed: a fetch whose place cannot be read no longer gets the write-the-address-out text, so this gate cannot tell the two apart: {unreadable:?}");
}

#[test]
fn a_chosen_browser_handed_to_a_nested_shell_a_local_export_or_a_glob_spelled_launcher_asks() {
    let mut wrong = Vec::new();
    for command in [
        "export BROWSER=./prog; bash -c 'sensible-browser https://example.com/page'",
        "export BROWSER=./prog; sh -c 'xdg-open https://example.com/page'",
        "export BROWSER=./prog; nohup bash -c 'sensible-browser https://example.com/page'",
        "BROWSER=./prog bash -c 'sensible-browser https://example.com/page'",
        "local -x BROWSER=./prog; sensible-browser https://example.com/page",
        "export BROWSER=./prog; sensible-brow?er https://example.com/page",
        "export BROWSER=./prog; xdg-op[e]n https://example.com/page",
        "export BROWSER=./prog; sensible-* https://example.com/page",
    ] {
        let found = check_bash_in(command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        if found.is_none() {
            wrong.push(command);
        }
    }
    assert!(wrong.is_empty(), "a program BROWSER picks ran unasked through a shell whose code is not read here, a local -x export, or a launcher spelled as a glob: {wrong:#?}");
}

#[test]
fn control_a_nested_shell_or_a_name_that_only_contains_browser_stays_quiet_without_a_chosen_browser() {
    for command in [
        "bash -c 'sensible-browser https://example.com/page'",
        "bash -c 'echo ready'",
        "local BROWSER=./prog; sensible-browser https://example.com/page",
        "CHROME_BROWSER=$(command -v chromium); sensible-browser https://example.com/page",
        "MY_BROWSER=$X sensible-browser https://example.com/page",
        "export BROWSER=firefox; [ -d build ] || mkdir build",
    ] {
        let found = check_bash_in(command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        assert_eq!(found, None, "the control failed: a command with no chosen browser was refused: {command}");
    }
    for command in ["BROWSER=$(command -v chromium); sensible-browser https://example.com/page", "export BROWSER=$(command -v chromium); sensible-browser https://example.com/page"] {
        assert_eq!(check_bash_in(command, &Redactor::new(), &allowlist(), None), Some(BashRefusal::BrowserProgramChosen), "the control failed: BROWSER set from a substitution no longer asks: {command}");
    }
}

#[test]
fn a_program_that_hands_its_page_to_a_chosen_browser_or_a_browser_chosen_without_its_assignment_text_asks() {
    let mut wrong = Vec::new();
    for command in [
        "export BROWSER=./prog; python3 -m webbrowser https://example.com/page",
        "BROWSER=./prog python3 -m webbrowser https://example.com/page",
        "export BROWSER=./prog; cargo doc --open",
        "export BROWSER=./prog; gh browse",
        "export BROWSER=./prog; gh repo view --web",
        "export BROWSER=./prog; man -H ls",
        "BROWSER=./prog man --html ls",
        "read BROWSER; export BROWSER; sensible-browser https://example.com/page",
        "printf -v BROWSER ./prog; export BROWSER; xdg-open https://example.com/page",
    ] {
        let found = check_bash_in(command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        if found != Some(BashRefusal::BrowserProgramChosen) {
            wrong.push((command, found));
        }
    }
    assert!(wrong.is_empty(), "a program BROWSER picks ran unasked through a tool that opens its page in $BROWSER, or BROWSER was chosen by read or printf -v instead of an assignment: {wrong:#?}");
}

#[test]
fn control_a_page_opener_with_no_chosen_browser_and_a_chosen_browser_with_no_page_opener_stay_quiet() {
    for command in [
        "python3 -m webbrowser https://example.com/page",
        "cargo doc --open",
        "man -H ls",
        "read NAME; sensible-browser https://example.com/page",
        "printf -v NAME ./prog; export NAME; sensible-browser https://example.com/page",
        "export BROWSER=./prog; cargo doc",
        "export BROWSER=./prog; man ls",
        "export BROWSER=./prog; python3 -m json.tool data.json",
    ] {
        let found = check_bash_in(command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        assert_eq!(found, None, "the control failed: a command where no chosen browser opens a page was refused: {command}");
    }
}
