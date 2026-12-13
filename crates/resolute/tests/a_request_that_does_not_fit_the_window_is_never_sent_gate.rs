mod common;

use common::{FakeProvider, Fixture, Reply};

const SECTION: &str = "When a request does not fit the model's window";

fn config(provider: &FakeProvider, window: Option<u64>) -> String {
    let window = window.map_or(String::new(), |w| format!("context_length = {w}\n"));
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n{window}",
        provider.base_url()
    )
}

fn filler(bytes: usize, seed: &str) -> String {
    let words = ["river", "stone", "lamp", "orchard", "copper", "window", "meadow", "ladder"];
    let mut out = String::with_capacity(bytes + 16);
    let mut n = seed.len();
    while out.len() < bytes {
        out.push_str(words[n % words.len()]);
        out.push(if n.is_multiple_of(13) { '\n' } else { ' ' });
        n = n.wrapping_mul(31).wrapping_add(7);
    }
    out
}

fn ordinary_request_bytes() -> usize {
    let provider = FakeProvider::start(vec![Reply::text("Fine."), Reply::text("Fine.")]);
    let fixture = Fixture::new("fit-control-size");
    fixture.write_config(&config(&provider, Some(1_000_000)));
    let said = fixture.cli(&["run", "--no-setup", "hello"]).all();
    let sent = provider.requests();
    assert!(said.contains("Fine."), "the control failed: an ordinary request was not answered:\n{said}");
    assert!(!sent.is_empty(), "the control failed: nothing reached the provider:\n{said}");
    sent[0].to_string().len()
}

fn largest_request_tokens(provider: &FakeProvider) -> usize {
    provider.requests().iter().map(|r| r.to_string().len() / 4).max().unwrap_or(0)
}

#[test]
fn a_message_that_alone_does_not_fit_is_never_sent() {
    let provider = FakeProvider::start(vec![Reply::text("Should not be reached.")]);
    let fixture = Fixture::new("fit-protected");
    fixture.write_config(&config(&provider, Some(4096)));
    let said = fixture.cli(&["run", "--no-setup", "summarize the project"]).all();
    assert!(
        provider.requests().is_empty(),
        "a request larger than the model's window was sent anyway ({} request(s)):\n{said}",
        provider.requests().len()
    );
    assert!(said.contains("was not sent"), "the operator was not told the turn was not sent:\n{said}");
    assert!(said.contains(SECTION), "the refusal does not name the manual section that says how to get past it:\n{said}");
    assert!(!said.contains("Should not be reached."), "an answer arrived for a request that was never sent:\n{said}");
}

fn reads(fixture: &Fixture, prefix: &str, count: usize) -> Reply {
    let calls: Vec<(&str, String)> = (0..count)
        .map(|n| {
            let name = format!("{prefix}{n}.txt");
            std::fs::write(fixture.project().join(&name), filler(10_000, &name)).unwrap();
            ("Read", format!("{{\"path\":\"{name}\"}}"))
        })
        .collect();
    Reply::tools(&calls)
}

#[test]
fn an_unknown_window_is_not_a_window_that_takes_anything() {
    let fixture = Fixture::new("fit-unknown");
    let provider = FakeProvider::start(vec![reads(&fixture, "part", 12), Reply::text("Should not be reached.")]);
    fixture.write_config(&config(&provider, None));
    let said = fixture.cli(&["run", "--no-setup", "read every part"]).all();
    let largest = largest_request_tokens(&provider);
    assert!(!provider.requests().is_empty(), "the control failed: the first request never reached the model:\n{said}");
    assert!(
        largest <= 32_768,
        "a request of about {largest} tokens went to a model whose window Resolute does not know:\n{said}"
    );
    assert!(said.contains(SECTION), "the refusal does not name the manual section that says how to get past it:\n{said}");
    assert!(!said.contains("Should not be reached."), "an answer arrived for a request that was never sent:\n{said}");
}

#[test]
fn an_unknown_window_still_answers_an_ordinary_message_and_says_so_once() {
    let provider = FakeProvider::start(vec![Reply::text("First answer."), Reply::text("Second answer.")]);
    let fixture = Fixture::new("fit-unknown-control");
    fixture.write_config(&config(&provider, None));
    let said = fixture.cli_stdin(&["run", "--no-setup"], "hello\nand again\n").all();
    assert!(said.contains("Second answer."), "an ordinary message to a model of unknown window was not answered:\n{said}");
    assert_eq!(
        said.matches("does not know the context window").count(),
        1,
        "the operator was not told exactly once that the window is unknown:\n{said}"
    );
}

#[test]
fn an_old_result_is_set_aside_so_the_request_fits_and_is_sent() {
    let base = ordinary_request_bytes();
    let window = (base + 46_000) * 3286 / 10_000 + 500;
    let fixture = Fixture::new("fit-old-result");
    let provider = FakeProvider::start(vec![
        reads(&fixture, "first", 4),
        Reply::text("Read the first."),
        reads(&fixture, "second", 4),
        Reply::text("Read the second."),
        Reply::text("Spare."),
    ]);
    fixture.write_config(&config(&provider, Some(window as u64)));
    let said = fixture.cli_stdin(&["run", "--no-setup"], "read the first files\nnow read the second files\n").all();
    let largest = largest_request_tokens(&provider);
    println!("base {base} bytes, window {window}, largest request ~{largest} tokens, {} requests", provider.requests().len());
    assert!(
        provider.requests().len() >= 4,
        "the control failed: the two turns did not both reach the model ({} requests):\n{said}",
        provider.requests().len()
    );
    assert!(largest <= window, "a request of about {largest} tokens was sent to a model whose window is {window}:\n{said}");
    assert!(said.contains("Read the second."), "the second turn never got its answer:\n{said}");
}

