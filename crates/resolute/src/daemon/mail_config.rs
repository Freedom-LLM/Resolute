use std::path::Path;

use serde_json::{Map, Value, json};

use crate::refusal::Refusal;
use crate::storage::perms::{Class, Policy};

pub fn accepts_mail_field(key: &str) -> bool {
    key == "operator.email"
}

fn read_mail_document(path: &Path) -> Result<Map<String, Value>, Refusal> {
    let bytes = match crate::storage::atomic::read_regular(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(err) => {
            return Err(super::operators_file::or_the_daemons(
                &[path],
                Refusal::of_the_daemon(format!(
                    "{} could not be read: {err}. Nothing was changed. Fix the file or its \
                     permissions and run `resolute config check`.",
                    path.display()
                )),
            ));
        }
    };
    serde_json::from_slice(&bytes).map_err(|err: serde_json::Error| {
        let what = match err.classify() {
            serde_json::error::Category::Data => "holds JSON that is not an object of mail settings".to_string(),
            _ => format!("is not readable JSON ({err})"),
        };
        super::operators_file::or_the_daemons(
            &[path],
            Refusal::of_the_caller(format!(
                "{} {what}. Nothing was saved. The file is yours: make it an object of mail \
                 settings, or remove it to start again.",
                path.display()
            )),
        )
    })
}

pub fn mail_settings_rows(home: &Path, keys: &[String]) -> Result<Vec<Value>, Refusal> {
    let config = crate::config::load_for_the_daemon(home).map_err(|_| {
        super::operators_file::or_the_daemons(
            &[&home.join("config.toml")],
            Refusal::of_the_daemon(
                "Mail configuration could not be loaded. Nothing in these settings was read.",
            ),
        )
    })?;
    let keys: Vec<String> = keys.iter().filter(|key| accepts_mail_field(key)).cloned().collect();
    Ok(super::settings::values(Some(&config), &keys).as_array().cloned().unwrap_or_default())
}

pub fn no_email_agent(key: &str) -> String {
    format!(
        "`{key}` is not accepted: Resolute has no email agent, so nothing in it would send \
         or read mail with an `agent_email` setting. Nothing was saved. Remove that setting from the file that contains it and run `resolute config check`."
    )
}

pub fn refused_until_there_is_an_email_agent(key: &str) -> bool {
    key.split_once('.').is_some_and(|(table, _)| table == crate::config::RETIRED_MAIL_TABLE)
}

pub fn keep_mail_field(home: &Path, _secrets: &Path, key: &str, value: &str, credential: bool) -> Result<Value, Refusal> {
    if refused_until_there_is_an_email_agent(key) {
        return Err(Refusal::of_the_caller(no_email_agent(key)));
    }
    super::settings_input::operator_value_refusal(key, value, credential)?;
    if !accepts_mail_field(key) {
        return Err(Refusal::of_the_caller(format!(
            "`{key}` is not a mail setting. Nothing was saved."
        )));
    }
    if credential {
        return Err(Refusal::of_the_caller(format!("`{key}` is not a credential. Set it as an ordinary setting. Nothing was saved.")));
    }
    super::settings::validate_setting_write(home, key, value)?;
    let path = home.join("mail.json");
    let guard = crate::storage::lock::exclusive(&path);
    if !guard.was_taken() {
        return Err(Refusal::of_the_daemon(format!(
            "{} is held by something else right now, so nothing was saved. Another \
             Resolute writing the same mail settings takes this lock for a moment; \
             try again. If it stays held, `resolute daemon status` says what is \
             running.",
            path.display()
        )));
    }
    let mut document = read_mail_document(&path)?;
    if value.trim().is_empty() {
        document.remove(key);
    } else {
        document.insert(key.to_string(), json!(value));
    }
    let bytes = serde_json::to_vec_pretty(&document).map_err(|err| Refusal::of_the_daemon(format!("The mail settings could not be encoded: {err}. Nothing was saved. Run `resolute doctor`.")))?;
    crate::storage::atomic::write_replace(&path, &bytes, Policy::default(), Class::Data).map_err(|err| {
        super::operators_file::or_the_daemons(&[&path], Refusal::of_the_daemon(format!("{} could not be written: {err}. Nothing was saved. Fix its permissions and retry.", path.display())))
    })?;
    Ok(json!({"key": key, "saved": true, "written_to": path.display().to_string()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mail_setting_sent_as_a_credential_is_not_called_one() {
        let home = crate::storage::scratch::root().join(format!(
            "resolute-mail-shape-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let refused = keep_mail_field(&home, &home.join("secrets.toml"), "operator.email", "you@example.com", true)
            .expect_err("an address was stored as a secret");
        let mut no_agent = Vec::new();
        for (key, value, credential) in [
            ("agent_email.password", "hunter2", false),
            ("agent_email.password", "hunter2", true),
            ("agent_email.address", "agent@example.com", false),
        ] {
            no_agent.push(
                keep_mail_field(&home, &home.join("secrets.toml"), key, value, credential)
                    .expect_err("an agent_email setting was accepted with no email agent to use it"),
            );
        }
        let written = home.join("mail.json").exists() || home.join("secrets.toml").exists();
        let _ = std::fs::remove_dir_all(&home);
        let said = refused.message();
        assert!(!said.contains("is a mail credential"), "an address was called a credential: {said}");
        assert!(said.contains("is not a credential") && said.contains("ordinary setting"), "{said}");
        for refusal in no_agent {
            assert!(refusal.message().contains("Resolute has no email agent, so"), "{}", refusal.message());
        }
        assert!(!written, "a refused field was written");
    }

}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn mail_documents_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"{}", |path| {
            assert!(read_mail_document(path).map_err(|why| why.message().to_string())?.is_empty());
            Ok(())
        });
    }
}
