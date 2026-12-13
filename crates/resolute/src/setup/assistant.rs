use super::prompt::Prompt;
use crate::storage::Layout;

pub fn explain_the_own_agent(p: &mut dyn Prompt, layout: &Layout) -> std::io::Result<()> {
    let enabled = crate::agents::assistant::multi_agent_is_on(layout).map_err(std::io::Error::other)?;
    if enabled {
        p.say("Multi-agent is on: installed agents answer chat through their platform identities or agent_runtime.answers_messages.");
    } else {
        p.say("Your own agent answers chat by default.");
    }
    p.say("An additional household assistant is optional: resolute agent assistant.");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_legacy_setup_step_explains_each_mode_without_asking() {
        let root = crate::storage::scratch::root().join(format!("setup-assistant-mode-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        for enabled in [false, true] {
            std::fs::write(layout.config(), format!("[agent_runtime]\nmulti_agent = {enabled}\n")).unwrap();
            let mut prompt = crate::setup::prompt::Scripted::new(&[]);
            super::explain_the_own_agent(&mut prompt, &layout).unwrap();
            let said = prompt.output();
            assert_eq!(said.contains("Your own agent answers chat by default"), !enabled, "{said}");
            assert_eq!(said.contains("Multi-agent is on: installed agents answer chat"), enabled, "{said}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
