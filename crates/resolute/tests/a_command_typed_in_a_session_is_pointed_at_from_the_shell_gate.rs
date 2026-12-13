mod common;

use common::Fixture;

#[test]
fn a_session_command_typed_at_the_shell_is_told_where_it_is_typed() {
    let fixture = Fixture::new("slash-at-the-shell");
    for typed in ["/scoreboard", "/context", "/rebel"] {
        let run = fixture.cli(&[typed]);
        assert!(!run.ok, "`resolute {typed}` succeeded: {}", run.all());
        assert!(
            run.all().contains("typed inside a session") && run.all().contains(&format!("resolute help {typed}")),
            "`resolute {typed}` is not told it is typed inside a session: {}",
            run.all()
        );
        let help = fixture.cli(&["help", typed]);
        assert!(help.ok, "{}", help.all());
        assert!(
            !help.all().contains(&format!("resolute {typed}")),
            "`resolute help {typed}` offers the command line the shell refuses: {}",
            help.all()
        );
    }
    let near = fixture.cli(&["scorebord"]);
    assert!(
        near.all().contains("Did you mean `resolute scoreboard`"),
        "control: a misspelt shell command no longer gets its suggestion: {}",
        near.all()
    );
}
