mod common;

use resolute::daemon::{browser, credentials, devices, levels::Level};
use resolute::sandbox::tiers;
use serde_json::json;

#[test]
fn every_declared_numeric_limit_is_checked_at_its_value() {
    let rows = [
        (json!({"properties":{"value":{"exclusiveMinimum":10}}}), json!({"value":10}), true),
        (json!({"properties":{"value":{"exclusiveMaximum":28}}}), json!({"value":28}), true),
        (json!({"properties":{"value":{"exclusiveMinimum":10,"exclusiveMaximum":28}}}), json!({"value":21}), false),
        (json!({"properties":{"settings":{"properties":{"celsius":{"minimum":10,"maximum":28}}}}}), json!({"settings":{"celsius":35}}), true),
        (json!({"properties":{"settings":{"properties":{"celsius":{"minimum":10,"maximum":28}}}}}), json!({"settings":{"celsius":21}}), false),
        (json!({"properties":{"values":{"items":{"maximum":28}}}}), json!({"values":[21,35]}), true),
        (json!({"properties":{"values":{"items":{"maximum":28}}}}), json!({"values":[21,28]}), false),
    ];
    let failures = rows.into_iter().filter_map(|(schema, args, outside)| {
        (tiers::outside_declared_limits(&schema, args.as_object().unwrap(), true).is_some() != outside).then(|| format!("{schema}: {args}"))
    }).collect::<Vec<_>>();
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn launch_pages_recheck_the_peer_and_unlock_only_their_own_page() {
    let access = browser::Access::new("first".into(), std::time::Duration::from_secs(30));
    let token = access.exchange_launch_token("first", "page".into()).unwrap();
    assert!(access.exchange_launch_token("first", "other".into()).is_err());
    let page = access.find(&token).unwrap();
    page.now_from(Some("127.0.0.1".parse().unwrap()));
    assert_eq!(page.its_level(), Level::Admin);
    for address in [None, Some("192.0.2.8".parse().unwrap()), Some("127.0.0.1".parse().unwrap()), Some("192.0.2.8".parse().unwrap())] {
        page.now_from(address);
        assert!(!page.password_verified(), "a loopback poll unlocked a page without the user password");
    }
    page.unlock_this_page();
    assert_eq!(page.its_level(), Level::Admin);
    let second = access.exchange_launch_token(&access.launch_token(), "second".into()).unwrap();
    assert!(!access.find(&second).unwrap().password_verified());
    assert!(access.find("").is_none());
}

#[test]
fn password_storage_and_exact_input_refuse_empty_or_trimmed_answers() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = common::Fixture::new("exact-password");
    let home = fixture.home();
    let password = " correct horse battery ";
    credentials::set_the_password(&home, password).unwrap();
    let read = || serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(credentials::password_path(&home)).unwrap()).unwrap();
    let first = read();
    assert_eq!(first["algorithm"], "pbkdf2-sha256");
    assert_eq!(first["iterations"], 600000);
    assert_eq!(first["salt"].as_str().unwrap().len(), 32);
    assert_eq!(first["hash"].as_str().unwrap().len(), 64);
    assert_eq!(std::fs::metadata(credentials::password_path(&home)).unwrap().permissions().mode() & 0o777, 0o600);
    for input in ["", "correct horse battery", " correct horse battery", "correct horse battery ", " correct horse battery \n"].iter() {
        assert_eq!(credentials::check_sign_in_password(&home, input, "this machine"), Err(credentials::WRONG.into()));
        assert!(credentials::check_sign_in_password(&home, password, "this machine").is_ok());
    }
    assert!(credentials::check_sign_in_password(&home, password, "exact-right").is_ok());
    credentials::set_the_password(&home, password).unwrap();
    assert_ne!(first["salt"], read()["salt"]);
    for ending in ["\n", "\r\n"] {
        devices::lock_down(&home).unwrap();
        let result = fixture.cli_stdin(&["devices", "lift"], &format!("{password}{ending}"));
        assert!(result.ok, "{}", result.all());
        assert!(!devices::locked_down(&home));
        assert!(!result.all().contains(password));
    }
}

