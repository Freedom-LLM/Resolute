mod common;

use common::{Billing, FakeProvider, Fixture, Reply};

const CREDITS: &str = r#"{"data":{"total_credits":42.5,"total_usage":12.34}}"#;
const KEY: &str =
    r#"{"data":{"label":"beta key","usage":12.34,"limit":null,"is_free_tier":false}}"#;
const SUBTRACTED: &str = "$30.16";

struct Run {
    screen: String,
    ok: bool,
    billing: Vec<(String, String)>,
}

fn run_balance(tag: &str, backend: &str, billing: Billing, extra: &[&str]) -> Run {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start_with_billing(vec![Reply::text("Done.")], billing);
    let provider_key = match backend {
        "openai_compat" => "openrouter",
        other => other,
    };
    let serving_backend = match backend {
        "openai_compat" => provider_key,
        _ => "custom",
    };

    fixture.write_config(&format!(
        "[model]\nbackend = \"{serving_backend}\"\nid = \"test/model\"\nbase_url = \"{url}\"\n\
         api_key = \"operator-key\"\n\n\
         [providers.{provider_key}]\nbase_url = \"{url}\"\napi_key = \"operator-key\"\n",
        url = provider.base_url()
    ));
    let dir = fixture.home().join("models").join("test_model");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.toml"),
        format!(
            "[model]\nid = \"test/model\"\nname = \"test\"\nbackend = \"{backend}\"\n\
             license_class = \"open_weights\"\n\n\
             [connection]\nconfig_key = \"{provider_key}\"\n\n\
             [context]\nwindow = 65536\n\n\
             [capabilities]\ninstruction_tier = \"high\"\n"
        ),
    )
    .unwrap();

    let turn = fixture.cli(&["run", "say done"]);
    assert!(
        turn.all().contains("Done."),
        "the session did not run, so there is no serving model to bill against: {}",
        turn.all()
    );

    let mut args = vec!["usage", "--balance"];
    args.extend_from_slice(extra);
    let out = fixture.cli(&args);
    Run {
        screen: out.all(),
        ok: out.ok,
        billing: provider.billing_requests(),
    }
}

#[test]
fn the_providers_own_figures_reach_the_screen() {
    let run = run_balance(
        "balance-live",
        "openai_compat",
        Billing {
            credits: Ok(CREDITS.to_string()),
            key: Ok(KEY.to_string()),
        },
        &[],
    );
    println!("{}", run.screen);

    assert!(run.ok, "the command failed: {}", run.screen);
    assert!(
        run.screen
            .contains("Account Balance (as reported by provider)"),
        "the balance header is missing: {}",
        run.screen
    );
    assert!(
        run.screen.contains("$42.50"),
        "the credits figure never reached the screen: {}",
        run.screen
    );
    assert!(
        run.screen.contains("$12.34"),
        "the spend figure never reached the screen: {}",
        run.screen
    );
    assert!(
        run.screen.contains("spent (this key)"),
        "the per-key line is missing, so `/key` was never asked: {}",
        run.screen
    );
    assert!(
        run.screen.contains("beta key"),
        "the key's own label is missing: {}",
        run.screen
    );
    assert!(
        run.screen.contains("Last updated:"),
        "the layout ends with a stamp: {}",
        run.screen
    );

    let paths: Vec<&str> = run.billing.iter().map(|(line, _)| line.as_str()).collect();
    assert!(
        paths.iter().any(|line| line.contains("/credits"))
            && paths.iter().any(|line| line.ends_with("/key HTTP/1.1")),
        "both endpoints should have been asked: {paths:?}"
    );
    for (line, authorization) in &run.billing {
        assert_eq!(
            authorization.to_ascii_lowercase(),
            "authorization: bearer operator-key",
            "{line} was sent without the operator's key"
        );
    }
}

#[test]
fn a_remaining_balance_is_never_computed_by_subtraction() {
    let run = run_balance(
        "balance-nosub",
        "openai_compat",
        Billing {
            credits: Ok(CREDITS.to_string()),
            key: Ok(KEY.to_string()),
        },
        &[],
    );
    println!("{}", run.screen);
    assert!(
        !run.screen.contains(SUBTRACTED),
        "{SUBTRACTED} is `total_credits - total_usage`, a number no provider \
         sent: {}",
        run.screen
    );
    assert!(
        run.screen.contains("not a remaining balance"),
        "the operator is not told why there is no remaining figure: {}",
        run.screen
    );
}

