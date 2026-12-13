#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authority {
    pub standing: Vec<crate::sandbox::grants::Grant>,
    pub bash_allowlist: crate::taxonomy::allowlist::Allowlist,
    pub egress: crate::security::egress::Allowlist,
    pub sandbox: bool,
}

impl Authority {
    pub fn from_saved_config(config: &super::Config) -> Self {
        Self {
            standing: crate::sandbox::grants::standing_from_layered(config),
            bash_allowlist: crate::taxonomy::allowlist::Allowlist::from_config(config),
            egress: crate::security::egress::from_config(config),
            sandbox: crate::sandbox::enabled_in_config(config),
        }
    }

    pub fn withdrawn() -> Self {
        Self {
            standing: Vec::new(),
            bash_allowlist: crate::taxonomy::allowlist::Allowlist::switched_off(),
            egress: crate::security::egress::Allowlist::from_unreadable_configuration(),
            sandbox: true,
        }
    }

    pub fn saved_for_session(session: &crate::session::live::LiveSession, grants: &crate::session::turn::Grants) -> Self {
        let mut paths = grants.authority_paths.clone().unwrap_or_else(|| crate::config::load::Paths::discover_under(session.layout().root(), std::path::Path::new(session.project_path())));
        paths.user_dir = session.layout().root().to_path_buf();
        match crate::config::load(&paths) {
            Ok(config) => Self::from_saved_config(&config),
            Err(_) => Self::withdrawn(),
        }
    }

    pub(crate) fn suspended_for_child(grants: &crate::session::turn::Grants) -> Option<(Self, Option<crate::taxonomy::allowlist::Allowlist>)> {
        grants.authority_suspended.as_ref().map(|(held, _)| {
            let mut inherited = held.clone();
            if grants.mode_policy.disable_allowlist {
                inherited.bash_allowlist = crate::taxonomy::allowlist::Allowlist::switched_off();
            }
            let ceiling = Some(inherited.bash_allowlist.clone());
            (inherited, ceiling)
        })
    }

    pub fn narrow_session(&self, grants: &mut crate::session::turn::Grants) -> bool {
        let unreadable = self.egress.configuration_is_unreadable();
        if unreadable && grants.authority_suspended.is_none() {
            grants.authority_suspended = Some((Self {
                standing: grants.standing.clone(),
                bash_allowlist: grants.bash_allowlist.clone(),
                egress: grants.egress.clone(),
                sandbox: grants.sandbox.confines(),
            }, grants.bash_authority.clone()));
        }
        let restored = if !unreadable && let Some((held, bash_authority)) = grants.authority_suspended.take() {
            grants.standing = held.standing;
            grants.bash_authority = bash_authority;
            let base = grants.bash_authority.as_ref().unwrap_or(&held.bash_allowlist);
            grants.bash_allowlist = if grants.mode_policy.disable_allowlist { crate::taxonomy::allowlist::Allowlist::switched_off() } else { base.clone() };
            grants.egress = held.egress;
            grants.sandbox.0 = held.sandbox;
            true
        } else { false };
        let before = (grants.standing.clone(), grants.bash_allowlist.clone(), grants.bash_authority.clone(), grants.egress.clone(), grants.sandbox);
        crate::sandbox::grants::narrow_standing(&mut grants.standing, &self.standing);
        grants.bash_authority = Some(grants.bash_authority.as_ref().unwrap_or(&grants.bash_allowlist).intersect_commands(&self.bash_allowlist));
        grants.bash_allowlist = grants.bash_allowlist.intersect_commands(&self.bash_allowlist);
        grants.egress = grants.egress.intersect_destinations(&self.egress);
        grants.sandbox.0 |= self.sandbox;
        let changed = before != (grants.standing.clone(), grants.bash_allowlist.clone(), grants.bash_authority.clone(), grants.egress.clone(), grants.sandbox);
        if changed || restored {
            if restored || grants.bash_allowlist != before.1 || grants.bash_authority != before.2 { grants.classifier_cache.clear(); }
            grants.batched.retain(|_, (answer, _)| *answer == crate::cli::run::PromptAnswer::Deny);
            let retained = &grants.batched;
            grants.batched_folders.retain(|id, _| retained.contains_key(id));
            grants.refence();
        }
        changed || restored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabling_the_sandbox_after_enabling_it_never_changes_the_current_session() {
        let mut grants = crate::session::turn::Grants { sandbox: crate::sandbox::run::Sandboxed(false), ..Default::default() };
        let on = Authority::from_saved_config(&crate::config::from_str_for_test("sandbox = true\n"));
        let off = Authority::from_saved_config(&crate::config::from_str_for_test("sandbox = false\n"));
        on.narrow_session(&mut grants);
        assert!(grants.sandbox.confines());
        off.narrow_session(&mut grants);
        assert!(grants.sandbox.confines());
    }
    #[test]
    fn a_restriction_preserves_the_class_of_a_call_already_prepared() {
        let mut grants = crate::session::turn::Grants { sandbox: crate::sandbox::run::Sandboxed(false), ..Default::default() };
        grants.classed_calls.insert("running-call".into(), crate::events::ActionClass::Write);
        let narrower = Authority::from_saved_config(&crate::config::from_str_for_test("sandbox = true\n"));
        assert!(narrower.narrow_session(&mut grants));
        assert_eq!(grants.classed_calls.get("running-call"), Some(&crate::events::ActionClass::Write));
    }

    #[test]
    fn narrowing_discards_the_pins_of_withdrawn_batch_answers() {
        let mut grants = crate::session::turn::Grants { sandbox: crate::sandbox::run::Sandboxed(false), ..Default::default() };
        for (id, answer) in [("allowed", crate::cli::run::PromptAnswer::Session), ("denied", crate::cli::run::PromptAnswer::Deny)] {
            grants.batched.insert(id.into(), (answer, None));
            if answer != crate::cli::run::PromptAnswer::Deny { grants.batched_folders.insert(id.into(), Vec::new()); }
        }
        let narrower = Authority::from_saved_config(&crate::config::from_str_for_test("sandbox = true\n"));
        assert!(narrower.narrow_session(&mut grants));
        assert_eq!(grants.batched.len(), 1);
        assert!(grants.batched.contains_key("denied"));
        assert!(grants.batched_folders.is_empty());
    }

    #[test]
    fn a_repaired_child_keeps_the_command_ceiling_of_its_parent_at_spawn() {
        let configured = Authority::from_saved_config(&crate::config::from_str_for_test("sandbox = false\n[bash_allowlist]\ncommands = ['echo']\n"));
        let mut parent = crate::session::turn::Grants {
            bash_allowlist: configured.bash_allowlist.clone(), bash_authority: Some(configured.bash_allowlist.clone()),
            ..Default::default()
        };
        Authority::withdrawn().narrow_session(&mut parent);
        parent.mode_policy.disable_allowlist = true;
        let mut child = crate::session::turn::Grants {
            authority_suspended: Authority::suspended_for_child(&parent),
            bash_allowlist: parent.bash_allowlist.clone(), bash_authority: Some(parent.bash_allowlist.clone()),
            ..Default::default()
        };
        configured.narrow_session(&mut child);
        assert!(!child.bash_allowlist.covers("echo value"), "repair granted a child a command its parent withheld at spawn");
        assert!(!child.bash_authority.unwrap().covers("echo value"));
    }

}