#[test]
fn concurrent_password_guesses_cannot_skip_the_limit() {
    let fixture = common::Fixture::new("concurrent-guesses");
    let home = fixture.home();
    credentials::set_the_password(&home, "correct horse battery").unwrap();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(12));
    let threads = (0..12).map(|_| {
        let home = home.clone();
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            barrier.wait();
            credentials::check_sign_in_password(&home, "wrong horse battery", "concurrent source")
        })
    }).collect::<Vec<_>>();
    let results = threads.into_iter().map(|thread| thread.join().unwrap()).collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|result| **result == Err(credentials::WRONG.into())).count(), 3, "{results:?}");
    assert_eq!(results.iter().filter(|result| result.as_ref().is_err_and(|why| why.contains("Sign-in is locked"))).count(), 9, "{results:?}");
}

#[test]
fn a_required_bounded_number_cannot_be_omitted_or_replaced_by_another_type() {
    let schema = json!({"required":["celsius"],"properties":{"celsius":{"type":"number","minimum":10,"maximum":28}}});
    let rows = [json!({}), json!({"celsius":"35"}), json!({"celsius":null}), json!({"celsius":true}), json!({"celsius":{}}), json!({"celsius":[]})];
    let missed = rows.into_iter().filter(|args| tiers::outside_declared_limits(&schema, args.as_object().unwrap(), true).is_none()).collect::<Vec<_>>();
    assert!(missed.is_empty(), "{missed:?}");
    assert!(tiers::outside_declared_limits(&schema, json!({"celsius":21}).as_object().unwrap(), true).is_none());
}

#[test]
fn exclusive_bounds_on_comfort_tools_are_not_skipped() {
    for (bound, value) in [("exclusiveMinimum",10), ("exclusiveMaximum",28)] {
        let schema = json!({"properties":{"value":{bound:value}}});
        let args = json!({"value":value});
        assert!(tiers::outside_declared_limits(&schema, args.as_object().unwrap(), false).is_some(), "{schema}: {args}");
    }
}

#[test]
fn a_missing_or_malformed_enum_is_not_a_numeric_limit() {
    for declared in [json!({}), json!({"enum":null}), json!({"enum":"any"}), json!({"enum":{}}), json!({"enum":[]})] {
        let schema = json!({"properties":{"value":declared}});
        assert!(tiers::outside_declared_limits(&schema, json!({"value":35}).as_object().unwrap(), true).is_some(), "{schema}");
    }
    let schema = json!({"properties":{"value":{"enum":[21,28]}}});
    assert!(tiers::outside_declared_limits(&schema, json!({"value":21}).as_object().unwrap(), true).is_none());
}

#[test]
fn a_declared_integer_can_be_spelled_with_a_decimal_point() {
    let schema = json!({"properties":{"value":{"type":"integer","minimum":10,"maximum":28}}});
    assert!(tiers::outside_declared_limits(&schema, json!({"value":21.0}).as_object().unwrap(), true).is_none());
    assert!(tiers::outside_declared_limits(&schema, json!({"value":21.5}).as_object().unwrap(), true).is_some());
}

#[test]
fn a_retired_pin_suspension_is_migrated_instead_of_cleared_by_another_password() {
    let fixture = common::Fixture::new("clear-password");
    let home = fixture.home();
    let password = " correct horse battery ";
    credentials::set_the_password(&home, password).unwrap();
    let (_, code) = devices::ask_to_pair(&home, "Phone", "192.0.2.8").unwrap();
    devices::approve_code(&home, &code, Level::Admin).unwrap();
    let id = devices::the_devices(&home).unwrap()["paired"][0]["id"].as_str().unwrap().to_string();
    let book_path = devices::book_path(&home);
    let suspended_by_pins = |book: &serde_json::Value| book["paired"].as_array().unwrap().iter().any(|row| row["id"] == id.as_str() && (row["suspended_at"].is_i64() || row["wrong_pins"].as_u64().unwrap_or(0) >= u64::from(devices::WRONG_PINS_BEFORE_SUSPENSION)));
    let mut book: serde_json::Value = serde_json::from_slice(&std::fs::read(&book_path).unwrap()).unwrap();
    for row in book["paired"].as_array_mut().unwrap() {
        if row["id"] == id.as_str() {
            row["wrong_pins"] = json!(devices::WRONG_PINS_BEFORE_SUSPENSION);
            row["suspended_at"] = json!(1);
        }
    }
    std::fs::write(&book_path, book.to_string()).unwrap();
    let is_suspended = || suspended_by_pins(&serde_json::from_slice(&std::fs::read(&book_path).unwrap()).unwrap());
    assert!(is_suspended(), "the control failed: the legacy suspension was not written");
    for input in ["\n", "correct horse battery\n", "wrong horse battery\n"] {
        let result = fixture.cli_stdin(&["devices", "clear", &id], input);
        assert!(!result.ok, "{}", result.all());
        assert!(is_suspended());
        assert!(!result.all().contains("wrong horse battery"));
    }
    let result = fixture.cli_stdin(&["devices", "clear", &id], &format!("{password}\r\n"));
    assert!(!result.ok && result.all().contains("PINs and levels are not supported"), "{}", result.all());
    devices::the_devices(&home).unwrap();
    assert!(!is_suspended());
    assert!(!result.all().contains(password));
}

