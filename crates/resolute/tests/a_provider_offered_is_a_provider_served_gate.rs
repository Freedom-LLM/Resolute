fn setup_source() -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/setup/model.rs"),
    )
    .expect("the first-run model question is readable")
}

fn menu_ids(source: &str, menu: &str) -> Vec<String> {
    let header = format!("const {menu}: &[Choice] = &[");
    let block = source
        .split(&header)
        .nth(1)
        .unwrap_or_else(|| panic!("{menu} is in the first-run model question"))
        .split("\n];")
        .next()
        .expect("a menu body");
    let calls = regex::Regex::new(r"\bChoice\s*::").unwrap();
    let literals = regex::Regex::new(r#"(?s)\bChoice\s*::\s*(?:new|noted)\s*\(\s*"([^"\\]*)""#).unwrap();
    let out: Vec<String> = literals.captures_iter(block).map(|capture| capture[1].to_string()).collect();
    assert_eq!(out.len(), calls.find_iter(block).count(), "{menu} contains a Choice whose provider ID was not read");
    assert!(!out.is_empty(), "{menu} was read as empty");
    out
}

#[test]
fn every_provider_the_catalog_offers_resolves_to_an_adapter() {
    assert!(
        !resolute::cli::providers::PROVIDERS.is_empty(),
        "the catalog offers no provider, so this walk checks nothing"
    );
    for provider in resolute::cli::providers::PROVIDERS {
        assert!(
            resolute::gateway::adapter_for_provider(provider.key).is_some(),
            "the catalog offers `{}` and names it {}, and nothing serves it. An \
             operator who picks it has a backend written down and every session \
             refused before the first turn",
            provider.key,
            provider.label
        );
    }
}

#[test]
fn control_a_provider_the_catalog_does_not_carry_resolves_to_nothing() {
    assert!(
        resolute::gateway::adapter_for_provider("not-a-provider").is_none(),
        "a name no catalog row carries resolves to an adapter, so the walk above \
         would pass over a catalog that had gone empty"
    );
}

#[test]
fn every_provider_the_first_run_offers_is_in_the_catalog() {
    let source = setup_source();
    let mut offered: Vec<String> = Vec::new();
    for menu in ["PROVIDER_MENU", "LOCAL_MENU"] {
        offered.extend(menu_ids(&source, menu));
    }
    for id in &offered {
        if id == "skip" {
            continue;
        }
        assert!(
            resolute::cli::providers::find(id).is_some(),
            "the first run offers `{id}` and the provider catalog has no row for \
             it, so nothing knows its endpoint and the answer to `No endpoint is \
             known for backend` is that the two lists disagree"
        );
    }
    for provider in resolute::setup::model::PROVIDERS {
        assert!(
            resolute::cli::providers::find(provider.id).is_some(),
            "the first run names `{}` as a provider it can take a key for, and \
             the provider catalog has no row for it",
            provider.id
        );
    }
}

#[test]
fn a_provider_that_needs_no_endpoint_from_the_operator_carries_one() {
    assert!(
        resolute::cli::providers::PROVIDERS
            .iter()
            .any(|provider| provider.base_url.is_empty()),
        "no provider leaves its endpoint to the operator, so the rule below is never tried"
    );
    for provider in resolute::cli::providers::PROVIDERS {
        if provider.base_url.is_empty() {
            assert!(
                provider.label.to_lowercase().contains("any")
                    || provider.label.to_lowercase().contains("other")
                    || provider.label.to_lowercase().contains("your own"),
                "`{}` carries no endpoint and its label does not say the operator \
                 supplies one, so picking it writes a backend that can never be \
                 reached",
                provider.key
            );
            continue;
        }
        assert!(
            provider.base_url.starts_with("http://") || provider.base_url.starts_with("https://"),
            "`{}` names an endpoint that is not an address: {}",
            provider.key,
            provider.base_url
        );
    }
}

#[test]
fn menu_choices_are_read_across_whitespace_and_constructor_forms() {
    let text = r#"
const MENU: &[Choice] = &[
    Choice::new("first", "First"),
    Choice::new(
        "second", "Second"),
    Choice :: noted (
        "third", "Third", "note"),
];
"#;
    assert_eq!(menu_ids(text, "MENU"), vec!["first", "second", "third"]);
    let unreadable = text.replace("\"second\"", "provider_id");
    assert!(std::panic::catch_unwind(|| menu_ids(&unreadable, "MENU")).is_err());
}