fn install(fixture: &Fixture, id: &str, config_key: &str, window: u64, chain: &[&str]) {
    let dir = fixture.home().join("models").join(id.replace('/', "-"));
    std::fs::create_dir_all(&dir).unwrap();
    let chain = chain.iter().map(|m| format!("\"{m}\"")).collect::<Vec<_>>().join(", ");
    std::fs::write(
        dir.join("manifest.toml"),
        format!(
            "[model]\nid = \"{id}\"\nname = \"{id}\"\nbackend = \"openai_compat\"\nlicense_class = \"own\"\n\n\
             [connection]\nconfig_key = \"{config_key}\"\n\n[context]\nwindow = {window}\n\n\
             [capabilities]\ninstruction_tier = \"high\"\n\n[fallback]\nchain = [{chain}]\n"
        ),
    )
    .unwrap();
}

#[test]
fn a_fallback_model_is_held_to_its_own_window_not_the_primarys() {
    let dead = FakeProvider::start(vec![Reply::failure(404, "no such model")]);
    let alive = FakeProvider::start(vec![Reply::text("The fallback model answered.")]);
    let fixture = Fixture::new("fit-fallback");
    install(&fixture, "primary/model", "dead", 1_000_000, &["backup/model"]);
    install(&fixture, "backup/model", "alive", 4096, &[]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"primary/model\"\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.dead]\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.alive]\nbase_url = \"{1}\"\napi_key = \"test-key\"\n",
        dead.base_url(),
        alive.base_url()
    ));
    let said = fixture.cli(&["run", "--no-setup", "which file does auth read first?"]).all();
    assert!(!dead.requests().is_empty(), "the control failed: the primary was never asked:\n{said}");
    assert!(
        alive.requests().is_empty(),
        "a request sized for the primary's window was sent to a fallback whose window is 4096:\n{said}"
    );
    assert!(said.contains("was not sent"), "the operator was not told the fallback's request was not sent:\n{said}");
}

#[test]
fn a_fallback_whose_window_takes_the_request_still_answers() {
    let dead = FakeProvider::start(vec![Reply::failure(404, "no such model")]);
    let alive = FakeProvider::start(vec![Reply::text("The fallback model answered.")]);
    let fixture = Fixture::new("fit-fallback-control");
    install(&fixture, "primary/model", "dead", 1_000_000, &["backup/model"]);
    install(&fixture, "backup/model", "alive", 1_000_000, &[]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"primary/model\"\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.dead]\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.alive]\nbase_url = \"{1}\"\napi_key = \"test-key\"\n",
        dead.base_url(),
        alive.base_url()
    ));
    let said = fixture.cli(&["run", "--no-setup", "which file does auth read first?"]).all();
    assert!(said.contains("The fallback model answered."), "the control failed: the fallback did not answer:\n{said}");
}

#[test]
fn a_server_that_counts_densely_holds_the_next_request_to_what_it_counted() {
    let base = ordinary_request_bytes();
    let window = base * 4 / 10 + 4096;
    let provider = FakeProvider::start(vec![
        Reply::text_at_tokens("First answer.", (base / 2) as u64),
        Reply::text("Should not be reached."),
        Reply::text("Should not be reached."),
    ]);
    let fixture = Fixture::new("fit-measured");
    fixture.write_config(&config(&provider, Some(window as u64)));
    let said = fixture.cli_stdin(&["run", "--no-setup"], "hello\nand again\n").all();
    assert!(said.contains("First answer."), "the control failed: the first request was not answered:\n{said}");
    let carried = provider.requests().iter().filter(|r| r.to_string().contains("and again")).count();
    assert_eq!(
        carried, 0,
        "after the server counted two bytes a token, a request that fits only at four was sent:\n{said}"
    );
    assert!(said.contains("was not sent"), "the operator was not told the second turn was not sent:\n{said}");
}

#[test]
fn a_fallback_stays_held_to_its_own_window_on_every_call_of_the_turn() {
    let base = ordinary_request_bytes();
    let window = base * 3286 / 10_000 + 600;
    let dead = FakeProvider::start(vec![Reply::failure(404, "no such model")]);
    let fixture = Fixture::new("fit-fallback-cycles");
    let alive = FakeProvider::start(vec![reads(&fixture, "part", 2), Reply::text("Read both."), Reply::text("Spare.")]);
    install(&fixture, "primary/model", "dead", 1_000_000, &["backup/model"]);
    install(&fixture, "backup/model", "alive", window as u64, &[]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"primary/model\"\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.dead]\nbase_url = \"{0}\"\napi_key = \"test-key\"\n\n\
         [providers.alive]\nbase_url = \"{1}\"\napi_key = \"test-key\"\n",
        dead.base_url(),
        alive.base_url()
    ));
    let said = fixture.cli(&["run", "--no-setup", "read both parts"]).all();
    let largest = largest_request_tokens(&alive);
    println!("base {base} bytes, fallback window {window}, largest request to it ~{largest} tokens, {} requests", alive.requests().len());
    assert!(!alive.requests().is_empty(), "the control failed: the fallback was never asked:\n{said}");
    assert!(
        largest <= window,
        "a later call of the turn sent about {largest} tokens to a fallback whose window is {window}:\n{said}"
    );
}
