mod common;

use common::{BIN, FakeProvider, Fixture, Reply, processes};
use std::process::{Command, Stdio};

const PROBE: &str = "printenv GATE_PROVIDER_KEY > /dev/null && echo GATE_PROVIDER_KEY=PRES''ENT || echo GATE_PROVIDER_KEY=ABS''ENT; \
                     printenv GATE_UNNAMED > /dev/null && echo GATE_UNNAMED=PRES''ENT || echo GATE_UNNAMED=ABS''ENT; \
                     printenv TZ > /dev/null && echo TZ=PRES''ENT || echo TZ=ABS''ENT";

fn config(provider: &FakeProvider, extra: &str) -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"${{GATE_PROVIDER_KEY}}\"\n{extra}\n\
         [tools]\nenvironment = [\"GATE_UNNAMED\"]\n\
         [[grants]]\ntool = \"Bash\"\nscope = \"write:./**\"\n",
        provider.base_url()
    )
}

fn what_the_tool_saw(tag: &str, extra: &str) -> (String, String) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({ "command": PROBE }).to_string()),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new(tag);
    fixture.write_config(&config(&provider, extra));
    let held = processes::Owned::adopt(
        Command::new(BIN)
            .args(["run", common::ANSWERS_ON_STDIN, "look at the environment"])
            .current_dir(fixture.project())
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .env("GATE_PROVIDER_KEY", "tk-gate-credential-0001")
            .env("GATE_UNNAMED", "kept-as-it-is")
            .env("TZ", "UTC")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    let out = held.typed_output("y\n").expect("the binary did not finish");
    let screen = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let requests = provider.requests();
    let seen = requests
        .iter()
        .skip(1)
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    (seen, screen)
}

#[test]
fn a_variable_the_configuration_names_does_not_reach_a_shell_command() {
    let (seen, screen) = what_the_tool_saw("toolcred-named", "");

    assert!(
        seen.contains("GATE_UNNAMED=PRESENT"),
        "the probe's answer never reached the model, so nothing below was measured:\n{screen}"
    );
    assert!(
        seen.contains("GATE_PROVIDER_KEY=ABSENT"),
        "the variable the configuration reads the model key from reached a shell command \
         the model asked for:\n{seen}\n{screen}"
    );
}

#[test]
fn control_a_runtime_variable_the_configuration_names_still_reaches_a_tool() {
    let (seen, screen) = what_the_tool_saw(
        "toolcred-runtime",
        "\n[mcp.servers.probe]\ncommand = \"/bin/true\"\nenabled = false\n\
         [mcp.servers.probe.env]\nTZ = \"${TZ}\"\n",
    );

    assert!(
        seen.contains("GATE_UNNAMED=PRESENT"),
        "the probe's answer never reached the model, so nothing below was measured:\n{screen}"
    );
    assert!(
        seen.contains("TZ=PRESENT"),
        "a configuration that names TZ took TZ away from every tool:\n{seen}\n{screen}"
    );
    assert!(
        seen.contains("GATE_PROVIDER_KEY=ABSENT"),
        "naming a runtime variable put the credential back:\n{seen}"
    );
}
