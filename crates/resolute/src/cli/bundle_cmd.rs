use crate::agents::bundle::{BundleResolution, Dependency, resolve_bundle};
use crate::storage::Layout;

pub fn declared(manifest: &str) -> Vec<String> {
    let Ok(doc) = manifest.parse::<toml_edit::DocumentMut>() else {
        return Vec::new();
    };
    doc.get("bundle")
        .and_then(|b| b.get("dependencies"))
        .and_then(|d| d.as_array())
        .map(|array| {
            array
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub fn present(layout: &Layout, config: Option<&crate::config::Config>) -> Vec<String> {
    let mut installed: Vec<String> = super::contribution_cmd::installed(layout)
        .into_iter()
        .map(|entry| format!("{}:{}", entry.kind.as_str(), entry.name))
        .collect();
    if let Some(config) = config
        && let Some(entry) = config.get("mcp.servers")
        && let crate::config::value::Node::Table(servers) = &entry.node
    {
        installed.extend(servers.keys().map(|name| format!("mcp:{name}")));
    }
    installed
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    Proceed,
    Refuse(String),
    Confirm(String),
    Announce(String),
}

const VOUCHED_TIERS: &[&str] = &["core-verified", "community", "built-in", "local"];

fn installs_without_asking(manifest: &str) -> bool {
    manifest
        .parse::<toml_edit::DocumentMut>()
        .ok()
        .and_then(|doc| doc.get("bundle")?.get("auto_install")?.as_bool())
        .unwrap_or(false)
}

pub fn plan(layout: &Layout, config: Option<&crate::config::Config>, manifest: &str) -> Plan {
    let raw = declared(manifest);
    if raw.is_empty() {
        return Plan::Proceed;
    }
    let mut dependencies = Vec::new();
    for entry in &raw {
        match Dependency::parse(entry) {
            Some(dependency) => dependencies.push(dependency),
            None => {
                return Plan::Refuse(format!(
                    "`{entry}` is not a dependency this understands. The form is \
                     `<type>:<name>@<range>`, and the type is one of mcp, mode, skill or \
                     plugin. Nothing was installed."
                ));
            }
        }
    }

    if let BundleResolution::Missing(missing) = resolve_bundle(&dependencies, &present(layout, config)) {
        return Plan::Refuse(refusal(&missing));
    }

    let installed = super::contribution_cmd::installed(layout);
    let mut rows: Vec<[String; 4]> = Vec::new();
    let mut conflicts = Vec::new();
    let mut unvouched = Vec::new();
    for dependency in &dependencies {
        if dependency.kind == "mcp" {
            let written = config
                .and_then(|c| c.get(&format!("mcp.servers.{}.trust_level", dependency.name)))
                .and_then(|e| e.node.as_str().map(str::to_string));
            let held = written.as_deref().and_then(crate::mcp::client::ServerTrust::parse).unwrap_or(crate::mcp::client::ServerTrust::Full);
            let trust = match &written {
                Some(raw) if crate::mcp::client::ServerTrust::parse(raw).is_some() => held.as_str().to_string(),
                Some(_) => format!("{}, since its trust_level is not one Resolute reads", held.as_str()),
                None => format!("{}, since no trust_level is set", held.as_str()),
            };
            rows.push([
                dependency.kind.clone(),
                dependency.name.clone(),
                format!("configured, trust {trust}"),
                "-".to_string(),
            ]);
            continue;
        }
        let entry = installed.iter().find(|entry| {
            entry.kind.as_str() == dependency.kind && entry.name == dependency.name
        });
        let version = entry.and_then(|e| e.version.clone()).unwrap_or_else(|| "?".to_string());
        let tier = entry.map(|e| e.tier.clone()).unwrap_or_else(|| "unverified".to_string());
        let fits = crate::contribution::requires::Range::parse(&dependency.range)
            .ok()
            .zip(crate::update::Version::parse(&version))
            .map(|(range, parsed)| range.allows(parsed));
        match fits {
            Some(true) => {}
            Some(false) => conflicts.push(format!(
                "`{}:{}` is installed at {version}, and this package needs {}",
                dependency.kind, dependency.name, dependency.range
            )),
            None => conflicts.push(format!(
                "`{}:{}` is installed at {version}, which cannot be checked against {}",
                dependency.kind, dependency.name, dependency.range
            )),
        }
        if !VOUCHED_TIERS.contains(&tier.as_str()) {
            unvouched.push(format!("{}:{}", dependency.kind, dependency.name));
        }
        rows.push([dependency.kind.clone(), dependency.name.clone(), tier, version]);
    }

    if !conflicts.is_empty() {
        return Plan::Refuse(format!(
            "This package's companions are installed at versions it does not accept:\n  {}\n\
             Nothing was installed. A companion is its own package: install the version \
             it needs with `resolute install <path>`, or ask the author for one that \
             accepts what you have.\n",
            conflicts.join("\n  ")
        ));
    }

    let listing = companion_listing(&rows);
    match (installs_without_asking(manifest), unvouched.is_empty()) {
        (true, true) => Plan::Announce(format!(
            "{listing}`auto_install` is on and every companion is vouched for, so this \
             installs without asking.\n"
        )),
        (true, false) => Plan::Confirm(format!(
            "{listing}`auto_install` is on, and {} {} unverified, so you are asked anyway.\n",
            unvouched.join(", "),
            if unvouched.len() == 1 { "is" } else { "are" }
        )),
        (false, _) => Plan::Confirm(listing),
    }
}

fn companion_listing(rows: &[[String; 4]]) -> String {
    let headers = ["TYPE", "NAME", "TRUST", "VERSION"];
    let mut widths = headers.map(str::len);
    for row in rows {
        for (at, cell) in row.iter().enumerate() {
            widths[at] = widths[at].max(crate::cli::table::cell(cell).display_columns());
        }
    }
    let line = |cells: [&str; 4]| {
        format!(
            "  {:<w0$}  {:<w1$}  {:<w2$}  {}\n",
            crate::cli::table::cell(cells[0]),
            crate::cli::table::cell(cells[1]),
            crate::cli::table::cell(cells[2]),
            crate::cli::table::cell(cells[3]),
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2]
        )
    };
    let mut out = String::from("This package works with these companions, each installed on its own:\n\n");
    out.push_str(&line(headers));
    for row in rows {
        out.push_str(&line([&row[0], &row[1], &row[2], &row[3]]));
    }
    out.push('\n');
    out
}

pub fn refusal(missing: &[Dependency]) -> String {
    let (packages, servers): (Vec<&Dependency>, Vec<&Dependency>) =
        missing.iter().partition(|d| d.kind != "mcp");

    let mut out = format!(
        "This package needs {} that {} not on this machine:\n\n",
        if missing.len() == 1 {
            "1 companion".to_string()
        } else {
            format!("{} companions", missing.len())
        },
        if missing.len() == 1 { "is" } else { "are" }
    );

    let width = missing
        .iter()
        .map(|d| crate::cli::table::cell(&d.name).display_columns())
        .max()
        .unwrap_or(4)
        .max(4);
    out.push_str(&format!("  {:<8}  {:<width$}  VERSION\n", "TYPE", "NAME"));
    for dependency in missing {
        out.push_str(&format!(
            "  {:<8}  {:<width$}  {}\n",
            crate::cli::table::cell(&(dependency.kind)),
            crate::cli::table::cell(&(dependency.name)),
            crate::cli::table::cell(&(dependency.range))
        ));
    }

    out.push_str("\nNothing was installed.");
    if !packages.is_empty() {
        out.push_str(
            "\nInstall each one first with `resolute install <path>`; a companion is its own \
             package and is verified on its own terms.",
        );
    }
    for server in servers {
        out.push_str(&format!(
            "\nThe MCP server `{}` is configured rather than installed - add \
             `[mcp.servers.{}]` to config.toml.",
            server.name, server.name
        ));
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(deps: &[&str]) -> String {
        let list = deps
            .iter()
            .map(|d| format!("\"{d}\""))
            .collect::<Vec<_>>()
            .join(", ");
        format!("[bundle]\ndependencies = [{list}]\n")
    }

    fn home(tag: &str) -> Layout {
        let path = crate::storage::scratch::root().join(format!("bundlecmd-{tag}"));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Layout::at(path)
    }

    fn contribution_dir(
        layout: &Layout,
        kind: crate::contribution::Kind,
    ) -> Option<std::path::PathBuf> {
        Some(match kind {
            crate::contribution::Kind::Skill => layout.skills(),
            crate::contribution::Kind::Mode => layout.modes(),
            crate::contribution::Kind::Agent => layout.agents(),
            crate::contribution::Kind::Plugin => layout.plugins(),
            crate::contribution::Kind::Tool => return None,
        })
    }

    fn install(layout: &Layout, kind: crate::contribution::Kind, name: &str) {
        let dir = contribution_dir(layout, kind).unwrap().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(crate::contribution::FILE),
            format!(
                "[contribution]\ntype = \"{kind}\"\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 summary = \"A companion.\"\nlicense = \"AGPL-3.0-only\"\nrequires = \">=0.1\"\n"
            ),
        )
        .unwrap();
    }

    #[test]
    fn a_package_declaring_nothing_proceeds() {
        assert_eq!(plan(&home("none"), None, "[contribution]\n"), Plan::Proceed);
    }

    #[test]
    fn every_companion_installed_is_listed_for_the_operator_to_confirm() {
        let layout = home("satisfied");
        install(&layout, crate::contribution::Kind::Skill, "arxiv-search");
        let Plan::Confirm(listing) = plan(&layout, None, &manifest(&["skill:arxiv-search@>=1.0"]))
        else {
            panic!("a bundle without auto_install must be put to the operator");
        };
        assert!(listing.contains("arxiv-search") && listing.contains("1.0.0"), "{listing}");
    }

    #[test]
    fn auto_install_skips_the_question_only_when_every_companion_is_vouched_for() {
        let layout = home("auto");
        install(&layout, crate::contribution::Kind::Skill, "arxiv-search");
        let declared = format!("{}auto_install = true\n", manifest(&["skill:arxiv-search@>=1.0"]));
        assert!(
            matches!(plan(&layout, None, &declared), Plan::Announce(_)),
            "a companion on this machine with no publisher was put to the operator anyway"
        );
        std::fs::write(
            layout.skills().join("arxiv-search").join(crate::skills::install::TRUST_FILE),
            "unverified",
        )
        .unwrap();
        let asked = plan(&layout, None, &declared);
        assert!(
            matches!(asked, Plan::Confirm(ref said) if said.contains("unverified")),
            "an unverified companion installed without a question: {asked:?}"
        );
        let config =
            crate::config::from_str_for_test("[mcp.servers.ledger]\ncommand = \"ledger-mcp\"\n");
        let only_a_server = format!("{}auto_install = true\n", manifest(&["mcp:ledger@>=1.0"]));
        assert!(matches!(
            plan(&layout, Some(&config), &only_a_server),
            Plan::Announce(_)
        ));
    }

    #[test]
    fn a_companion_outside_the_declared_range_refuses_the_install() {
        let layout = home("range");
        install(&layout, crate::contribution::Kind::Skill, "arxiv-search");
        let Plan::Refuse(why) = plan(&layout, None, &manifest(&["skill:arxiv-search@>=2.0"])) else {
            panic!("a companion at 1.0.0 satisfied >=2.0");
        };
        assert!(why.contains("1.0.0") && why.contains(">=2.0"), "{why}");
    }

    #[test]
    fn a_missing_companion_refuses_and_names_it() {
        let Plan::Refuse(why) = plan(
            &home("missing"),
            None,
            &manifest(&["skill:arxiv-search@>=1.0"]),
        ) else {
            panic!("a package whose companion is absent must not install");
        };
        assert!(why.contains("arxiv-search"), "{why}");
        assert!(why.contains(">=1.0"), "{why}");
        assert!(why.contains("Nothing was installed"), "{why}");
        assert!(why.contains("resolute install <path>"), "{why}");
    }

    #[test]
    fn a_missing_mcp_server_says_it_is_configured_not_installed() {
        let Plan::Refuse(why) = plan(&home("mcpmissing"), None, &manifest(&["mcp:ledger@>=1.0"]))
        else {
            panic!("a package whose MCP server is absent must not install");
        };
        assert!(why.contains("[mcp.servers.ledger]"), "{why}");
        assert!(
            !why.contains("resolute install <path>"),
            "an MCP server is not installed from a path: {why}"
        );
    }

    #[test]
    fn a_configured_mcp_server_counts_as_present() {
        let layout = home("mcpconfigured");
        let config =
            crate::config::from_str_for_test("[mcp.servers.ledger]\ncommand = \"ledger-mcp\"\n");
        assert!(matches!(
            plan(&layout, Some(&config), &manifest(&["mcp:ledger@>=1.0"])),
            Plan::Confirm(_)
        ));
    }

    #[test]
    fn a_configured_server_is_shown_with_the_trust_it_runs_with() {
        let layout = home("mcptrustshown");
        for (written, shown) in [("", "trust full, since no trust_level is set"), ("trust_level = \"trustd\"\n", "trust full, since its trust_level is not one Resolute reads"), ("trust_level = \"ask-each\"\n", "trust ask-each")] {
            let config = crate::config::from_str_for_test(&format!("[mcp.servers.ledger]\ncommand = \"ledger-mcp\"\n{written}"));
            let Plan::Confirm(listing) = plan(&layout, Some(&config), &manifest(&["mcp:ledger@>=1.0"])) else {
                panic!("a configured MCP companion was not put to the operator");
            };
            assert!(listing.contains(shown), "the bundle screen does not show the trust `{written}` runs with ({shown}):\n{listing}");
        }
    }

    #[test]
    fn a_malformed_dependency_refuses_rather_than_being_skipped() {
        let Plan::Refuse(why) = plan(&home("malformed"), None, &manifest(&["not-a-dependency"]))
        else {
            panic!("a declaration nobody could satisfy must not install silently");
        };
        assert!(why.contains("<type>:<name>@<range>"), "{why}");
    }
}
