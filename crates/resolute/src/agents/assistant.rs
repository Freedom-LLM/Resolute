use crate::storage::Layout;
use crate::storage::perms::Policy;

pub const TEMPLATE: &str = include_str!("../../assets/agents/assistant/resolute.toml");

pub const SUGGESTED_NAME: &str = "house";

pub const WHAT_IT_IS: &str = "The household assistant is a second agent beside the work agent. It handles the \
     schedule, reminders, lights and the house, does none of the project work, works in its own folder, and is \
     always on. It may use the devices in the house; the work agent may not until you grant it.";

pub fn multi_agent_is_on(layout: &Layout) -> Result<bool, String> {
    let config = crate::config::load_for_the_daemon(layout.root()).map_err(|why| format!("Chat settings could not be read: {why}. Repair config.toml and retry."))?;
    Ok(config.get("agent_runtime.multi_agent").and_then(|entry| entry.node.as_bool()).unwrap_or(false))
}

pub fn chat_hint(layout: &Layout, name: &str) -> Result<String, String> {
    if multi_agent_is_on(layout)? {
        Ok(format!("To have it answer chat messages no other agent claims: `resolute config set agent_runtime.answers_messages {name}`, then `resolute daemon restart`."))
    } else {
        Ok("The assistant will not answer chat until multi-agent is on. Enable it: `resolute config set agent_runtime.multi_agent true`, then `resolute daemon restart`. Then choose its chats with agent_runtime.answers_messages or its platform identities.".to_string())
    }
}

pub fn what_it_does_not_read(name: &str) -> String {
    format!("It does not read your shared memory (your `user` and `feedback` memories); `resolute agent access grant {name} --shared-memory` lets it.")
}

pub fn name_from(typed: &str) -> Result<String, String> {
    let name = typed.trim().to_lowercase();
    let name = if name.is_empty() { SUGGESTED_NAME.to_string() } else { name };
    super::identity::check_name(&name).map_err(|why| {
        format!("`{name}` cannot name an agent: {why}. A name is lowercase letters, digits and dashes.")
    })?;
    Ok(name)
}

pub fn manifest_named(name: &str) -> Result<String, String> {
    let mut doc = TEMPLATE
        .parse::<toml_edit::DocumentMut>()
        .map_err(|why| format!("the shipped assistant does not read as TOML: {why}"))?;
    doc["agent"]["name"] = toml_edit::value(name);
    Ok(doc.to_string())
}

pub fn make_the_household_assistant(layout: &Layout, typed: &str) -> Result<super::identity::Agent, String> {
    #[cfg(test)]
    { make_assistant_checked(layout, typed, &|_, _| {}) }
    #[cfg(not(test))]
    { make_assistant_checked(layout, typed) }
}

