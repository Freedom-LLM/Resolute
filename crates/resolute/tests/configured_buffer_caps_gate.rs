fn bounded_config(section: &str, key: &str, maximum: i64) {
    let text = format!("[{section}]\n{key} = {}\n", i64::MAX);
    let mut diagnostics = resolute::config::diag::Diagnostics::new();
    let mut parsed = resolute::config::load::parse_str(
        resolute::config::value::Layer::User, std::path::Path::new("numeric-range"), &text, &mut diagnostics,
    ).unwrap();
    resolute::config::validate::validate(&mut parsed.table, resolute::config::schema::ROOT, &mut diagnostics);
    let value = parsed.table.get(section).unwrap().node.as_table().unwrap().get(key).unwrap().node.as_integer();
    assert_eq!(value, Some(maximum), "an externally configured buffer limit has no supported top");
    assert!(diagnostics.warnings().any(|row| row.message.contains("out of range")));
}

#[test]
fn a_web_response_cap_has_a_supported_top() {
    bounded_config("web", "max_content_bytes", 256 * 1024 * 1024);
}

#[test]
fn a_grep_file_cap_has_a_supported_top() {
    bounded_config("limits", "grep_file_bytes", 1024 * 1024 * 1024);
}

#[test]
fn supported_buffer_caps_keep_their_values() {
    for (section, key, value) in [
        ("web", "max_content_bytes", 1024_i64),
        ("web", "max_content_bytes", 5_242_880),
        ("web", "max_content_bytes", 256 * 1024 * 1024),
        ("limits", "grep_file_bytes", 1),
        ("limits", "grep_file_bytes", 64 * 1024 * 1024),
        ("limits", "grep_file_bytes", 1024 * 1024 * 1024),
    ] {
        let text = format!("[{section}]\n{key} = {value}\n");
        let mut diagnostics = resolute::config::diag::Diagnostics::new();
        let mut parsed = resolute::config::load::parse_str(
            resolute::config::value::Layer::User, std::path::Path::new("numeric-range"), &text, &mut diagnostics,
        ).unwrap();
        resolute::config::validate::validate(&mut parsed.table, resolute::config::schema::ROOT, &mut diagnostics);
        let loaded = parsed.table.get(section).unwrap().node.as_table().unwrap().get(key).unwrap().node.as_integer();
        assert_eq!(loaded, Some(value));
        assert!(!diagnostics.has_fatal());
        assert!(!diagnostics.warnings().any(|row| row.message.contains("out of range")));
    }
}
