#[test]
fn every_root_uri_round_trips_to_the_project_directory_it_names() {
    let base = resolute::storage::scratch::root().join(format!("root-uri-{}", std::process::id()));
    let mut mismatches = Vec::new();
    for name in ["plain-project", "project#review", "project?review", "project%20review", "space and é"] {
        let path = base.join(name);
        std::fs::create_dir_all(&path).unwrap();
        let reply = resolute::mcp::roots::reply_with(1, std::slice::from_ref(&path));
        let uri = reply["result"]["roots"][0]["uri"].as_str().unwrap();
        let decoded = reqwest::Url::parse(uri).unwrap().to_file_path().unwrap();
        eprintln!("name={name:?} uri={uri:?} decoded={decoded:?}");
        if decoded != path {
            mismatches.push(name);
        }
    }
    std::fs::remove_dir_all(base).unwrap();
    assert!(mismatches.is_empty(), "MCP roots URI names a different directory: {mismatches:?}");
}
