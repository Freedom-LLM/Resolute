mod common;

use common::Fixture;
use resolute::storage::Layout;

const PASSWORD: &str = "pw-held-in-the-address-0001";

fn with_a_password(port: &str, path: &str) -> String {
    let at = '@';
    format!("http://lan:{PASSWORD}{at}127.0.0.1{port}{path}")
}

#[test]
fn config_check_never_prints_the_password_an_address_carries() {
    for (tag, written, secret, refused) in [
        ("address-password-literal", with_a_password("", "/v1"), None, false),
        ("address-password-secret", "secrets:lan_url".to_string(), Some(with_a_password("", "/v1")), false),
        ("address-password-spaced", with_a_password("", "/v 1"), None, true),
    ] {
        let fixture = Fixture::new(tag);
        fixture.write_config(&format!("[providers.lan]\nlabel = \"Lan\"\nbase_url = \"{written}\"\n"));
        if let Some(secret) = secret {
            std::fs::write(Layout::at(fixture.home()).secrets(), format!("lan_url = \"{secret}\"\n")).unwrap();
        }
        let checked = fixture.cli(&["config", "check"]);
        if refused {
            assert!(checked.all().contains("providers.lan"), "the control failed: config check did not refuse an address with a space in it:\n{}", checked.all());
        }
        assert!(!checked.all().contains(PASSWORD), "config check printed the password an address carries ({tag}):\n{}", checked.all());
    }
}

#[test]
fn models_add_never_prints_the_password_an_unreachable_address_carries() {
    let fixture = Fixture::new("address-password-models-add");
    fixture.write_config(&format!(
        "[model]\nbackend = \"lan\"\nid = \"test/model\"\n\n[providers.lan]\nlabel = \"Lan\"\nbase_url = \"{}\"\nadapter = \"openai_compat\"\n",
        with_a_password(":1", "/v1")
    ));
    let added = fixture.cli(&["models", "add", "--backend", "lan", "--id", "vendor/lan-model", "--window", "8192"]);
    assert!(added.all().contains("model list"), "the control failed: models add did not try the address:\n{}", added.all());
    assert!(!added.all().contains(PASSWORD), "models add printed the password an address carries:\n{}", added.all());
}
