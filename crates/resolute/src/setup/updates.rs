use std::io;

use super::prompt::{Choice, Prompt};
use crate::storage::Layout;

pub const ASKED_FOR: &str = "Updates";

pub const CHOICES: &[Choice] = &[
    Choice::noted("off", "Off", "Manual only: resolute update"),
    Choice::noted("automatic", "Automatic", "Daily check; installs signed releases when idle; rolls back on failure"),
    Choice::noted("prompted", "Prompted", "Daily check; asks before installing"),
];

pub fn is_answered(layout: &Layout) -> bool {
    crate::config::load_for_the_daemon(layout.root())
        .ok()
        .is_some_and(|config| crate::daemon::updates::update_mode(Some(&config)).is_some())
}

pub const UNANSWERED: &str = "Updates: not chosen; no checks. Set: resolute setup updates";

pub fn ask_update_mode(p: &mut dyn Prompt, layout: &Layout) -> io::Result<Option<&'static str>> {
    ask_update_mode_where(p, layout, crate::update::release::compiled_location(), installed_by_a_package_manager())
}

pub const FROM_A_PACKAGE: &str = "Updates: this copy was installed by a package manager, so it is updated the way it was installed: for a .deb, `sudo apt update && sudo apt upgrade`. Resolute's own update checks are not offered for it.";

fn installed_by_a_package_manager() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut paths = vec![exe.clone()];
    if let Ok(canonical) = std::fs::canonicalize(&exe) && canonical != exe { paths.push(canonical); }
    paths.iter().any(|path| {
        [("dpkg-query", "-S"), ("rpm", "-qf")].iter().any(|(manager, asks)| {
            std::process::Command::new(manager).arg(asks).arg(path)
                .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
                .status().is_ok_and(|status| status.success())
        })
    })
}

pub const NOWHERE_TO_LOOK: &str = "Updates: not chosen. This build has no release location.";

#[cfg(test)]
mod release_path_tests {
    #[test]
    fn the_no_location_sentence_names_no_release_that_does_not_exist() {
        assert!(!super::NOWHERE_TO_LOOK.contains("installed from a release"), "{}", super::NOWHERE_TO_LOOK);
        assert!(super::NOWHERE_TO_LOOK.contains("This build has no release location"));
    }
}

pub fn ask_update_mode_where(p: &mut dyn Prompt, layout: &Layout, location: Option<String>, packaged: bool) -> io::Result<Option<&'static str>> {
    p.say("");
    if packaged {
        p.say(FROM_A_PACKAGE);
        return Ok(None);
    }
    if location.is_none() {
        p.say(NOWHERE_TO_LOOK);
        return Ok(None);
    }
    let chosen = match p.select(ASKED_FOR, CHOICES) {
        Ok(chosen) => chosen,
        Err(why) if why.kind() == io::ErrorKind::UnexpectedEof => {
            p.say(UNANSWERED);
            return Ok(None);
        }
        Err(why) => return Err(why),
    };
    crate::config::edit::set(&layout.config(), "update.mode", crate::config::edit::Setting::Str(chosen.to_string()))
        .map_err(|why| io::Error::other(why.to_string()))?;
    p.say(&format!("Updates: {chosen}. Change: resolute config set update.mode off|automatic|prompted"));
    Ok(Some(chosen))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_chooses_and_the_choice_is_written() {
        let root = crate::storage::scratch::root().join(format!("setup-updates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(root.clone());
        assert!(!is_answered(&layout));
        let mut p = super::super::prompt::Scripted::new(&["prompted"]);
        assert_eq!(ask_update_mode_where(&mut p, &layout, Some("https://releases.example".into()), false).unwrap(), Some("prompted"));
        assert!(is_answered(&layout));
        assert!(std::fs::read_to_string(layout.config()).unwrap().contains("mode = \"prompted\""));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_build_with_nowhere_to_look_is_not_offered_updates_it_cannot_find() {
        let root = crate::storage::scratch::root().join(format!("setup-updates-nowhere-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(root.clone());
        let mut p = super::super::prompt::Scripted::new(&[]);
        let chosen = ask_update_mode_where(&mut p, &layout, None, false).unwrap();
        let said = p.output();
        let written = std::fs::read_to_string(layout.config()).unwrap_or_default();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(chosen, None, "a build with no release location offered updates it can never find: {said}");
        assert!(!written.contains("mode =") && said.contains("release location"), "the owner is not told why updates are off: {said}");
    }

    #[test]
    fn a_copy_installed_by_a_package_manager_is_told_its_updates_come_from_the_package() {
        let root = crate::storage::scratch::root().join(format!("setup-updates-packaged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(root.clone());
        let mut packaged = super::super::prompt::Scripted::new(&["automatic"]);
        let chosen = ask_update_mode_where(&mut packaged, &layout, Some("https://releases.example".into()), true).unwrap();
        let said = packaged.output();
        let written = std::fs::read_to_string(layout.config()).unwrap_or_default();
        let mut released = super::super::prompt::Scripted::new(&["automatic"]);
        let control = ask_update_mode_where(&mut released, &layout, Some("https://releases.example".into()), false).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(chosen, None, "a copy a package manager installed was offered Resolute's own updates, which refuse to replace it: {said}");
        assert!(!written.contains("mode =") && said.contains("installed by a package manager") && said.contains("sudo apt update && sudo apt upgrade"), "a packaged copy is not told how it is updated: {said}");
        assert_eq!(control, Some("automatic"), "the control failed: a copy from a release is no longer offered updates");
    }

    #[test]
    fn a_setup_with_no_one_to_answer_leaves_it_unanswered() {
        let root = crate::storage::scratch::root().join(format!("setup-updates-eof-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(root.clone());
        let mut p = super::super::prompt::Scripted::new(&[]);
        assert_eq!(ask_update_mode_where(&mut p, &layout, Some("https://releases.example".into()), false).unwrap(), None);
        assert!(!is_answered(&layout));
        assert!(p.output().contains("not chosen; no checks"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
