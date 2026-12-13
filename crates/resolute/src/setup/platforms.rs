use super::prompt::{Choice, Prompt};
use crate::storage::Layout;

pub fn run(prompt: &mut dyn Prompt, layout: &Layout) -> std::io::Result<()> {
    run_with_start(prompt, layout, |layout| crate::cli::agent::ensure_daemon(layout, layout.root(), layout.root()).map_err(std::io::Error::other))
}

fn run_with_start(prompt: &mut dyn Prompt, layout: &Layout, start: impl FnOnce(&Layout) -> std::io::Result<()>) -> std::io::Result<()> {
    let platform = prompt.select(
        "Connect a private chat",
        &[
            Choice::new("telegram", "Telegram"),
            Choice::new("discord", "Discord"),
            Choice::new("slack", "Slack"),
            Choice::new("skip", "Skip"),
        ],
    )?;
    if platform == "skip" {
        return Ok(());
    }
    let mut keys = vec![format!("platforms.{platform}.token")];
    if platform == "slack" {
        keys.push("platforms.slack.app_token".into());
    }
    for key in keys {
        let token = prompt.input(&format!("{key} (blank keeps the stored token)"), true)?;
        if !token.trim().is_empty() {
            crate::daemon::settings::write_secret(
                &layout.config(),
                &layout.secrets(),
                &key,
                token.trim(),
            )
            .map_err(|why| std::io::Error::other(why.told()))?;
        }
    }
    let pairing = match crate::cli::client::Client::connect_if_running(&layout.socket())
        .map_err(std::io::Error::other)?
    {
        Some(client) => client
            .request(
                &crate::daemon::protocol::ClientMessage::PlatformPair {
                    platform: platform.into(),
                    add_another: false,
                },
                |message| match message {
                    crate::daemon::protocol::ServerMessage::Reply { data } => {
                        Some(Ok(data.clone()))
                    }
                    crate::daemon::protocol::ServerMessage::Error { message } => {
                        Some(Err(message.clone()))
                    }
                    _ => None,
                },
            )
            .map_err(std::io::Error::other)?,
        None => crate::daemon::platform_pairing::begin(layout.root(), platform)
            .map_err(std::io::Error::other)?,
    };
    start(layout)?;
    prompt.say(pairing["instruction"].as_str().unwrap_or_default());
    if let Some(url) = pairing["url"].as_str() {
        prompt.say(url);
    }
    if let Some(command) = pairing["command"].as_str() {
        prompt.say(command);
    }
    prompt.say("The bot accepts only pairing until your private chat is proven. Settings shows the connection after the daemon reloads.");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn setup_shows_a_copy_line_without_asking_the_operator_to_type_the_code() {
        for platform in ["discord", "slack"] {
            let root = crate::storage::scratch::root().join(format!(
                "setup-private-chat-{}",
                crate::session::live::new_id()
            ));
            let layout = crate::storage::Layout::at(&root);
            std::fs::create_dir_all(&root).unwrap();
            let answers = if platform == "slack" {
                vec![platform, "test-bot-credential", "test-app-credential"]
            } else {
                vec![platform, "test-bot-credential"]
            };
            let mut prompt = crate::setup::prompt::Scripted::new(&answers);
            super::run_with_start(&mut prompt, &layout, |_| Ok(())).unwrap();
            assert!(prompt.exhausted());
            let shown = prompt.output();
            assert!(
                shown.contains("Copy the line below")
                    && shown.lines().any(|line| line.starts_with("pair ")),
                "{shown}"
            );
            assert!(
                !shown.contains("test-bot-credential") && !shown.contains("test-app-credential")
            );
            assert!(crate::daemon::platform_pairing::waiting(
                &root,
                crate::agents::connector::Platform::parse(platform).unwrap()
            ));
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}
