mod common;
use common::Fixture;

fn shown(fixture: &Fixture, args: &[&str]) -> String {
    let out = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(args)
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env("LIST_HEADER_FOR_THE_GATE", "header-env-value-inside-a-list")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary runs"),
    )
    .output()
    .expect("the binary finishes");
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[test]
fn a_reference_inside_a_list_prints_as_the_reference_not_its_value() {
    let fixture = Fixture::new("list-reference");
    std::fs::write(fixture.home().join("secrets.toml"), "short = \"q7z!x2\"\n").expect("a secrets file");
    std::fs::set_permissions(fixture.home().join("secrets.toml"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).expect("its mode");
    fixture.write_config(
        "[mcp.servers.gh]\ncommand = \"/bin/true\"\nauto_connect = false\nargs = [\"--header\", \"${LIST_HEADER_FOR_THE_GATE}\", \"secrets:short\"]\n",
    );
    for args in [&["config", "show"][..], &["config", "get", "mcp.servers.gh.args"][..]] {
        let said = shown(&fixture, args);
        assert!(said.contains("--header"), "the control failed: `resolute {}` does not print the list at all: {said}", args.join(" "));
        assert!(
            !said.contains("env-value-inside-a-list") && !said.contains("q7z!x2"),
            "`resolute {}` printed what a reference inside a list resolves to: {said}",
            args.join(" ")
        );
        assert!(
            said.contains("${LIST_HEADER_FOR_THE_GATE}") && said.contains("secrets:short"),
            "`resolute {}` does not show the references as they were written: {said}",
            args.join(" ")
        );
    }
}