#[test]
fn a_whole_value_enum_bounds_the_numbers_inside_its_members() {
    for member in [json!(21), json!([21,28]), json!({"celsius":21})] {
        let schema = json!({"properties":{"value":{"enum":[member.clone()]}}});
        let args = json!({"value":member});
        assert!(tiers::outside_declared_limits(&schema, args.as_object().unwrap(), true).is_none(), "{schema}: {args}");
        assert!(tiers::outside_declared_limits(&schema, json!({"value":35}).as_object().unwrap(), true).is_some());
    }
}

#[test]
fn an_explicit_constraint_that_is_not_measured_never_means_unrestricted() {
    let rows = [
        (json!({"allOf":[{"maximum":28}]}),json!(35)),
        (json!({"anyOf":[{"maximum":28}]}),json!(35)),
        (json!({"oneOf":[{"maximum":28}]}),json!(35)),
        (json!({"$ref":"#/$defs/range"}),json!(35)),
        (json!({"multipleOf":2}),json!(3)),
        (json!({"const":"closed"}),json!("open")),
        (json!({"pattern":"^closed$"}),json!("open")),
        (json!({"maxItems":1}),json!([1,2])),
        (json!(false),json!(35)),
        (json!({"enum":null}),json!(35)),
        (json!({"minimum":null}),json!(35)),
        (json!({"required":null}),json!({})),
        (json!({"type":"anything"}),json!(35)),
        (json!({"type":[]}),json!(35)),
        (json!({"type":["number"]}),json!("35")),
        (json!({"items":[{"maximum":28}]}),json!([35])),
    ];
    let missed = rows.into_iter().filter_map(|(declared,value)| {
        let schema = json!({"properties":{"value":declared}});
        let args = json!({"value":value});
        tiers::outside_declared_limits(&schema,args.as_object().unwrap(),false).is_none().then(|| format!("{schema}: {args}"))
    }).collect::<Vec<_>>();
    assert!(missed.is_empty(), "{missed:?}");
    assert!(tiers::outside_declared_limits(&json!(false),json!({}).as_object().unwrap(),false).is_some());
}

#[test]
fn a_tool_that_closes_its_arguments_or_bounds_a_text_is_checked_not_refused() {
    let checked = |schema: &serde_json::Value, args: serde_json::Value| tiers::outside_declared_limits(schema, args.as_object().unwrap(), false);
    let light = json!({"type":"object","properties":{"level":{"type":"number","minimum":0,"maximum":100},"room":{"type":"string","minLength":1,"maxLength":20,"format":"hostname"}},"additionalProperties":false,"required":["level"]});
    assert_eq!(checked(&light, json!({"level":40,"room":"porch"})), None, "a light that closes its arguments and bounds a name was made a safety question for declaring them");
    assert!(checked(&light, json!({"level":40,"hue":"red"})).is_some(), "an argument the tool does not declare passed a tool that closes its arguments");
    assert!(checked(&light, json!({"level":40,"room":""})).is_some(), "a name shorter than the tool declares passed");
    assert!(checked(&light, json!({"level":40,"room":"a room with a name far too long"})).is_some(), "a name longer than the tool declares passed");
    let coded = json!({"properties":{"code":{"type":"string","pattern":"^[0-9]{4}$"}}});
    assert_eq!(checked(&coded, json!({"code":"1234"})), None, "a value matching the declared pattern was refused");
    assert!(checked(&coded, json!({"code":"12a4"})).is_some(), "a value outside the declared pattern passed");
    assert!(checked(&json!({"properties":{"code":{"pattern":"(?<=x)y"}}}), json!({"code":"y"})).is_some(), "a pattern Resolute cannot compile was taken as no limit");
    let extras = json!({"properties":{"level":{"maximum":100}},"additionalProperties":{"type":"number","maximum":5}});
    assert!(checked(&extras, json!({"level":4,"extra":9})).is_some(), "an extra argument outside the schema the tool gives its extras passed");
    assert_eq!(checked(&extras, json!({"level":4,"extra":3})), None, "an extra argument inside the schema the tool gives its extras was refused");
}

