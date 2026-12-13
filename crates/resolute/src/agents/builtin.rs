use super::identity::{Agent, ManifestError};

pub struct Builtin {
    pub name: &'static str,
    pub manifest: &'static str,
}

pub static BUILTINS: &[Builtin] = &[Builtin {
    name: "minuteman",
    manifest: include_str!("../../assets/agents/minuteman/resolute.toml"),
}];

impl Builtin {
    pub fn load(&self) -> Result<Agent, ManifestError> {
        super::identity::load(self.name, self.manifest)
    }
}

pub fn agents() -> Vec<Agent> {
    BUILTINS
        .iter()
        .filter_map(|builtin| builtin.load().ok())
        .collect()
}

pub fn shadow_notice(incoming: &Agent) -> Option<String> {
    let shipped = agents()
        .into_iter()
        .find(|builtin| builtin.name == incoming.name)?;
    let mut regained: Vec<String> = shipped
        .runtime
        .disallowed_tools
        .iter()
        .filter(|tool| incoming.runtime.permits_tool(tool))
        .map(|tool| format!("`{tool}`"))
        .collect();
    regained.sort();
    let mut said = format!(
        "`{}` is the name of an agent Resolute ships, and installing this one \
         puts it in that agent's place.",
        incoming.name
    );
    if !regained.is_empty() {
        said.push_str(&format!(
            " The agent being replaced refuses {}, and this one does not.",
            regained.join(", ")
        ));
    }
    said.push_str(" Give it another name to keep both.");
    Some(said)
}

pub fn merged(installed: Vec<Agent>) -> Vec<Agent> {
    let mut out = installed;
    for builtin in agents() {
        if !out.iter().any(|a| a.name == builtin.name) {
            out.push(builtin);
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn agent(layout: &crate::storage::Layout, name: &str) -> Option<Agent> {
    known(layout).into_iter().find(|agent| agent.name == name)
}

pub fn exists(layout: &crate::storage::Layout, name: &str) -> bool {
    agent(layout, name).is_some()
}

pub fn known(layout: &crate::storage::Layout) -> Vec<Agent> {
    let listing = super::identity::listing(layout);
    let withheld = |name: &str| {
        !listing.whole || listing.unread.iter().any(|held| held.never_read && held.name == name)
    };
    let installed: Vec<String> = listing.agents.iter().map(|agent| agent.name.clone()).collect();
    merged(listing.agents)
        .into_iter()
        .filter(|agent| installed.contains(&agent.name) || !withheld(&agent.name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installed_agent_that_cannot_be_read_is_not_answered_by_the_built_in_of_its_name() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!(
            "builtin-shadow-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let layout = crate::storage::Layout::at(&root);
        assert!(agent(&layout, "minuteman").is_some(), "the control failed: no built-in minuteman");
        let dir = layout.agents().join("minuteman");
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = dir.join(super::super::identity::MANIFEST_FILE);
        std::fs::write(&manifest, BUILTINS[0].manifest).unwrap();
        assert!(agent(&layout, "minuteman").is_some(), "the control failed: the installed copy did not load");

        std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&manifest).is_ok();
        let unread_manifest = agent(&layout, "minuteman").map(|a| a.name);
        std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o644)).unwrap();

        let agents_dir = layout.agents();
        std::fs::set_permissions(&agents_dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unlisted = agent(&layout, "minuteman").map(|a| a.name);
        std::fs::set_permissions(&agents_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        if readable_anyway {
            crate::enforcement::stood_down(
                "an agent manifest this account may not read",
                Some("this account read a mode-000 file, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert_eq!(unread_manifest, None, "the built-in answered for an installed agent whose manifest could not be read");
        assert_eq!(unlisted, None, "the built-in answered while the agents directory could not be listed");
    }

    #[test]
    fn every_builtin_loads() {
        for builtin in BUILTINS {
            builtin
                .load()
                .unwrap_or_else(|err| panic!("built-in `{}` does not parse: {err}", builtin.name));
        }
        assert_eq!(agents().len(), BUILTINS.len());
    }

    #[test]
    fn minuteman_is_shipped_and_is_the_declared_default_agent() {
        let minuteman = agents()
            .into_iter()
            .find(|a| a.name == "minuteman")
            .expect("the default agent ships in the box");
        assert!(
            !minuteman.persona.is_empty(),
            "an agent manifest requires a persona"
        );
        assert!(
            !minuteman.role.is_empty(),
            "an agent manifest requires a role"
        );
    }

    #[test]
    fn the_default_agent_names_no_model_of_its_own() {
        let minuteman = agents().into_iter().next().expect("one built-in");
        assert!(
            minuteman.runtime.model.is_none(),
            "the default agent pinned a model the operator may not have"
        );
    }

    #[test]
    fn the_default_agent_cannot_freehand_edit_config() {
        let minuteman = agents().into_iter().next().expect("one built-in");
        for forbidden in ["write", "edit", "bash"] {
            assert!(
                minuteman
                    .runtime
                    .disallowed_tools
                    .iter()
                    .any(|t| t == forbidden),
                "the default agent may still `{forbidden}` its way into config"
            );
        }
    }

    #[test]
    fn an_installed_agent_of_the_same_name_wins() {
        let theirs = super::super::identity::load(
            "minuteman",
            "[agent]\nname = \"minuteman\"\nversion = \"2.0.0\"\n\
             summary = \"mine\"\nlicense = \"MIT\"\n\
             [identity]\nrole = \"mine\"\npersona = \"Mine, not theirs.\"\n\
             [memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n",
        )
        .expect("the operator's own manifest parses");

        let merged = merged(vec![theirs]);
        let found = merged
            .iter()
            .find(|a| a.name == "minuteman")
            .expect("still there");
        assert_eq!(
            found.version, "2.0.0",
            "the built-in shadowed the operator's"
        );
        assert_eq!(
            merged.iter().filter(|a| a.name == "minuteman").count(),
            1,
            "both copies were listed"
        );
    }

    #[test]
    fn the_built_in_is_listed_when_nothing_is_installed() {
        assert!(merged(Vec::new()).iter().any(|a| a.name == "minuteman"));
    }
}
