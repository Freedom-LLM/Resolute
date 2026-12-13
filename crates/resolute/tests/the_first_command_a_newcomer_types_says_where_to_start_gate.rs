mod common;

use common::Fixture;

#[test]
fn gate_bare_resolute_and_help_say_to_start_with_setup() {
    let fixture = Fixture::new("first-command");
    let bare = fixture.cli(&[]);
    let help = fixture.cli(&["--help"]);
    println!("{}\n----\n{}", bare.all(), help.all());

    assert!(bare.ok, "the first thing a new operator types exits as an error: {}", bare.all());
    assert!(bare.stdout.contains("resolute setup"), "bare `resolute` does not say where to start: {}", bare.all());
    let top: String = help.stdout.lines().take(4).collect::<Vec<_>>().join("\n");
    assert!(top.contains("resolute setup"), "`resolute --help` does not open with where to start: {top}");
}