#[test]
fn a_false_schema_cannot_allow_even_an_empty_call() {
    assert!(tiers::outside_declared_limits(&json!(false),json!({}).as_object().unwrap(),false).is_some());
}

#[test]
fn a_home_event_poll_cannot_unsuspend_the_away_request_that_shares_its_token() {
    let fixture = common::Fixture::new("lockdown-peer-state");
    let home = fixture.home();
    devices::lock_down(&home).unwrap();
    let access = browser::Access::new("first".into(),std::time::Duration::from_secs(30));
    let token = access.exchange_launch_token("first","page".into()).unwrap();
    let page = access.find(&token).unwrap();
    page.now_from(Some("127.0.0.1".parse().unwrap()));
    assert!(!page.suspended_by_a_lockdown(&home));
    page.now_from(Some("100.64.0.8".parse().unwrap()));
    assert!(page.suspended_by_a_lockdown(&home));
    page.now_from(Some("127.0.0.1".parse().unwrap()));
    assert!(page.suspended_by_a_lockdown(&home),"a home poll overwrote the away request's lockdown guard");
    let fresh = access.exchange_launch_token(&access.launch_token(),"fresh".into()).unwrap();
    let fresh = access.find(&fresh).unwrap();
    fresh.now_from(Some("127.0.0.1".parse().unwrap()));
    assert!(!fresh.suspended_by_a_lockdown(&home));
    devices::lift_the_lockdown(&home).unwrap();
    assert!(!page.suspended_by_a_lockdown(&home));
}

#[test]
fn a_home_poll_cannot_make_an_away_question_sink_available_during_lockdown() {
    let fixture = common::Fixture::new("lockdown-question-peer");
    let home = fixture.home();
    resolute::daemon::credentials::set_the_password(&home, "correct horse battery").unwrap();
    let (_,code) = devices::ask_to_pair(&home,"Phone","127.0.0.1").unwrap();
    devices::approve_code(&home,&code,Level::Write).unwrap();
    let id = devices::the_devices(&home).unwrap()["paired"][0]["id"].as_str().unwrap().to_string();
    devices::lock_down(&home).unwrap();
    let queue = browser::Outbox::default();
    queue.belongs_to(&id);
    queue.is_at_home(true);
    assert!(queue.can_be_asked(&home));
    queue.is_at_home(false);
    assert!(!queue.can_be_asked(&home));
    queue.is_at_home(true);
    assert!(!queue.can_be_asked(&home),"a home poll made a sink used away eligible under lockdown");
    let fresh = browser::Outbox::default();
    fresh.belongs_to(&id);
    fresh.is_at_home(true);
    assert!(fresh.can_be_asked(&home));
    devices::lift_the_lockdown(&home).unwrap();
    assert!(queue.can_be_asked(&home));
}

#[test]
fn a_command_that_needs_the_administrator_password_says_none_is_set_before_asking_for_it() {
    let fixture = common::Fixture::new("no-admin-password");
    let home = fixture.home().to_path_buf();
    assert!(!credentials::is_set(&home), "the control failed: the fixture already holds an user password");
    let (_, code) = devices::ask_to_pair(&home, "Phone", "192.0.2.8").unwrap();
    for args in [vec!["devices", "lift"], vec!["devices", "clear", "nosuch"], vec!["devices", "approve", code.as_str(), "--level", "admin"]] {
        let result = fixture.cli_stdin(&args, "not a password anyone set\n");
        assert!(!result.ok, "`{}` went ahead with no user password set: {}", args.join(" "), result.all());
        assert!(if args[1] == "lift" { result.all().contains(credentials::NOT_SET) } else { result.all().contains("PINs and levels are not supported") }, "`{}` did not say no user password is set: {}", args.join(" "), result.all());
        assert!(!result.all().contains("User password:"), "`{}` asked for an user password before saying none is set: {}", args.join(" "), result.all());
    }
}
