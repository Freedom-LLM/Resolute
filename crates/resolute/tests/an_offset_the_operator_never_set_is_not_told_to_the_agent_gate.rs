mod common;

use common::Fixture;

fn offset_after_loading(fixture: &Fixture) -> Option<String> {
    let paths = resolute::config::load::Paths {
        system_dir: fixture.root.join("no-system-config"),
        user_dir: fixture.home(),
        project_dir: fixture.project().join(".resolute"),
    };
    let config = resolute::config::load(&paths).expect("the config to load");
    resolute::daemon::settings::operator_utc_offset(&config)
}

#[test]
fn an_operator_who_never_set_an_offset_has_none() {
    let bare = Fixture::new("offset-never-set");
    assert_eq!(
        offset_after_loading(&bare),
        None,
        "the built-in default was handed on as the operator's own offset, so every \
         session is told the operator works at it"
    );

    let named = Fixture::new("offset-named-only");
    named.write_config("[operator]\ncalled = \"owner\"\n");
    assert_eq!(offset_after_loading(&named), None);
}

#[test]
fn control_an_offset_the_operator_wrote_is_theirs_even_when_it_is_the_default() {
    let zero = Fixture::new("offset-written-zero");
    zero.write_config("[operator]\nutc_offset = \"UTC+00:00\"\n");
    assert_eq!(offset_after_loading(&zero).as_deref(), Some("UTC+00:00"));

    let india = Fixture::new("offset-written-india");
    india.write_config("[operator]\nutc_offset = \"UTC+05:30\"\n");
    assert_eq!(offset_after_loading(&india).as_deref(), Some("UTC+05:30"));
}
