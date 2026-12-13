use std::path::{Path, PathBuf};

fn page_sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).expect("a dashboard source folder lists") {
        let path = entry.expect("a dashboard source entry reads").path();
        if path.is_dir() {
            page_sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "tsx") {
            found.push(path);
        }
    }
}

#[test]
fn a_password_a_step_up_asks_for_cannot_be_filled_by_a_password_manager() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("the repository root");
    let mut sources = Vec::new();
    page_sources(&root.join("dashboard/src"), &mut sources);
    let mut fields = 0;
    let mut fillable = Vec::new();
    for source in &sources {
        let text = std::fs::read_to_string(source).expect("a dashboard source reads");
        for element in text.split("/>").filter_map(|chunk| chunk.rsplit('<').next()) {
            if !element.contains("type=\"password\"") { continue; }
            fields += 1;
            let file = source.file_name().and_then(|name| name.to_str()).unwrap_or_default().to_string();
            let asks_to_be_typed = element.contains("autoComplete=\"new-password\"") || element.contains("autoComplete=\"one-time-code\"");
            if !asks_to_be_typed && !fillable.contains(&file) {
                fillable.push(file);
            }
        }
    }
    fillable.sort();
    assert!(fields >= 10, "the control failed: only {fields} password fields were found in dashboard/src, so the scan did not read the page sources");
    assert_eq!(
        fillable,
        vec!["SettingsUserPassword.tsx".to_string(), "UserPassword.tsx".to_string()],
        "a password field outside the sign-in and change-password forms carries no autoComplete=\"new-password\" (or \"one-time-code\"), so a browser's password manager can fill the saved user password into it: Chromium and Firefox ignore \"off\" on a password field, and a missing attribute fills too. A step-up the operator never typed would then pass. Set autoComplete=\"new-password\" on it, as PermissionAsk and Projects do; the dashboard's owner decides any new exception. This row reads the attribute only; no host test can measure what a browser fills"
    );
    println!("measured {fields} password fields in {} page sources; every one outside the sign-in and change-password forms asks to be typed", sources.len());
}
