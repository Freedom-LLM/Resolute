#[path = "common/source.rs"]
mod source;

#[path = "common/reads.rs"]
mod reads;

fn rust_sources_under(root: &std::path::Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in reads::absent_or_list(&dir) {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push((path.display().to_string(), reads::must_read(&path)));
            }
        }
    }
    out
}

fn rust_sources() -> Vec<(String, String)> {
    rust_sources_under(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"))
}

const THE_ONE_PLACE: &str = "security/outbound.rs";
const BARE_BUILDER: &str = "reqwest::Client::builder(";

const SPELLED_OUT: &[&str] = &[
    "reqwest::Client::builder(",
    "reqwest::Client::new(",
    "reqwest::Client::default(",
    "reqwest::ClientBuilder::new(",
    "reqwest::ClientBuilder::default(",
    "reqwest::get(",
    "reqwest::blocking::",
];

const ONCE_IMPORTED: &[&str] = &[
    "Client::builder(",
    "Client::new(",
    "Client::default(",
    "ClientBuilder::new(",
    "ClientBuilder::default(",
    "blocking::",
];

const WHERE_A_REDIRECT_IS_CHOSEN_AGAIN: &[(&str, &str)] = &[];

fn the_clients_built(shipping: &str) -> Vec<String> {
    let mut built: Vec<String> = SPELLED_OUT.iter().filter(|needle| shipping.contains(*needle)).map(|needle| needle.to_string()).collect();
    let imports: Vec<&str> = shipping
        .split(';')
        .map(str::trim)
        .filter(|statement| statement.lines().last().is_some_and(|line| line.trim_start().starts_with("use ") && line.contains("reqwest")))
        .collect();
    for import in &imports {
        let import = import.lines().last().unwrap_or_default();
        if import.contains(" as ") || import.contains("::*") || import.contains("get") {
            built.push(format!("`{}` brings a client into scope under another spelling", import.trim()));
        }
        if import.contains("Client") || import.contains("blocking") {
            built.extend(ONCE_IMPORTED.iter().filter(|needle| shipping.contains(*needle)).map(|needle| format!("{needle} after `{}`", import.trim())));
        }
    }
    built
}

fn the_census(root: &std::path::Path) -> Result<usize, String> {
    let mut faults = Vec::new();
    let mut builders = 0;
    for (path, text) in rust_sources_under(root) {
        let shipping = source::calls_on_one_line(&source::strip_test_blocks(&text));
        let built = the_clients_built(&shipping);
        if !built.is_empty() {
            builders += 1;
            if !path.ends_with(THE_ONE_PLACE) {
                faults.push(format!("{path} builds a client itself: {built:?}"));
            }
        }
        if !path.ends_with(THE_ONE_PLACE)
            && shipping.contains(".redirect(")
            && !WHERE_A_REDIRECT_IS_CHOSEN_AGAIN.iter().any(|(allowed, _)| path.ends_with(allowed))
        {
            faults.push(format!("{path} chooses its own redirect policy on a client"));
        }
    }
    if builders != 1 {
        faults.push(format!("{builders} file(s) build an HTTP client; exactly one should, the place that decides whether a client follows a redirect"));
    }
    match faults.is_empty() {
        true => Ok(builders),
        false => Err(faults.join("\n  ")),
    }
}

#[test]
fn every_client_this_product_builds_stays_where_it_was_sent() {
    let sources = rust_sources();
    assert!(
        sources.len() > 100,
        "the walk read {} files, so it is not reading the tree",
        sources.len()
    );
    if let Err(faults) = the_census(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")) {
        panic!(
            "these build an HTTP client, or choose its redirects, outside the one place that \
             refuses a redirect, so what they carry travels wherever the far end points:\n  {faults}"
        );
    }
    for (file, why) in WHERE_A_REDIRECT_IS_CHOSEN_AGAIN {
        assert!(!why.trim().is_empty(), "{file} chooses its redirects with no reason written down");
        assert!(
            sources.iter().any(|(path, text)| path.ends_with(file) && source::calls_on_one_line(&source::strip_test_blocks(text)).contains(".redirect(")),
            "{file} is allowed to choose its redirects and no longer does, so the row allows nothing. Delete it."
        );
    }
}

#[test]
fn control_a_client_built_any_other_way_is_named() {
    let sources = rust_sources();
    let (_, the_one) = sources
        .iter()
        .find(|(path, _)| path.ends_with(THE_ONE_PLACE))
        .unwrap_or_else(|| panic!("the one place that builds a client is not in the tree"));
    for (name, planted) in [
        ("new", "fn f() { let client = reqwest::Client::new(); }\n"),
        ("default", "fn f() { let client = reqwest::Client::default(); }\n"),
        ("builder-type", "fn f() { let client = reqwest::ClientBuilder::new().build(); }\n"),
        ("get", "async fn f() { let _ = reqwest::get(\"https://example.test\").await; }\n"),
        ("blocking", "fn f() { let client = reqwest::blocking::Client::builder().build(); }\n"),
        ("imported", "use reqwest::Client;\nfn f() { let client = Client::builder().build(); }\n"),
        ("aliased", "use reqwest as web;\nfn f() { let client = web::Client::new(); }\n"),
        ("redirect", "fn f() { let client = crate::security::outbound::a_client_that_stays_where_it_was_sent().redirect(reqwest::redirect::Policy::limited(10)); }\n"),
        ("split-builder", "fn f() { let client = reqwest::Client::builder\n    ().build(); }\n"),
        ("spaced-new", "fn f() { let client = reqwest::Client :: new (); }\n"),
        ("spaced-redirect", "fn f() { let client = crate::security::outbound::a_client_that_stays_where_it_was_sent()\n    .redirect (reqwest::redirect::Policy::limited(10)); }\n"),
    ] {
        let root = resolute::storage::scratch::root().join(format!("client-census-plant-{name}-{}", resolute::session::live::new_id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("security")).unwrap();
        std::fs::write(root.join(THE_ONE_PLACE), the_one).unwrap();
        assert!(the_census(&root).is_ok(), "the control failed: the one place alone was not clean: {:?}", the_census(&root));
        std::fs::write(root.join("planted.rs"), planted).unwrap();
        let named = the_census(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            named.as_ref().is_err_and(|faults| faults.contains("planted.rs")),
            "a client built as `{name}` outside the one place was not named: {named:?}"
        );
    }
    let quiet = "fn f(client: &reqwest::Client) { let other = crate::cli::client::Client::new(); }\n";
    assert!(the_clients_built(quiet).is_empty(), "a reqwest type in a signature, or another crate's Client, was read as a client being built");
}

#[test]
fn control_the_one_place_refuses_a_redirect_and_the_walk_can_see_it() {
    let sources = rust_sources();
    let (_, text) = sources
        .iter()
        .find(|(path, _)| path.ends_with(THE_ONE_PLACE))
        .unwrap_or_else(|| panic!("the one place that builds a client is not in the tree"));
    let shipping = source::calls_on_one_line(&source::strip_test_blocks(text));

    assert!(
        shipping.contains(BARE_BUILDER),
        "the walk above matches a spelling the one place does not use, so it \
         would report zero however many clients were built"
    );
    assert!(
        shipping.contains("redirect::Policy::none()"),
        "the one place that builds every client does not refuse a redirect"
    );
}

#[test]
fn a_redirect_is_reported_as_a_redirect_and_not_as_something_unknown() {
    use resolute::gateway::error::from_status;
    use resolute::gateway::AdapterError;

    for status in [300u16, 302, 307, 308] {
        let said = match from_status(status, "", false, None) {
            AdapterError::InvalidRequest(said) => said,
            other => panic!("a {status} is reported as {other:?}"),
        };
        assert!(
            said.contains(&status.to_string()),
            "the operator is told a request was refused and not that the \
             endpoint redirected it: {said}"
        );
        assert!(
            said.contains("Nothing was sent there"),
            "the operator is told about a redirect and not that their \
             credentials stayed where they were: {said}"
        );
    }
    assert!(
        !matches!(from_status(200, "", false, None), AdapterError::InvalidRequest(_)),
        "an ordinary status is being read as a redirect"
    );
}
