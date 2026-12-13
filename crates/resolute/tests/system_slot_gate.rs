fn slot() -> String {
    let env = resolute::context::Environment {
        model_id: "vendor/named".to_string(),
        os: "linux".to_string(),
        working_directory: "/work/project".to_string(),
        shell: Some("/bin/bash".to_string()),
        operator: Some("the operator".to_string()),
        agent_name: None,
        time_zone: Some(resolute::daemon::settings::machine_zone()),
        operator_has_an_address: true,
        today_utc: None,
        sandbox: None,
        reachable_agents: Vec::new(),
        unavailable: Vec::new(),
    };
    resolute::context::system_slot("resolute", &env)
}

#[test]
fn the_system_prompt_never_says_where_a_credential_is_kept() {
    let text = slot();
    for pointer in ["secrets", ".toml", "password", "credential"] {
        assert!(
            !text.contains(pointer),
            "the system prompt tells the model `{pointer}`, which is an instruction \
             to go and read it, and a read of that file is the call an operator \
             would rather never see proposed:\n{text}"
        );
    }
}

#[test]
fn control_the_system_prompt_says_what_the_settings_are_for() {
    let text = slot();
    for kept in [
        "operator.email",
        "Nothing here sends mail",
    ] {
        assert!(
            text.contains(kept),
            "the system prompt does not say `{kept}`, so the model is left to \
             guess what the settings are for:\n{text}"
        );
    }
}

#[test]
fn control_a_session_without_an_operator_address_does_not_claim_one() {
    let bare = resolute::context::Environment {
        model_id: "vendor/named".to_string(),
        os: "linux".to_string(),
        working_directory: "/work/project".to_string(),
        shell: None,
        operator: None,
        agent_name: None,
        time_zone: None,
        operator_has_an_address: false,
        today_utc: None,
        sandbox: None,
        reachable_agents: Vec::new(),
        unavailable: Vec::new(),
    };
    let text = resolute::context::system_slot("resolute", &bare);
    assert!(!text.contains("operator.email"), "{text}");
    assert!(!text.contains("agent_email"), "{text}");
    assert!(
        text.contains("Model: vendor/named"),
        "the slot is empty, so the assertions above pass for the wrong reason:\n{text}"
    );
}
