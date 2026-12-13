use resolute::sandbox::grants::{Grant, Scope, check, Decision};

fn standing(tool: &str, glob: &str) -> Grant { Grant::standing(tool, Scope::new("write", glob)) }

struct ProjectFolder(std::path::PathBuf);

impl ProjectFolder {
    fn new() -> Self {
        let root = resolute::storage::scratch::root().join(format!("authority-folder-{}", resolute::session::live::new_id()));
        for folder in ["src", "tests"] { std::fs::create_dir_all(root.join(folder)).unwrap(); }
        Self(root.canonicalize().unwrap())
    }
    fn path(&self, relative: &str) -> String {
        self.0.join(relative.strip_prefix("./").unwrap_or(relative)).display().to_string()
    }
    fn grant(&self, tool: &str, glob: &str) -> Grant {
        standing(tool, &self.path(glob))
    }
}

impl Drop for ProjectFolder {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

#[test]
fn a_narrowed_standing_scope_keeps_only_the_common_paths_and_never_restores_them() {
    let project = ProjectFolder::new();
    let mut held = vec![project.grant("Write", "./**")];
    resolute::sandbox::grants::narrow_standing(&mut held, &[project.grant("Write", "./src/**"), project.grant("Write", "./tests/**")]);
    assert!(matches!(check("Write", "write", &project.path("src/lib.rs"), &held, &[], &[]), Decision::AllowedByStanding { .. }));
    assert!(matches!(check("Write", "write", &project.path("tests/check.rs"), &held, &[], &[]), Decision::AllowedByStanding { .. }));
    assert!(matches!(check("Write", "write", &project.path("keys/secret"), &held, &[], &[]), Decision::Prompt { .. }));
    resolute::sandbox::grants::narrow_standing(&mut held, &[project.grant("Write", "./**")]);
    assert!(matches!(check("Write", "write", &project.path("keys/secret"), &held, &[], &[]), Decision::Prompt { .. }));
    resolute::sandbox::grants::narrow_standing(&mut held, &[]);
    resolute::sandbox::grants::narrow_standing(&mut held, &[project.grant("Write", "./**")]);
    assert!(held.is_empty(), "a removed standing grant returned after a widening");
}

#[test]
fn widening_a_standing_scope_does_not_add_paths_or_tools() {
    let project = ProjectFolder::new();
    let mut held = vec![project.grant("Write", "./src/**")];
    resolute::sandbox::grants::narrow_standing(&mut held, &[project.grant("Write", "./**"), project.grant("Bash", "./**")]);
    assert!(matches!(check("Write", "write", &project.path("src/lib.rs"), &held, &[], &[]), Decision::AllowedByStanding { .. }));
    assert!(matches!(check("Write", "write", &project.path("keys/secret"), &held, &[], &[]), Decision::Prompt { .. }));
    assert!(matches!(check("Bash", "write", &project.path("src/lib.rs"), &held, &[], &[]), Decision::Prompt { .. }));
}

fn network(entries: &[&str]) -> resolute::security::egress::Allowlist {
    resolute::security::egress::Allowlist::parse(&entries.iter().map(|entry| (*entry).to_string()).collect::<Vec<_>>()).unwrap()
}

#[test]
fn network_intersections_keep_the_narrower_host_and_port_in_either_order() {
    let broad = network(&["*.example.test:443"]);
    let exact = network(&["api.example.test:443"]);
    for both in [broad.intersect_destinations(&exact), exact.intersect_destinations(&broad)] {
        assert!(both.permits("api.example.test", 443));
        assert!(!both.permits("other.example.test", 443));
        assert!(!both.permits("api.example.test", 80));
    }
    let nested = network(&["*.api.example.test:443"]).intersect_destinations(&broad);
    assert!(nested.permits("child.api.example.test", 443));
    assert!(!nested.permits("other.example.test", 443));
    let exact_suffix = network(&["example.test:443"]).intersect_destinations(&broad);
    assert!(exact_suffix.permits("example.test", 443));
    assert!(!exact_suffix.permits("child.example.test", 443));
}

#[test]
fn removed_and_unreadable_network_permissions_cannot_be_restored() {
    let original = network(&["api.example.test:443"]);
    let none = original.intersect_destinations(&resolute::security::egress::Allowlist::nothing());
    assert!(!none.intersect_destinations(&original).permits("api.example.test", 443));
    let unreadable = original.intersect_destinations(&resolute::security::egress::Allowlist::from_unreadable_configuration());
    assert!(unreadable.configuration_is_unreadable());
    assert!(!unreadable.intersect_destinations(&original).permits("api.example.test", 443));
}

#[test]
fn narrowing_a_standing_scope_also_narrows_its_external_mounts() {
    let root = resolute::storage::scratch::root().join(format!("scope-mount-{}", std::process::id()));
    std::fs::create_dir_all(root.join("allowed")).unwrap();
    std::fs::create_dir_all(root.join("other")).unwrap();
    let mut held = vec![standing("Bash", &format!("{}/**", root.display()))];
    resolute::sandbox::grants::narrow_standing(&mut held, &[standing("Bash", &format!("{}/allowed/**", root.display()))]);
    let mounts = resolute::sandbox::grants::paths_granted_to("Bash", held.iter());
    assert!(!mounts.is_empty(), "the narrower external folder disappeared");
    assert!(mounts.iter().all(|mount| mount.source.starts_with(root.join("allowed"))), "the old wider external folder remains mounted: {mounts:?}");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn narrowing_open_internet_keeps_only_operator_chosen_destinations() {
    let initial = resolute::security::egress::Allowlist::from_handover("unconfigured").unwrap();
    let configured = network(&["search.example.test:443"]);
    assert!(initial.permits_full_egress("search.example.test", 443));
    assert!(!initial.permits("search.example.test", 443));
    let narrowed = initial.intersect_destinations(&configured);
    assert!(narrowed.permits_full_egress("search.example.test", 443));
    assert!(!narrowed.permits_full_egress("other.example.test", 443));
    assert!(narrowed.permits("search.example.test", 443));
    let later = narrowed.intersect_destinations(&initial);
    assert!(later.permits_full_egress("search.example.test", 443));
    assert!(!later.permits_full_egress("other.example.test", 443));
    assert!(later.permits("search.example.test", 443));
}
