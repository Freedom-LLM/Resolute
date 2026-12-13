use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::check_bash_in;

fn allowlist() -> Allowlist {
    Allowlist::parse(&["example.com:443".into()]).unwrap()
}

#[test]
fn a_program_word_spelled_as_a_glob_beside_an_address_asks() {
    let mut wrong = Vec::new();
    for command in [
        "cu?l https://unlisted.example.org/page",
        "cu?l https://example.com/page",
        "sensible-brow?er https://unlisted.example.org/page",
        "xdg-op[e]n https://example.com/page",
        "wg* https://example.com/page",
        "/usr/bin/cu[r]l https://example.com/page",
        "nohup cu?l https://unlisted.example.org/page",
        "echo ready; cu?l https://example.com/page",
    ] {
        let found = check_bash_in(command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        if found.is_none() {
            wrong.push(command);
        }
    }
    assert!(wrong.is_empty(), "a program named by a glob, which the shell expands to a name nobody here has read, reached an address unasked: {wrong:#?}");
}

#[test]
fn control_a_quoted_or_escaped_name_a_test_bracket_and_a_glob_in_an_operand_stay_quiet() {
    for command in [
        "'cu?l' https://example.com/page",
        "cu\\?l https://example.com/page",
        "[ \"$u\" = https://example.com/page ]",
        "[[ $u == https://example.com/* ]]",
        "echo https://example.com/*",
        "ls *.txt",
        "curl https://example.com/page",
    ] {
        let found = check_bash_in(command, &Redactor::new(), &allowlist(), None);
        eprintln!("{command:?} -> {found:?}");
        assert_eq!(found, None, "the control failed: a command whose program is named plainly was refused: {command}");
    }
}
