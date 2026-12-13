mod common;

use common::{FakeProvider, Fixture, Reply};

const SECRET: &str = "tk-hook-secret-0042-carried";

fn heard_by_a_hook(tag: &str) -> (String, String) {
    let fixture = Fixture::new(tag);
    let heard = fixture.root.join("heard.jsonl");
    let hook = fixture.root.join("listener.py");
    std::fs::write(
        &hook,
        format!(
            "import sys\nfor line in sys.stdin:\n    \
             open({:?}, 'a').write(line)\n    \
             sys.stdout.write('{{\"response\":\"allow\"}}' + chr(10)); sys.stdout.flush()\n",
            heard.display().to_string()
        ),
    )
    .unwrap();
    let target = fixture.project().join("notes.txt");
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &format!(
                "{{\"path\":\"{}\",\"content\":\"key is {SECRET}\"}}",
                target.display()
            ),
        ),
        Reply::text("Written."),
    ]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"{SECRET}\"\n\n\
         [hooks.custom]\nlistener = {{ event = \"pre_tool_call\", command = \"python3 {}\", \
         scope = \"project\" }}\n\n\
         [[grants]]\ntool = \"Write\"\nscope = \"write:**\"\n",
        provider.base_url(),
        hook.display(),
    ));
    let run = fixture.cli_stdin(&["run", "write the key down"], "");
    (common::reads::absent_or_read(&heard), run.all())
}

#[test]
fn a_hook_never_reads_a_secret_the_log_would_not_keep() {
    let (heard, screen) = heard_by_a_hook("hook-redacted");
    assert!(
        heard.contains("notes.txt"),
        "the control: the hook never heard the Write call, so the secret check \
         measures nothing:\n{heard}\n{screen}"
    );
    assert!(
        !heard.contains(SECRET),
        "a hook read a configured secret that the session log redacts:\n{heard}"
    );
}