#[test]
fn a_remaining_figure_the_provider_sends_is_shown_as_remaining() {
    let run = run_balance(
        "balance-remaining",
        "openai_compat",
        Billing {
            credits: Ok(CREDITS.to_string()),
            key: Ok(r#"{"data":{"usage":1.5,"limit_remaining":8.5}}"#.to_string()),
        },
        &[],
    );
    println!("{}", run.screen);
    assert!(
        run.screen.contains("key limit remaining: $8.50"),
        "a remaining figure the provider sent was not shown as one: {}",
        run.screen
    );
    assert!(
        !run.screen.contains("not a remaining balance"),
        "the no-remaining note fired while a remaining figure was on screen: {}",
        run.screen
    );
}

#[test]
fn an_endpoint_that_refuses_is_reported_as_what_it_did_and_nothing_is_estimated() {
    let run = run_balance(
        "balance-401",
        "openai_compat",
        Billing {
            credits: Err(401),
            key: Ok(KEY.to_string()),
        },
        &[],
    );
    println!("{}", run.screen);
    assert!(!run.ok, "a refused query reported success: {}", run.screen);
    assert!(
        run.screen.contains("401"),
        "Error copy: the status the provider actually returned is what happened: {}",
        run.screen
    );
    assert!(
        run.screen.contains("resolute usage --all"),
        "Error copy: there is no next step: {}",
        run.screen
    );
    for guess in ["expired", "invalid key", "out of credit", "revoked"] {
        assert!(
            !run.screen.to_lowercase().contains(guess),
            "a cause was invented that was never observed ({guess}): {}",
            run.screen
        );
    }
    assert!(
        !run.screen.contains('$'),
        "a figure was shown for a query that failed: {}",
        run.screen
    );
}

#[test]
fn the_key_endpoint_failing_does_not_lose_the_credits() {
    let run = run_balance(
        "balance-nokey",
        "openai_compat",
        Billing {
            credits: Ok(CREDITS.to_string()),
            key: Err(404),
        },
        &[],
    );
    println!("{}", run.screen);
    assert!(run.ok, "the command failed: {}", run.screen);
    assert!(
        run.screen.contains("$42.50"),
        "the credits endpoint answered and its figure was dropped: {}",
        run.screen
    );
    assert!(
        run.screen.contains("Not answered") && run.screen.contains("404"),
        "a missing line is owed its reason: {}",
        run.screen
    );
    assert!(
        !run.screen.contains("spent (this key)"),
        "a per-key figure was shown for an endpoint that never answered: {}",
        run.screen
    );
}

#[test]
fn a_backend_that_declares_no_balance_is_never_asked() {
    let run = run_balance(
        "balance-anthropic",
        "anthropic",
        Billing {
            credits: Ok(CREDITS.to_string()),
            key: Ok(KEY.to_string()),
        },
        &[],
    );
    println!("{}", run.screen);
    assert!(
        run.screen
            .contains("Account balance not available for this backend"),
        "the declared sentence is missing: {}",
        run.screen
    );
    assert!(
        run.billing.is_empty(),
        "a backend declaring `supports_account_balance = false` was queried \
         anyway: {:?}",
        run.billing
    );
}

#[test]
fn json_carries_the_figures_the_provider_sent() {
    let run = run_balance(
        "balance-json",
        "openai_compat",
        Billing {
            credits: Ok(CREDITS.to_string()),
            key: Ok(KEY.to_string()),
        },
        &["--json"],
    );
    println!("{}", run.screen);
    let doc: serde_json::Value = serde_json::from_str(run.screen.trim())
        .unwrap_or_else(|err| panic!("{err}: {}", run.screen));
    assert_eq!(doc["supports_account_balance"], serde_json::json!(true));
    assert_eq!(doc["balance"]["total_credits"], serde_json::json!(42.5));
    assert_eq!(doc["balance"]["total_usage"], serde_json::json!(12.34));
    assert_eq!(doc["balance"]["key_label"], serde_json::json!("beta key"));
    assert_eq!(
        doc["balance"]["limit_remaining"],
        serde_json::Value::Null,
        "a remaining balance appeared in JSON that no provider sent"
    );
}

#[test]
fn a_provider_configured_only_as_the_model_is_asked_for_its_balance() {
    let fixture = Fixture::new("balance-model-only");
    let provider = FakeProvider::start_with_billing(
        vec![Reply::text("Done.")],
        Billing {
            credits: Ok(CREDITS.to_string()),
            key: Ok(KEY.to_string()),
        },
    );
    fixture.write_config(&format!(
        "[model]\nbackend = \"openrouter\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"operator-key\"\n",
        provider.base_url()
    ));
    let turn = fixture.cli(&["run", "say done"]);
    assert!(turn.all().contains("Done."), "the session did not run: {}", turn.all());
    let out = fixture.cli(&["usage", "--balance"]);
    println!("{}", out.all());
    assert!(
        out.ok && out.all().contains("$42.50"),
        "an OpenRouter model set up in [model] alone was not asked for its balance: {}",
        out.all()
    );
    assert!(
        !provider.billing_requests().is_empty(),
        "the billing endpoint was never asked: {}",
        out.all()
    );
}

#[test]
fn a_local_provider_configured_as_the_model_is_self_hosted_in_usage() {
    let fixture = Fixture::new("usage-local");
    let provider = FakeProvider::start(vec![Reply::Text { content: "Done.".into(), cost: Some(0.5), tokens_in: 10 }]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"ollama\"\nid = \"test/model\"\nbase_url = \"{}\"\n",
        provider.base_url()
    ));
    let turn = fixture.cli(&["run", "say done"]);
    assert!(turn.all().contains("Done."), "the session did not run: {}", turn.all());
    let out = fixture.cli(&["usage"]);
    println!("{}", out.all());
    assert!(
        out.all().contains("Self-hosted backend: no API cost"),
        "a session served by Ollama is not called self-hosted: {}",
        out.all()
    );
    assert!(!out.all().contains("$0.5"), "a cost was shown for a local model: {}", out.all());
}
