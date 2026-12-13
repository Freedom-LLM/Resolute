use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn scratch() -> std::path::PathBuf {
    match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
        Some(chosen) => std::path::PathBuf::from(chosen),
        None => resolute::storage::scratch::root(),
    }
}

fn doctor_lines(home: &std::path::Path) -> String {
    let out = Command::new(BIN)
        .args(["doctor"])
        .env("RESOLUTE_HOME", home)
        .env("NO_COLOR", "1")
        .output()
        .expect("resolute ran");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn status_of(text: &str, row: &str) -> Option<String> {
    text.lines()
        .find(|line| line.contains(row))
        .and_then(|line| line.split_whitespace().next().map(str::to_string))
}

#[test]
fn the_normal_absence_of_a_model_or_a_server_is_not_a_red_on_a_fresh_install() {
    let home = scratch().join(format!("fresh-doctor-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&home);
    std::fs::write(
        home.join("config.toml"),
        "[model]\nbackend = \"custom\"\nid = \"t\"\nbase_url = \"http://127.0.0.1:1/x\"\n\
         api_key = \"test-key-that-is-long-enough\"\n",
    )
    .expect("config written");

    let no_model_home = scratch().join(format!("fresh-doctor-nomodel-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&no_model_home);
    std::fs::write(no_model_home.join("config.toml"), "sandbox = true\n").expect("config written");

    let text = doctor_lines(&no_model_home);
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&no_model_home);

    assert_ne!(
        status_of(&text, "License class").as_deref(),
        Some("RED"),
        "having no model to classify is the ordinary state of a fresh install, not a fault the \
         operator can act on, so `License class` must not read RED:\n{text}"
    );
    assert_ne!(
        status_of(&text, "Connected servers").as_deref(),
        Some("RED"),
        "having no MCP server configured is a normal setup, not a fault, so `Connected servers` \
         must not read RED:\n{text}"
    );
}

#[test]
fn a_red_for_a_configuration_that_will_not_parse_names_where_it_broke() {
    let home = scratch().join(format!("doctor-broken-config-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&home);
    std::fs::write(home.join("config.toml"), "[models.x\nprovider = \"openai\n").unwrap();

    let said = doctor_lines(&home);
    assert_eq!(
        status_of(&said, "Config valid").as_deref(),
        Some("RED"),
        "a configuration that will not parse is not reported as a red:\n{said}"
    );
    let mut rows = said.lines().skip_while(|line| !line.contains("Config valid"));
    let head = rows.next().unwrap_or_default().to_string();
    let folded: Vec<&str> = rows
        .take_while(|line| line.starts_with(' ') && !line.trim().is_empty())
        .collect();
    let row = format!("{head} {}", folded.join(" "));
    let unbroken = |text: &str| -> String {
        text.chars().filter(|held| !held.is_whitespace()).collect()
    };
    let run_together = unbroken(&row);
    for wanted in ["line 1", "column", "config.toml"] {
        assert!(
            run_together.contains(&unbroken(wanted)),
            "`{wanted}` is nowhere in the row, so the operator has to run a \
             second command for a location this one already holds:\n{row}\n---\n{said}"
        );
    }
    let _ = std::fs::remove_dir_all(&home);
}