fn make_assistant_checked(layout: &Layout, typed: &str, #[cfg(test)] writing: &dyn Fn(&str, &std::path::Path)) -> Result<super::identity::Agent, String> {
    let name = name_from(typed)?;
    let staging = layout.root().join(format!(".assistant-{name}"));
    let guard = crate::storage::lock::exclusive(&staging);
    if !guard.was_taken() { return Err("Assistant creation could not be locked. Check data-root permissions and retry.".into()); }
    if super::builtin::exists(layout, &name) {
        return Err(format!("An agent named `{name}` is already here. Choose another name for the assistant."));
    }
    let body = manifest_named(&name)?;
    let agent = super::identity::load(&name, &body).map_err(|why| format!("the assistant does not load as `{name}`: {why}"))?;
    let target = super::identity::install_dir(layout, &name)
        .ok_or_else(|| format!("`{name}` names a folder outside {}.", layout.agents().display()))?;
    if staging.exists() { std::fs::remove_dir_all(&staging).map_err(|why| format!("The previous assistant staging folder could not be cleared: {why}. Move it aside and retry."))?; }
    std::fs::create_dir_all(&staging).map_err(|why| format!("{} could not be made: {why}", target.display()))?;
    let result = (|| {
    let approval = crate::contribution::approval::Approval {
        kind: crate::contribution::Kind::Agent,
        name: agent.name.clone(),
        version: agent.version.clone(),
        trust: None,
        key: None,
        reach: agent.reach(),
        approved_at: crate::events::clock::now_iso8601(),
    };
    #[cfg(test)]
    writing("approval", &staging);
    approval.write(&staging).map_err(|why| format!("what the assistant may reach could not be recorded ({why}), so it was not made."))?;
    #[cfg(test)]
    writing("manifest", &staging);
    crate::storage::atomic::write_replace(
        &staging.join(super::identity::MANIFEST_FILE),
        body.as_bytes(),
        Policy::configured_for_operator(),
        crate::storage::perms::Class::Data,
    )
    .map_err(|why| format!("the assistant's manifest could not be written: {why}"))?;
    let state = super::index::install(layout, &name, Policy::default()).map_err(|why| format!("The assistant could not be registered: {why}. Its folder was not published; retry after repairing the index."))?;
    #[cfg(test)]
    writing("arm", &staging);
    if !state.armed() { super::index::activate(layout, &name, Policy::default())?; }
    #[cfg(test)]
    writing("publish", &staging);
    std::fs::rename(&staging, &target).map_err(|why| format!("The assistant's index entry is prepared, but its folder could not be published: {why}. Move the obstructing target aside and retry the same name."))?;
    Ok::<(), String>(())
    })();
    if result.is_err() { let _ = std::fs::remove_dir_all(&staging); }
    result?;
    Ok(agent)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(tag: &str) -> Layout {
        let root = crate::storage::scratch::root().join(format!("assistant-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Layout::at(root)
    }

    #[test]
    fn the_owner_names_it_and_an_empty_name_takes_the_suggestion() {
        assert_eq!(name_from("House").unwrap(), "house");
        assert_eq!(name_from("  ").unwrap(), SUGGESTED_NAME);
        assert!(name_from("the house").unwrap_err().contains("cannot name an agent"));
    }

    #[test]
    fn the_shipped_assistant_works_in_its_own_folder_with_the_house_and_is_always_on() {
        let agent = super::super::identity::load("assistant", TEMPLATE).unwrap();
        assert!(agent.access.own_folder_only && agent.access.home_devices && agent.runtime.always_on);
        assert!(agent.runtime.allowed_tools.is_none(), "an allow list would refuse every device tool by name");
        for work in ["Bash", "Write", "Edit", "Project"] {
            assert!(!agent.runtime.permits_tool(work), "the assistant may call {work}");
        }
    }

    #[test]
    fn creating_it_installs_it_under_its_name_armed_and_refuses_a_second_of_the_same_name() {
        let layout = layout("create");
        let made = make_the_household_assistant(&layout, "Home-Helper").unwrap();
        assert_eq!(made.name, "home-helper");
        let installed = super::super::identity::installed(&layout);
        assert!(installed.iter().any(|agent| agent.name == "home-helper" && agent.runtime.always_on));
        let state = super::super::index::row_of(&layout, "home-helper").unwrap().state;
        assert!(state.armed(), "{state:?}");
        assert!(make_the_household_assistant(&layout, "home-helper").unwrap_err().contains("already here"));
        assert!(make_the_household_assistant(&layout, "minuteman").unwrap_err().contains("already here"));
        std::fs::remove_dir_all(layout.root()).unwrap();
    }
    #[test]
    fn a_failed_assistant_registration_does_not_take_its_name() {
        let layout = layout("failure");
        let blocked = super::super::index::path(&layout);
        std::fs::create_dir_all(&blocked).unwrap();
        let failed = make_the_household_assistant(&layout, "home-helper");
        assert!(failed.is_err(), "the index fault did not fire");
        assert!(!super::super::builtin::exists(&layout, "home-helper"), "a failed creation left a readable assistant and took its name: {failed:?}");
        std::fs::remove_dir(&blocked).unwrap();
        let retry = make_the_household_assistant(&layout, "home-helper").expect("removing the fault must allow the same name");
        assert_eq!(retry.name, "home-helper");
        assert!(super::super::index::row_of(&layout, "home-helper").unwrap().state.armed());
        std::fs::remove_dir_all(layout.root()).unwrap();
        for phase in ["approval", "manifest", "arm", "publish"] {
            use std::os::unix::fs::PermissionsExt;
            let home = self::layout(&format!("{phase}-failure"));
            let index = super::super::index::path(&home);
            let saved = home.root().join("saved-index");
            let failed = make_assistant_checked(&home, "home-helper", &|at, staging| {
                if at != phase { return; }
                match phase {
                    "approval" | "manifest" => std::fs::set_permissions(staging, std::fs::Permissions::from_mode(0o500)).unwrap(),
                    "arm" => { std::fs::rename(&index, &saved).unwrap(); std::fs::create_dir(&index).unwrap(); },
                    "publish" => std::fs::set_permissions(home.agents(), std::fs::Permissions::from_mode(0o500)).unwrap(),
                    _ => unreachable!(),
                }
            });
            let staging = home.root().join(".assistant-home-helper");
            if staging.exists() { std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700)).unwrap(); }
            if phase == "arm" { std::fs::remove_dir(&index).unwrap(); std::fs::rename(&saved, &index).unwrap(); }
            if phase == "publish" { std::fs::set_permissions(home.agents(), std::fs::Permissions::from_mode(0o700)).unwrap(); }
            assert!(failed.is_err(), "{phase} fault did not fire");
            assert!(!super::super::builtin::exists(&home, "home-helper"), "{phase} published a partial assistant");
            make_the_household_assistant(&home, "home-helper").unwrap();
            assert!(super::super::index::row_of(&home, "home-helper").unwrap().state.armed());
            std::fs::remove_dir_all(home.root()).unwrap();
        }
    }

}
