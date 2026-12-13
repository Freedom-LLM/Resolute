mod common;

use common::Fixture;

const BOT: &str = "scout_bot";

fn install_agent(fixture: &Fixture) {
    let dir = fixture.root.join("pkg-scout");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"Scout validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n\n\
             [platforms]\ntelegram = \"@{BOT}\"\n"
        ),
    )
    .unwrap();
    assert!(
        fixture.cli(&["agent", "install", dir.to_str().unwrap()]).ok,
        "the probe agent did not install, so nothing below reports a platform channel"
    );
}

fn platform_row(all: &str) -> String {
    common::doctor_row(all, "Bot connections")
}

#[test]
fn a_channel_with_no_allowlist_is_reported_as_one_anybody_reaches() {
    let fixture = Fixture::new("doctor-open-channel");
    install_agent(&fixture);
    fixture.write_config("[agent_runtime]\nmulti_agent = true\n[platforms.telegram]\ntoken = \"123:ABCDEFGHIJKLMNOP\"\n");

    let row = platform_row(&fixture.cli(&["doctor"]).all());
    assert!(
        row.contains("allowed_chat_ids"),
        "a bot anybody who knows its name can talk to reads the same as one \
         restricted to a single conversation:\n{row}"
    );
    assert!(
        row.contains(resolute::agents::connector::NO_ALLOWLIST_WARNING),
        "the report words the exposure a second way, so the two can disagree:\n{row}"
    );
}

#[test]
fn a_channel_with_an_allowlist_says_how_many_conversations_it_answers() {
    let fixture = Fixture::new("doctor-held-channel");
    install_agent(&fixture);
    fixture.write_config(
        "[agent_runtime]\nmulti_agent = true\n[platforms]\nallowed_chat_ids = [\"12345\", \"67890\"]\n\n\
         [platforms.telegram]\ntoken = \"123:ABCDEFGHIJKLMNOP\"\n",
    );

    let row = platform_row(&fixture.cli(&["doctor"]).all());
    assert!(
        row.contains("2 conversation(s) reach the agent"),
        "the row does not say how many conversations reach the agent:\n{row}"
    );
    assert!(
        !row.contains("allowed_chat_ids"),
        "a channel that names the conversations it answers is reported as open to \
         anyone:\n{row}"
    );
}

#[test]
fn control_a_channel_with_no_token_is_reported_before_either_of_those() {
    let fixture = Fixture::new("doctor-no-token");
    install_agent(&fixture);
    fixture.write_config("[agent_runtime]\nmulti_agent = true\n[model]\nid = \"test/model\"\n");

    let row = platform_row(&fixture.cli(&["doctor"]).all());
    assert!(
        row.contains("not connected"),
        "an agent declaring a channel with no token is reported as connected:\n{row}"
    );
}

#[test]
fn a_person_list_tightens_reach_without_a_silent_upgrade_disconnect() {
    let fixture = Fixture::new("doctor-person-list-upgrade");
    install_agent(&fixture);
    fixture.write_config("[agent_runtime]\nmulti_agent = true\n[platforms]\nallowed_chat_ids=['12345']\n[platforms.telegram]\ntoken='123:ABCDEFGHIJKLMNOP'\n");
    let row = platform_row(&fixture.cli(&["doctor"]).all());
    assert!(row.contains("group conversations are blocked") && row.contains("allowed_user_ids") && row.contains("Group permission approval remains disabled"), "{row}");
    let second = fixture.root.join("pkg-scribe");
    std::fs::create_dir(&second).unwrap();
    let manifest = std::fs::read_to_string(fixture.root.join("pkg-scout/resolute.toml")).unwrap()
        .replace("name = \"scout\"", "name = \"scribe\"")
        .replace("@scout_bot", "@scribe_bot");
    std::fs::write(second.join("resolute.toml"), manifest).unwrap();
    let installed = fixture.cli(&["agent", "install", second.to_str().unwrap()]);
    assert!(installed.ok, "{}", installed.all());
    let provider = common::FakeProvider::start(vec![common::Reply::text("Done.")]);
    fixture.write_config(&format!("[agent_runtime]\nmulti_agent = true\n[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n[platforms]\nallowed_chat_ids=['12345']\n[platforms.telegram]\ntoken='123:ABCDEFGHIJKLMNOP'\n", provider.base_url()));
    let run = fixture.cli(&["run", "hello"]);
    assert!(run.all().contains("telegram") && run.all().contains("group conversations are blocked"), "{}", run.all());
    assert_eq!(run.all().matches(resolute::agents::connector::PERSON_ALLOWLIST_WARNING).count(), 1,
        "the owner must get one notice, with the group-person procedure: {}", run.all());
    assert!(row.contains("allowed_user_ids") && row.contains("restart the daemon") && row.contains("under \"Allowing people\""), "{row}");
}

#[test]
fn with_multi_agent_off_a_fresh_install_with_no_token_is_green_and_names_its_own_agent() {
    let fixture = Fixture::new("doctor-own-agent-no-token");
    install_agent(&fixture);
    fixture.write_config("[model]\nid = \"test/model\"\n\n[operator]\nagent_name = \"Spark\"\n");

    let row = platform_row(&fixture.cli(&["doctor"]).all());
    assert!(row.contains("GREEN") && row.contains("Spark (the install's own agent)"), "{row}");
    assert!(row.contains("`scout` declare(s) a chat bot in a manifest, which is not used until `agent_runtime.multi_agent` is on"), "{row}");
}

#[test]
fn with_multi_agent_off_a_fresh_install_with_a_token_and_an_allowlist_is_green_and_says_who_answers() {
    let fixture = Fixture::new("doctor-own-agent-held");
    fixture.write_config(
        "[platforms]\nallowed_chat_ids = [\"12345\", \"67890\"]\n\n\
         [platforms.telegram]\ntoken = \"123:ABCDEFGHIJKLMNOP\"\n",
    );

    let row = platform_row(&fixture.cli(&["doctor"]).all());
    assert!(row.contains("GREEN"), "a fresh install with a token and an allowlist is not reported as fine: {row}");
    assert!(row.contains("telegram: answered by your agent (the install's own agent)") && row.contains("2 conversation(s) reach the agent"), "{row}");
    assert!(!row.contains("not used until"), "a fresh install is told about a setting it does not have: {row}");
    assert!(row.contains("Chat has no spending cap") && row.contains("Private chats you list read your shared memory."), "{row}");
}

#[test]
fn with_multi_agent_off_a_token_with_no_allowlist_is_yellow_and_names_the_key() {
    let fixture = Fixture::new("doctor-own-agent-open");
    fixture.write_config("[platforms.telegram]\ntoken = \"123:ABCDEFGHIJKLMNOP\"\n");

    let row = platform_row(&fixture.cli(&["doctor"]).all());
    assert!(row.contains("YELLOW") && row.contains(resolute::agents::connector::NO_ALLOWLIST_WARNING), "{row}");
}
