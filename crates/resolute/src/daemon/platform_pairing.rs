use crate::agents::connector::{self, Platform};
use crate::storage::Layout;
use base64::Engine;
use serde_json::{Value, json};
use std::io::Read;
use std::path::Path;

#[derive(Default)]
struct Book {
    pending: Vec<Pending>,
    owners: Vec<Owner>,
    notice: Option<String>,
    approvals_told: bool,
}

struct Pending {
    platform: String,
    code_hash: String,
    made: u64,
    add_another: bool,
}

struct Owner {
    platform: String,
    conversation: String,
    sender: String,
    username: String,
    display_name: String,
    added_chat: bool,
}

fn now() -> Result<u64, String> {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_secs()).map_err(|_| "The clock cannot time chat pairing. The operator must correct the machine clock and request a new code in Settings.".into())
}

pub const FILE: &str = "platform-pairing.json";
pub const DAMAGED: &str = ".damaged";

fn read_private_text(path: &Path) -> std::io::Result<String> {
    let mut text = String::new();
    crate::storage::atomic::open_regular_file(path, true)?.read_to_string(&mut text)?;
    Ok(text)
}

fn path(home: &Path) -> std::path::PathBuf {
    home.join(FILE)
}

fn read(home: &Path) -> Result<Book, String> {
    let _guard = locked(home)?;
    read_locked(home)
}

fn read_locked(home: &Path) -> Result<Book, String> {
    match read_private_text(&path(home)) {
        Ok(text) => {
            let mut book = decode(&text).map_err(|why| format!("Chat pairing cannot be read: {why}. Open Settings and use Reset pairing for this platform, then pair again. A reset sets the damaged record aside and removes this platform's private chats from the allowed chats, since pairing may have added any of them; group chats stay. A damaged record blocks chat intake because the previous owner pins cannot be verified."))?;
            let at = now()?;
            let before = book.pending.len();
            book.pending.retain(|row| at >= row.made && at - row.made < 600);
            if before != book.pending.len() { save(home, &book)?; }
            Ok(book)
        },
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
        Err(why) if why.kind() == std::io::ErrorKind::InvalidData => Err(format!("Chat pairing cannot be read: {why}. Open Settings and use Reset pairing for this platform, then pair again. A reset sets the damaged record aside and removes this platform's private chats from the allowed chats, since pairing may have added any of them; group chats stay. A damaged record blocks chat intake because the previous owner pins cannot be verified.")),
        Err(why) => Err(format!("The chat pairing record could not be opened: {why}. The operator must repair access to the data folder; nothing was reset and no chat was removed.")),
    }
}

fn save(home: &Path, book: &Book) -> Result<(), String> {
    crate::storage::atomic::write_replace(&path(home), &serde_json::to_vec(&json!({"notice":book.notice,"approvals_told":book.approvals_told,"pending":book.pending.iter().map(|row| json!({"platform":row.platform,"code_hash":row.code_hash,"made":row.made,"add_another":row.add_another})).collect::<Vec<_>>(), "owners":book.owners.iter().map(|row| json!({"platform":row.platform,"conversation":row.conversation,"sender":row.sender,"username":row.username,"display_name":row.display_name,"added_chat":row.added_chat})).collect::<Vec<_>>()})).map_err(|why| why.to_string())?, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private).map_err(|why| format!("Chat pairing could not be saved: {why}. The operator must repair access to the data folder and request a new pairing in Settings."))
}

fn locked(home: &Path) -> Result<crate::storage::lock::Guard, String> {
    std::fs::create_dir_all(home).map_err(|why| format!("Chat pairing cannot use the data folder: {why}. The operator must repair access and retry pairing in Settings."))?;
    let guard = crate::storage::lock::exclusive(&path(home));
    if guard.was_taken() {
        Ok(guard)
    } else {
        Err("Chat pairing is busy. The operator can retry in Settings.".into())
    }
}

pub fn begin(home: &Path, platform: &str) -> Result<Value, String> {
    begin_options(home, platform, false)
}

pub fn begin_options(home: &Path, platform: &str, add_another: bool) -> Result<Value, String> {
    let platform =
        Platform::parse(platform).ok_or("Choose Telegram, Discord or Slack in Settings.")?;
    if super::devices::locked_down(home) {
        return Err(super::devices::A_CHAT_IN_A_LOCKDOWN.into());
    }
    let config = crate::config::load_for_the_daemon(home).map_err(|why| why.to_string())?;
    let mut keys = vec![format!("platforms.{}.token", platform.as_str())];
    if platform == Platform::Slack {
        keys.push("platforms.slack.app_token".into());
    }
    for key in keys {
        if config
            .get(&key)
            .and_then(|entry| entry.node.as_str())
            .is_none_or(|value| value.trim().is_empty())
        {
            return Err(format!(
                "Save the {} bot credentials in Settings before pairing.",
                platform.as_str()
            ));
        }
    }
    let username = if platform == Platform::Telegram {
        Some(telegram_username(home)?)
    } else {
        None
    };
    let _guard = locked(home)?;
    let mut book = read_locked(home)?;
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes)).map_err(|why| format!("Chat pairing could not make a secure code: {why}. The operator must restore the machine random source and request a new code in Settings."))?;
    let code = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    book.pending.retain(|row| row.platform != platform.as_str());
    book.pending.push(Pending {
        platform: platform.as_str().into(),
        code_hash: crate::events::log::sha256_hex(code.as_bytes()),
        made: now()?,
        add_another,
    });
    save(home, &book)?;
    let url = username.map(|username| format!("https://t.me/{username}?start={code}"));
    let mut instruction = match &url {
        Some(_) => "Open your private Telegram chat with the link below and tap Start within ten minutes. Keep the link private: pairing gives this chat access to the agent and shared memory on this machine.".to_string(),
        None => format!("Copy the line below and paste it into a private message to your {} bot within ten minutes. Keep the code private: pairing gives this chat access to the agent and shared memory on this machine.", platform.as_str()),
    };
    if platform == Platform::Slack { instruction.push_str(" The Slack bot needs the users:read permission to show the paired account name."); }
    Ok(
        json!({"platform":platform.as_str(), "code":code, "url":url, "command":if platform == Platform::Telegram { None } else { Some(format!("pair {code}")) }, "instruction":instruction, "daemon_restart":!super::platforms::running(home, platform.as_str())}),
    )
}

pub(crate) fn config_for_backup(home: &Path) -> Result<String, String> {
    let _guard = locked(home)?;
    let book = read_locked(home);
    let text = match crate::storage::atomic::read_regular_text(Layout::at(home).config()) {
        Ok(text) => text,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(why) => return Err(why.to_string()),
    };
    let unknown: Vec<String>;
    let ids: Vec<&str> = match &book {
        Ok(book) => book.owners.iter().filter(|row| row.added_chat).map(|row| row.conversation.as_str()).collect(),
        Err(_) => {
            let config = crate::config::load_for_the_daemon(home).map_err(|error| error.to_string())?;
            unknown = config.get("platforms.allowed_chat_ids").and_then(|entry| entry.node.as_array()).into_iter().flatten().filter_map(|row| row.as_str().map(str::to_string))
                .filter(|id| [Platform::Telegram, Platform::Discord, Platform::Slack].into_iter().any(|platform| connector::conversation_is_private(platform, id))).collect();
            unknown.iter().map(String::as_str).collect()
        }
    };
    if ids.is_empty() {
        return Ok(text);
    }
    let mut doc = text.parse::<toml_edit::DocumentMut>().map_err(|why| why.to_string())?;
    if let Some(chats) = doc.get_mut("platforms").and_then(|platforms| platforms.get_mut("allowed_chat_ids")).and_then(toml_edit::Item::as_array_mut) {
        chats.retain(|row| !row.as_str().is_some_and(|id| ids.contains(&id)));
    }
    Ok(doc.to_string())
}

pub fn waiting(home: &Path, platform: Platform) -> bool {
    let Ok(at) = now() else { return false };
    read(home).is_ok_and(|book| {
        book.pending
            .iter()
            .any(|row| row.platform == platform.as_str() && at >= row.made && at - row.made < 600)
    })
}

pub fn receive(home: &Path, platform: Platform, conversation: &str, sender: Option<&str>, text: &str, forwarded: bool) -> Option<Result<String, String>> {
    receive_with_account(home, platform, conversation, sender, text, forwarded, || lookup_account(home, platform, sender.unwrap_or_default()))
}

fn receive_with_account(home: &Path, platform: Platform, conversation: &str, sender: Option<&str>, text: &str, forwarded: bool, account: impl FnOnce() -> Result<Value, String>) -> Option<Result<String, String>> {
    let private = connector::conversation_is_private(platform, conversation);
    let refused = forwarded || !private || sender.is_none_or(str::is_empty)
        || (platform == Platform::Telegram && sender != Some(conversation)) || super::devices::locked_down(home);
    let mut words = text.split_whitespace();
    let command = words.next().unwrap_or_default();
    let pairing_command = match platform {
        Platform::Telegram => command == "/start" || command.starts_with("/start@"),
        Platform::Discord | Platform::Slack => matches!(command, "pair" | "/pair"),
    };
    let code = pairing_command.then(|| words.next()).flatten().filter(|code| code.len() == 43 && code.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'));
    if code.is_none() && !refused { return None; }
    let result = (|| {
        let _guard = locked(home)?;
        let mut book = match read_locked(home) {
            Ok(book) => book,
            Err(_) if refused => return Ok(None),
            Err(why) => return Err(why),
        };
        if !book.pending.iter().any(|row| row.platform == platform.as_str()) { return Ok(None); }
        let candidates: Vec<&str> = if refused {
            text.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-').filter(|part| part.len() == 43).collect()
        } else { code.into_iter().collect() };
        let index = book.pending.iter().position(|row| row.platform == platform.as_str() && candidates.iter().any(|candidate| super::browser::same_secret(&row.code_hash, &crate::events::log::sha256_hex(candidate.as_bytes()))));
        if code.is_none() && index.is_none() { return Ok(None); }
        if refused {
            if let Some(index) = index {
                book.pending.remove(index);
                let locked = super::devices::locked_down(home) && !forwarded && private;
                let said = match locked {
                    true => "Resolute is locked down, so this pairing code is now void; request a new one in Settings once the lockdown is lifted.",
                    false => "This code was seen outside your private chat and is now void; request a new one in Settings.",
                };
                book.notice = Some(said.into());
                save(home, &book)?;
                file_notice(home, match locked { true => "A pairing code arrived while Resolute was locked down and is now void. Request a new one in Settings once the lockdown is lifted.", false => "A pairing code was seen outside the operator's verified private chat and is now void. Request a new one in Settings." }, crate::storage::perms::Policy::default())?;
                return Err(said.into());
            }
            return Ok((!private).then(String::new));
        }
        let index = index.ok_or("This pairing code is invalid or expired. The operator can request a new code in Settings.")?;
        let pending = book.pending.remove(index);
        save(home, &book)?;
        let names = account().map_err(|_| "The platform could not identify this account. This code is now void; the operator can check connection permissions and request a new code in Settings.".to_string())?;
        let display_name = names["display_name"].as_str().filter(|name| !name.is_empty()).map(str::to_string).unwrap_or_else(|| sender.unwrap_or_default().to_string());
        let username = names["username"].as_str().unwrap_or_default().to_string();
        let add_another = pending.add_another;
        let removed: Vec<String> = book.owners.iter().filter(|row| row.platform == platform.as_str() && (!add_another || row.conversation == conversation) && row.added_chat).map(|row| row.conversation.clone()).collect();
        let added_chat = crate::config::edit::reconcile_strings(&Layout::at(home).config(), "platforms.allowed_chat_ids", &removed, Some(conversation)).map_err(|why| format!("The chat could not be allowed: {why}. Retry pairing in Settings."))? || removed.iter().any(|old| old == conversation);
        book.owners.retain(|row| row.platform != platform.as_str() || (add_another && row.conversation != conversation));
        book.owners.push(Owner { platform: platform.as_str().into(), conversation: conversation.into(), sender: sender.unwrap().into(), username: username.clone(), display_name: display_name.clone(), added_chat });
        let account = if username.is_empty() { display_name } else { format!("{display_name} (@{username})") };
        book.notice = Some(format!("{} paired account {account}. Review or unpair it in Settings if this is not your account.", platform.as_str()));
        save(home, &book)?;
        let approves = approvals_in_the_paired_chat(home);
        book.approvals_told |= approves;
        save(home, &book)?;
        file_notice(home, &format!("{} paired account {account}, sender {}, conversation {conversation}. This chat can use the agent and shared memory{}. Review or unpair it in Settings if this is not your account.", platform.as_str(), sender.unwrap(), if approves { APPROVES_IN_THE_NOTICE } else { "" }), crate::storage::perms::Policy::default())?;
        Ok(Some(format!("Your private chat is paired as {account}. {}What is your name, and how do you like answers? Tell the agent here and it will remember for you.", if approves { APPROVES_IN_THE_REPLY } else { "" })))
    })();
    if !private { return match result { Ok(None) => None, _ => Some(Ok(String::new())) }; }
    match result { Ok(Some(said)) => Some(Ok(said)), Ok(None) => None, Err(why) => Some(Err(why)) }
}

pub fn status(home: &Path, platform: &str) -> Result<Value, String> {
    let platform = Platform::parse(platform).ok_or("Choose Telegram, Discord or Slack in Settings.")?;
    let book = read(home)?;
    Ok(json!({"platform":platform.as_str(), "pending":book.pending.iter().any(|row| row.platform == platform.as_str()), "owners":book.owners.iter().filter(|row| row.platform == platform.as_str()).map(|row| json!({"conversation":row.conversation,"sender":row.sender,"username":if row.username.is_empty() {None} else {Some(&row.username)},"display_name":row.display_name})).collect::<Vec<_>>()}))
}

fn undecodable(home: &Path) -> bool {
    match read_private_text(&path(home)) {
        Ok(text) => decode(&text).is_err(),
        Err(why) => why.kind() == std::io::ErrorKind::InvalidData,
    }
}

pub fn unpair(home: &Path, platform: &str, conversation: Option<&str>, reset: bool) -> Result<Value, String> {
    let platform = Platform::parse(platform).ok_or("Choose Telegram, Discord or Slack in Settings.")?;
    {
        let _guard = locked(home)?;
        let mut book = match read_locked(home) {
            Ok(book) => book,
            Err(why) if reset && conversation.is_none() && undecodable(home) => {
                let config = crate::config::load_for_the_daemon(home).map_err(|error| error.to_string())?;
                let private: Vec<String> = config.get("platforms.allowed_chat_ids").and_then(|entry| entry.node.as_array()).into_iter().flatten().filter_map(|row| row.as_str().map(str::to_string)).filter(|id| connector::conversation_is_private(platform, id)).collect();
                crate::config::edit::reconcile_strings(&Layout::at(home).config(), "platforms.allowed_chat_ids", &private, None).map_err(|error| format!("The allowed chats could not be changed: {error}. Nothing was reset; the operator must repair access to the configuration and try Reset pairing again."))?;
                let aside = home.join(format!("{FILE}{DAMAGED}"));
                std::fs::rename(path(home), &aside).map_err(|error| format!("The private chats were removed from the allowed chats, but the damaged pairing record could not be set aside: {error}. The operator must repair access to the data folder and try Reset pairing again."))?;
                let repaired = Book { notice: Some(format!("Pairing was reset from Settings. The damaged record was set aside as {FILE}{DAMAGED} and {} private {} chat(s) were removed from the allowed chats, since pairing may have added any of them; group chats stayed. Pair your own chat again. Previous problem: {why}", private.len(), platform.as_str())), ..Book::default() };
                save(home, &repaired)?;
                repaired
            },
            Err(why) if reset => return Err(format!("{why} A reset is only for a pairing record that cannot be decoded; this one was not reset.")),
            Err(why) => return Err(why),
        };
        let matches = |row: &Owner| row.platform == platform.as_str() && conversation.is_none_or(|conversation| row.conversation == conversation);
        let removed: Vec<String> = book.owners.iter().filter(|row| matches(row) && row.added_chat).map(|row| row.conversation.clone()).collect();
        crate::config::edit::reconcile_strings(&Layout::at(home).config(), "platforms.allowed_chat_ids", &removed, None).map_err(|why| why.to_string())?;
        book.owners.retain(|row| !matches(row));
        book.pending.retain(|row| row.platform != platform.as_str());
        if !book.notice.as_deref().is_some_and(|notice| notice.starts_with("Pairing was reset from Settings.")) { book.notice = None; }
        save(home, &book)?;
    }
    let mut result = status(home, platform.as_str())?;
    result["daemon_restart"] = json!(false);
    Ok(result)
}

pub(crate) fn owner_matches(home: &Path, platform: Platform, conversation: &str, sender: Option<&str>) -> bool {
    if !connector::conversation_is_private(platform, conversation) { return false; }
    let Ok(book) = read(home) else { return false };
    let Ok(config) = crate::config::load_for_the_daemon(home) else { return false };
    let listed = config.get("platforms.allowed_chat_ids").and_then(|item| item.node.as_array()).is_some_and(|rows| rows.iter().any(|row| row.as_str() == Some(conversation)));
    listed && book.owners.iter().any(|row| row.platform == platform.as_str() && row.conversation == conversation && sender == Some(row.sender.as_str()))
}

pub const APPROVES_IN_THE_NOTICE: &str = ", and approve the agent's actions there one at a time; Settings > Configurations turns chat approvals off";

pub const APPROVES_IN_THE_REPLY: &str = "Before an action the agent asks you here, and you approve it once or deny it; Settings > Configurations on the dashboard turns that off. ";

pub const APPROVALS_NOW_IN_THE_PAIRED_CHAT: &str = "Your paired private chat can now approve the agent's actions one at a time: the agent asks there before an action and you approve it once or deny it. Settings > Configurations turns chat approvals off; Unpair in Settings removes the chat.";

fn approvals_in_the_paired_chat(home: &Path) -> bool {
    crate::config::load_for_the_daemon(home).ok().is_some_and(|config| connector::PlatformPolicy::from_config(Some(&config)).the_owners_chat_approves())
}

pub(crate) fn tell_of_owner_chat_approvals(home: &Path) -> Result<(), String> {
    let unsaid = crate::config::load_for_the_daemon(home).ok().is_some_and(|config| config.written_in_a_layer(connector::OWNER_CHAT_APPROVALS).is_none() && !connector::PlatformPolicy::from_config(Some(&config)).allow_permission_prompts);
    if !unsaid || path(home).try_exists().is_ok_and(|exists| !exists) { return Ok(()); }
    let _guard = locked(home)?;
    let mut book = read_locked(home)?;
    if book.approvals_told || book.owners.is_empty() { return Ok(()); }
    book.approvals_told = true;
    save(home, &book)?;
    file_notice(home, APPROVALS_NOW_IN_THE_PAIRED_CHAT, crate::storage::perms::Policy::default())
}

pub(crate) fn has_an_owner(home: &Path, platform: Platform, conversation: &str) -> bool {
    read(home).map_or(true, |book| book.owners.iter().any(|row| row.platform == platform.as_str() && row.conversation == conversation))
}

thread_local! { static OWNER: std::cell::RefCell<Option<Value>> = const { std::cell::RefCell::new(None) }; }

pub(crate) struct OwnerScope(Option<Value>);
impl Drop for OwnerScope { fn drop(&mut self) { OWNER.with(|owner| *owner.borrow_mut() = self.0.take()); } }

pub(crate) fn owner_scope(home: &Path, platform: Platform, conversation: &str, sender: Option<&str>) -> OwnerScope {
    let proof = owner_matches(home, platform, conversation, sender).then(|| json!({"platform":platform.as_str(),"conversation":conversation,"sender":sender}));
    OwnerScope(OWNER.with(|owner| owner.replace(proof)))
}

pub(crate) fn mark_session(layout: &Layout, session: &str) -> Result<(), String> {
    OWNER.with(|owner| {
        if let Some(proof) = owner.borrow().as_ref() {
            crate::storage::atomic::write_replace(&layout.session(session).join("paired_owner"), proof.to_string().as_bytes(), crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private).map_err(|why| why.to_string())?;
        }
        Ok(())
    })
}

pub(crate) fn carry(layout: &Layout, parent: &str, child: &str) -> Option<String> {
    let held = layout.session(parent).join("paired_owner");
    let withheld = |why: String| format!("The paired-chat proof at {} could not be given to sub-agent {child}: {why}. The sub-agent started without it, so it cannot save memory or ask for approval as the paired owner. The operator can repair access to {}, or pair the chat again from Settings.", held.display(), layout.session(parent).display());
    let proof = match read_private_text(&held) {
        Ok(proof) => proof,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return None,
        Err(why) => return Some(withheld(why.to_string())),
    };
    crate::storage::atomic::write_replace(&layout.session(child).join("paired_owner"), proof.as_bytes(), crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private).err().map(|why| withheld(why.to_string()))
}

pub(crate) fn resume_is_same_owner(layout: &Layout, session: &str) -> bool {
    let marker = read_private_text(&layout.session(session).join("paired_owner"));
    OWNER.with(|owner| match (owner.borrow().as_ref(), marker) {
        (None, Err(why)) if why.kind() == std::io::ErrorKind::NotFound => true,
        (Some(expected), Ok(raw)) => serde_json::from_str::<Value>(&raw).is_ok_and(|held| held == *expected) && paired_session(layout, session),
        _ => false,
    })
}

pub(crate) fn the_paired_owner_sent(layout: &Layout, session: &str, said: &str) -> Option<Platform> {
    if said.contains("<untrusted origin=\"") { return None; }
    let held: Value = serde_json::from_str(&read_private_text(&layout.session(session).join("paired_owner")).ok()?).ok()?;
    let sender = OWNER.with(|owner| owner.borrow().as_ref().filter(|proof| **proof == held).is_some());
    let platform = held["platform"].as_str().and_then(Platform::parse)?;
    (sender && paired_session(layout, session)).then_some(platform)
}

pub(crate) fn paired_session(layout: &Layout, session: &str) -> bool {
    let Ok(raw) = read_private_text(&layout.session(session).join("paired_owner")) else { return false };
    let Ok(proof) = serde_json::from_str::<Value>(&raw) else { return false };
    let Some(platform) = proof["platform"].as_str().and_then(Platform::parse) else { return false };
    owner_matches(layout.root(), platform, proof["conversation"].as_str().unwrap_or_default(), proof["sender"].as_str())
}

fn lookup_account(home: &Path, platform: Platform, sender: &str) -> Result<Value, String> {
    let config = crate::config::load_for_the_daemon(home).map_err(|why| why.to_string())?;
    let text = |key: &str| config.get(key).and_then(|entry| entry.node.as_str()).unwrap_or_default().to_string();
    let token = text(&format!("platforms.{}.token", platform.as_str()));
    let base = text(&format!("platforms.{}.api_base_url", platform.as_str()));
    let app = text("platforms.slack.app_token");
    let sender = sender.to_string();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|why| why.to_string())?;
        let timeout = std::time::Duration::from_secs(10);
        runtime.block_on(async {
            match platform {
                Platform::Telegram => crate::agents::telegram::Api::new(if base.is_empty() {crate::agents::telegram::DEFAULT_API_BASE} else {&base}, &token, timeout)?.account(&sender).await,
                Platform::Discord => crate::agents::discord::Api::new(if base.is_empty() {crate::agents::discord::DEFAULT_API_BASE} else {&base}, &token, timeout)?.account(&sender).await,
                Platform::Slack => crate::agents::slack::Api::new(if base.is_empty() {crate::agents::slack::DEFAULT_API_BASE} else {&base}, &token, &app, timeout)?.account(&sender).await,
            }
        })
    }).join().unwrap_or_else(|_| Err("Account lookup did not complete.".into()))
}


fn file_notice(home: &Path, text: &str, policy: crate::storage::perms::Policy) -> Result<(), String> {
    let layout = Layout::at(home);
    std::fs::create_dir_all(layout.agents().join(super::platforms::THE_OWN_AGENT)).map_err(|why| why.to_string())?;
    crate::agents::notices::file_a_notice(&layout, super::platforms::THE_OWN_AGENT, text, policy)
}

pub(crate) fn operator_notices(home: &Path) -> Vec<String> {
    if path(home).try_exists().is_ok_and(|exists| !exists) { return Vec::new(); }
    match read(home) { Ok(book) => book.notice.into_iter().collect(), Err(why) => vec![why] }
}

pub fn refresh(home: &Path, chats: &mut Vec<String>, users: &mut Vec<String>) {
    if let Ok(config) = crate::config::load_for_the_daemon(home) {
        for (key, list) in [
            ("platforms.allowed_chat_ids", chats),
            ("platforms.allowed_user_ids", users),
        ] {
            *list = config
                .get(key)
                .and_then(|entry| entry.node.as_array())
                .map(|rows| {
                    rows.iter()
                        .filter_map(|row| row.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
        }
    }
}

pub fn sender_permitted(
    home: &Path,
    platform: Platform,
    chats: &[String],
    users: &[String],
    conversation: &str,
    sender: Option<&str>,
) -> bool {
    let Ok(book) = read(home) else { return false };
    if let Some(owner) = book
        .owners
        .iter()
        .find(|row| row.platform == platform.as_str() && row.conversation == conversation)
    {
        return connector::chat_permitted(chats, conversation)
            && sender == Some(owner.sender.as_str())
            && connector::conversation_is_private(platform, conversation);
    }
    connector::platform_sender_permitted(platform, chats, users, conversation, sender)
}

fn decode(text: &str) -> Result<Book, String> {
    let data: Value = serde_json::from_str(text).map_err(|why| why.to_string())?;
    let pending = data["pending"]
        .as_array()
        .filter(|rows| rows.len() <= 3)
        .ok_or("invalid pending pairings")?;
    let owners = data["owners"]
        .as_array()
        .filter(|rows| rows.len() <= 1024)
        .ok_or("invalid paired owners")?;
    let field = |row: &Value, key: &str| -> Result<String, String> {
        row[key]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("missing {key}"))
    };
    let mut book = Book { notice: data["notice"].as_str().map(str::to_string), approvals_told: data["approvals_told"].as_bool().unwrap_or(false), ..Book::default() };
    for row in pending {
        let platform = field(row, "platform")?;
        if Platform::parse(&platform).is_none()
            || book.pending.iter().any(|held| held.platform == platform)
        {
            return Err("invalid or duplicate platform".into());
        }
        let code_hash = field(row, "code_hash")?;
        if code_hash.len() != 64 || !code_hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("invalid pairing code hash".into());
        }
        book.pending.push(Pending {
            platform,
            code_hash,
            made: row["made"].as_u64().ok_or("invalid pairing clock")?,
            add_another: row["add_another"].as_bool().unwrap_or(false),
        });
    }
    for row in owners {
        let platform = field(row, "platform")?;
        let conversation = field(row, "conversation")?;
        let sender = field(row, "sender")?;
        if !Platform::parse(&platform).is_some_and(|platform| {
            connector::conversation_is_private(platform, &conversation)
                && (platform != Platform::Telegram || sender == conversation)
        }) || book
            .owners
            .iter()
            .any(|held| held.platform == platform && held.conversation == conversation)
        {
            return Err("invalid or duplicate paired owner".into());
        }
        book.owners.push(Owner {
            platform,
            conversation,
            sender,
            username: row["username"].as_str().unwrap_or_default().into(),
            display_name: row["display_name"].as_str().unwrap_or_default().into(),
            added_chat: row["added_chat"].as_bool().unwrap_or(false),
        });
    }
    Ok(book)
}

fn telegram_username(home: &Path) -> Result<String, String> {
    let config = crate::config::load_for_the_daemon(home).map_err(|why| why.to_string())?;
    let token = config
        .get("platforms.telegram.token")
        .and_then(|entry| entry.node.as_str())
        .filter(|token| !token.is_empty())
        .ok_or("Save the Telegram bot token in Settings before pairing.")?
        .to_string();
    let base = config
        .get("platforms.telegram.api_base_url")
        .and_then(|entry| entry.node.as_str())
        .unwrap_or(crate::agents::telegram::DEFAULT_API_BASE)
        .to_string();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|why| why.to_string())?;
        let api = crate::agents::telegram::Api::new(&base, &token, std::time::Duration::from_secs(10))?;
        let username = runtime.block_on(api.identity()).map_err(|why| format!("Telegram could not verify the bot: {why}. The operator can check its token and connection in Settings, then retry pairing."))?;
        let username = username.trim_start_matches('@');
        if username.is_empty() || !username.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') { return Err("Telegram did not identify this bot. The operator can check the token in Settings and retry pairing.".into()); }
        Ok(username.to_string())
    }).join().unwrap_or_else(|_| Err("Telegram pairing could not identify the bot. The operator can retry in Settings.".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receive(home: &Path, platform: Platform, conversation: &str, sender: Option<&str>, text: &str, forwarded: bool) -> Option<Result<String, String>> {
        super::receive_with_account(home, platform, conversation, sender, text, forwarded, || Ok(json!({"username":"operator","display_name":"River Vale"})))
    }


    struct Home(std::path::PathBuf);
    impl Home {
        fn new() -> Self {
            let home = Self(crate::storage::scratch::root().join(format!(
                "private-chat-proof-{}",
                crate::session::live::new_id()
            )));
            std::fs::create_dir_all(&home.0).unwrap();
            std::fs::write(home.0.join("config.toml"), "[platforms]\nallowed_chat_ids = ['existing']\n[platforms.discord]\ntoken = 'test-discord-token'\n[platforms.slack]\ntoken = 'test-slack-token'\napp_token = 'test-app-token'\n").unwrap();
            home
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn pairing_requests_require_admin_authority() {
        for platform in ["telegram", "discord", "slack"] {
            let request = super::super::protocol::ClientMessage::parse(
                &json!({"type":"platform.pair", "platform":platform}).to_string(),
            )
            .unwrap();
            assert_eq!(
                super::super::levels::level_needed(&request),
                super::super::levels::Level::Admin
            );
        }
    }

    #[test]
    fn only_an_unforwarded_private_chat_with_a_live_code_is_trusted() {
        let measured = std::time::Instant::now();
        let home = Home::new();
        for (platform, private, group, sender) in [
            (Platform::Discord, "dm:55", "guild:55", "owner"),
            (Platform::Slack, "team:D55", "team:C55", "owner"),
        ] {
            for (conversation, who, wrong, forwarded) in [
                (group, Some(sender), false, false),
                (private, None, false, false),
                (private, Some(sender), true, false),
                (private, Some(sender), false, true),
            ] {
                let code = begin(&home.0, platform.as_str()).unwrap()["code"].as_str().unwrap().to_string();
                let text = if wrong { "pair wrong".into() } else { format!("pair {code}") };
                let refused = receive(&home.0, platform, conversation, who, &text, forwarded);
                assert!(refused.is_none_or(|result| result.is_err() || result.is_ok_and(|said| said.is_empty())));
                assert_eq!(waiting(&home.0, platform), wrong);
            }
            let code = begin(&home.0, platform.as_str()).unwrap()["code"].as_str().unwrap().to_string();
            assert_eq!(code.len(), 43);
            assert!(receive(&home.0, platform, private, Some(sender), &format!("pair {code}"), false).unwrap().is_ok());
            assert!(!waiting(&home.0, platform));
            assert!(receive(&home.0, platform, private, Some(sender), &format!("pair {code}"), false).is_none());
            let chats = vec![private.into()];
            assert!(sender_permitted(
                &home.0,
                platform,
                &chats,
                &[],
                private,
                Some(sender)
            ));
            assert!(!sender_permitted(
                &home.0,
                platform,
                &chats,
                &["other".into()],
                private,
                Some("other")
            ));
            assert!(!sender_permitted(
                &home.0,
                platform,
                &[],
                &[],
                private,
                Some(sender)
            ));
        }
        let config = std::fs::read_to_string(home.0.join("config.toml")).unwrap();
        assert!(
            config.contains("existing") && config.contains("dm:55") && config.contains("team:D55")
        );
        eprintln!(
            "Private/unforwarded/code/replay/sender controls measured in {:?}",
            measured.elapsed()
        );
    }

    #[test]
    fn an_expired_code_a_clock_rollback_and_a_damaged_book_fail_closed() {
        let home = Home::new();
        let code = begin(&home.0, "discord").unwrap()["code"]
            .as_str()
            .unwrap()
            .to_string();
        let mut book = read(&home.0).unwrap();
        let at = now().unwrap();
        for made in [at - 601, at + 600] {
            book.pending[0].made = made;
            save(&home.0, &book).unwrap();
            assert!(!waiting(&home.0, Platform::Discord));
            assert!(receive(&home.0, Platform::Discord, "dm:55", Some("owner"), &format!("pair {code}"), false).is_none());
            assert!(serde_json::from_str::<Value>(&std::fs::read_to_string(path(&home.0)).unwrap()).unwrap()["pending"].as_array().unwrap().is_empty());
        }
        std::fs::write(path(&home.0), "damaged").unwrap();
        assert!(!sender_permitted(
            &home.0,
            Platform::Discord,
            &["dm:55".into()],
            &[],
            "dm:55",
            Some("owner")
        ));
        assert!(begin(&home.0, "discord").is_err());
    }

    #[test]
    fn a_damaged_record_is_reset_only_when_asked_and_only_of_its_platforms_private_chats() {
        let home = Home::new();
        std::fs::write(home.0.join("config.toml"), "[platforms]\nallowed_chat_ids = [\"dm:41\", \"77:88\", \"555\", \"-100245\"]\n[platforms.discord]\ntoken='test-bot'\n").unwrap();
        std::fs::write(path(&home.0), "damaged").unwrap();
        let listed = || -> Vec<String> {
            let config = crate::config::load_for_the_daemon(&home.0).unwrap();
            config.get("platforms.allowed_chat_ids").and_then(|entry| entry.node.as_array()).into_iter().flatten().filter_map(|row| row.as_str().map(str::to_string)).collect()
        };
        assert_eq!(listed().len(), 4, "the control: the allowed chats were not read");
        assert!(unpair(&home.0, "discord", None, false).is_err(), "an ordinary Unpair all on a damaged record reset it");
        assert_eq!(listed().len(), 4, "an ordinary Unpair all on a damaged record removed allowed chats");
        let backed_up = config_for_backup(&home.0).expect("a damaged pairing record refused the backup's configuration");
        assert!(!backed_up.contains("dm:41") && !backed_up.contains("\"555\"") && backed_up.contains("77:88") && backed_up.contains("-100245"), "a backup taken over a damaged record kept a private chat pairing may have added, or dropped a group: {backed_up}");
        unpair(&home.0, "discord", None, true).expect("a reset of a damaged record was refused");
        assert_eq!(listed(), vec!["77:88".to_string(), "555".to_string(), "-100245".to_string()], "a reset removed more than its own platform's private chats");
        assert!(home.0.join(format!("{FILE}{DAMAGED}")).exists(), "the damaged record was not set aside");
        assert!(read(&home.0).is_ok_and(|book| book.owners.is_empty()), "the record after a reset is not a fresh one");
    }

    #[test]
    fn ordinary_pairing_words_reach_the_agent_even_while_a_code_waits() {
        let home = Home::new();
        for platform in [Platform::Discord, Platform::Slack] {
            begin(&home.0, platform.as_str()).unwrap();
            for text in ["pair these two files", "/pair short", "pair bad!code", "hello"] {
                assert!(receive(&home.0, platform, "dm:55", Some("owner"), text, false).is_none(), "swallowed ordinary message: {text}");
            }
        }
        let mut book = read(&home.0).unwrap();
        book.pending.push(Pending { platform:"telegram".into(), code_hash: crate::events::log::sha256_hex(b"unused"), made:now().unwrap(), add_another:false });
        save(&home.0, &book).unwrap();
        assert!(receive(&home.0, Platform::Telegram, "55", Some("55"), "/start x", false).is_none());
    }

    #[test]
    fn backup_drops_only_pairing_added_chat_ids_and_record_reads_refuse_links() {
        let home = Home::new();
        let code = begin(&home.0, "discord").unwrap()["code"].as_str().unwrap().to_string();
        receive(&home.0, Platform::Discord, "dm:55", Some("owner"), &format!("pair {code}"), false).unwrap().unwrap();
        let original = std::fs::read_to_string(home.0.join("config.toml")).unwrap();
        let backup = config_for_backup(&home.0).unwrap();
        assert!(backup.contains("existing") && !backup.contains("dm:55"));
        assert!(original.contains("dm:55"));
        let held = home.0.join("held-book");
        std::fs::rename(path(&home.0), &held).unwrap();
        std::os::unix::fs::symlink(&held, path(&home.0)).unwrap();
        assert!(status(&home.0, "discord").is_err(), "pairing read followed a link");
        assert!(!sender_permitted(&home.0, Platform::Discord, &["dm:55".into()], &[], "dm:55", Some("owner")));
        std::fs::remove_file(path(&home.0)).unwrap();
        std::fs::write(path(&home.0), "broken").unwrap();
        assert!(status(&home.0, "discord").unwrap_err().contains("Settings"));
        unpair(&home.0, "discord", None, true).unwrap();
        assert!(status(&home.0, "discord").unwrap()["owners"].as_array().unwrap().is_empty());
        assert!(!std::fs::read_to_string(home.0.join("config.toml")).unwrap().contains("dm:55"));
    }

    #[test]
    fn the_pairing_record_contains_only_a_hash_of_the_code() {
        let measured = std::time::Instant::now();
        let home = Home::new();
        let response = begin(&home.0, "discord").unwrap();
        let code = response["code"].as_str().unwrap();
        let raw = std::fs::read_to_string(path(&home.0)).unwrap();
        assert!(
            !raw.contains(code),
            "the operator's pairing code was kept on disk"
        );
        let stored: Value = serde_json::from_str(&raw).unwrap();
        let pending = &stored["pending"][0];
        assert_eq!(
            pending["code_hash"],
            crate::events::log::sha256_hex(code.as_bytes())
        );
        assert!(pending.get("code").is_none());
        eprintln!(
            "Hash-only pairing storage measured in {:?}",
            measured.elapsed()
        );
    }

    #[test]
    fn chat_pairing_is_private_and_stays_on_this_machine() {
        use std::os::unix::fs::PermissionsExt;
        let home = Home::new();
        begin(&home.0, "discord").unwrap();
        assert_eq!(
            std::fs::metadata(path(&home.0))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert!(crate::backup::stays_on_this_machine(std::path::Path::new(
            FILE
        )));
    }
}

#[cfg(test)]
mod pairing_boundaries {
    use super::*;

    fn receive(home: &Path, platform: Platform, conversation: &str, sender: Option<&str>, text: &str, forwarded: bool) -> Option<Result<String, String>> {
        super::receive_with_account(home, platform, conversation, sender, text, forwarded, || Ok(json!({"username":"operator","display_name":"River Vale"})))
    }

    #[test]
    fn an_exposed_code_is_void_and_pairing_words_without_a_pending_code_are_silent() {
        let home = crate::storage::scratch::root().join(format!("pairing-exposure-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[platforms.discord]\ntoken='test-bot'\n").unwrap();
        assert!(receive(&home, Platform::Discord, "dm:one", Some("one"), "pair unknown", false).is_none());
        assert!(receive(&home, Platform::Discord, "dm:one", Some("one"), &format!("pair {}", "a".repeat(43)), false).is_none());
        let code = begin(&home, "discord").unwrap()["code"].as_str().unwrap().to_string();
        assert!(receive(&home, Platform::Discord, "guild:room", Some("one"), &format!("pair {code}"), false).is_some_and(|result| result.is_ok_and(|said| said.is_empty())));
        assert!(!waiting(&home, Platform::Discord), "a code exposed in a group remained usable");
        assert!(receive(&home, Platform::Discord, "dm:one", Some("one"), &format!("pair {code}"), false).is_none());
        std::fs::remove_dir_all(home).unwrap();
    }
    #[test]
    fn pairing_replaces_the_previous_platform_owner_and_its_added_chat() {
        let home = crate::storage::scratch::root().join(format!("pairing-replacement-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[platforms.discord]\ntoken='test-bot'\n").unwrap();
        for who in ["one", "two"] {
            let code = begin(&home, "discord").unwrap()["code"].as_str().unwrap().to_string();
            assert!(receive(&home, Platform::Discord, &format!("dm:{who}"), Some(who), &format!("pair {code}"), false).unwrap().is_ok());
        }
        let book = read(&home).unwrap();
        assert_eq!(book.owners.len(), 1);
        let config = std::fs::read_to_string(home.join("config.toml")).unwrap();
        assert!(!config.contains("dm:one"), "replacement left the former account allowed");
        assert!(config.contains("dm:two"));
        std::fs::remove_dir_all(home).unwrap();
    }
    #[test]
    fn account_status_unpair_and_positive_session_proof_follow_the_current_owner() {
        let home = crate::storage::scratch::root().join(format!("paired-session-proof-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(home.join("sessions/session")).unwrap();
        std::fs::write(home.join("config.toml"), "[platforms.discord]\ntoken='test-bot'\n").unwrap();
        let layout = Layout::at(&home);
        mark_session(&layout, "session").unwrap();
        assert!(!paired_session(&layout, "session"));
        let code = begin(&home, "discord").unwrap()["code"].as_str().unwrap().to_string();
        receive(&home, Platform::Discord, "dm:one", Some("one"), &format!("pair {code}"), false).unwrap().unwrap();
        assert!(!paired_session(&layout, "session"), "absence of a restriction became owner proof");
        {
            let _scope = owner_scope(&home, Platform::Discord, "dm:one", Some("other"));
            mark_session(&layout, "session").unwrap();
        }
        assert!(!paired_session(&layout, "session"));
        {
            let _scope = owner_scope(&home, Platform::Discord, "dm:one", Some("one"));
            mark_session(&layout, "session").unwrap();
        }
        assert!(paired_session(&layout, "session"));
        assert!(!resume_is_same_owner(&layout, "session"), "an unpaired message reused owner proof");
        {
            let _scope = owner_scope(&home, Platform::Discord, "dm:one", Some("one"));
            assert!(resume_is_same_owner(&layout, "session"));
        }
        let status = status(&home, "discord").unwrap();
        assert_eq!(status["owners"][0]["username"], "operator");
        assert_eq!(status["owners"][0]["display_name"], "River Vale");
        assert!(std::fs::read_to_string(home.join("agents/_own_agent").join(crate::agents::notices::NOTICES_FILE)).unwrap().contains("River Vale"));
        assert!(unpair(&home, "discord", Some("dm:one"), false).unwrap()["owners"].as_array().unwrap().is_empty());
        assert!(!paired_session(&layout, "session"), "unpair left a session able to save memory");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn only_the_paired_owners_own_unforwarded_words_are_the_operators_and_each_message_is_checked() {
        let home = crate::storage::scratch::root().join(format!("paired-owner-said-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(home.join("sessions/session")).unwrap();
        std::fs::create_dir_all(home.join("sessions/unmarked")).unwrap();
        std::fs::write(home.join("config.toml"), "[platforms.discord]\ntoken='test-bot'\n").unwrap();
        let layout = Layout::at(&home);
        let code = begin(&home, "discord").unwrap()["code"].as_str().unwrap().to_string();
        receive(&home, Platform::Discord, "dm:one", Some("one"), &format!("pair {code}"), false).unwrap().unwrap();
        {
            let _scope = owner_scope(&home, Platform::Discord, "dm:one", Some("one"));
            mark_session(&layout, "session").unwrap();
        }
        let said = "leave a note for the build lead";
        assert_eq!(the_paired_owner_sent(&layout, "session", said), None, "a message with no owner proof of its own borrowed the session's");
        {
            let _scope = owner_scope(&home, Platform::Discord, "dm:one", Some("other"));
            assert_eq!(the_paired_owner_sent(&layout, "session", said), None, "another sender in the owner's conversation was taken for the owner");
        }
        {
            let _scope = owner_scope(&home, Platform::Discord, "dm:one", Some("one"));
            assert_eq!(the_paired_owner_sent(&layout, "session", said), Some(Platform::Discord), "the control failed: the paired owner's own words are not the operator's");
            let fenced = crate::security::injection::fence(crate::security::injection::Origin::Platform, said);
            assert_eq!(the_paired_owner_sent(&layout, "session", &fenced), None, "text the owner forwarded is taken as the owner's own words");
            assert_eq!(the_paired_owner_sent(&layout, "unmarked", said), None, "a session never marked for the owner took the owner's proof");
            assert!(unpair(&home, "discord", Some("dm:one"), false).unwrap()["owners"].as_array().unwrap().is_empty());
            assert_eq!(the_paired_owner_sent(&layout, "session", said), None, "a message checked after unpairing is still the operator's");
        }
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_sub_agent_of_the_paired_chat_carries_its_proof_and_unpairing_takes_it_from_both() {
        let home = crate::storage::scratch::root().join(format!("paired-child-proof-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(home.join("project")).unwrap();
        std::fs::write(home.join("config.toml"), "[platforms.discord]\ntoken='test-bot'\n").unwrap();
        let layout = Layout::at(&home);
        let project = home.join("project").display().to_string();
        let code = begin(&home, "discord").unwrap()["code"].as_str().unwrap().to_string();
        receive(&home, Platform::Discord, "dm:one", Some("one"), &format!("pair {code}"), false).unwrap().unwrap();
        let start = |owner: Option<&str>| {
            let parent = crate::session::live::LiveSession::start(&layout, Default::default(), 4096, &project, "test/model", Default::default(), None, None, None, None).unwrap();
            crate::agents::origin::hold(&layout, parent.id()).unwrap();
            {
                let _scope = owner_scope(&home, Platform::Discord, "dm:one", owner);
                mark_session(&layout, parent.id()).unwrap();
            }
            let child = crate::session::live::LiveSession::start_child(&layout, Default::default(), 4096, &project, "test/model", parent.id(), &crate::session::subagent::SpawnParams::new("save the preference"), Default::default(), None).unwrap();
            crate::agents::origin::carry_the_shelf_marker(&layout, parent.id(), child.id()).unwrap();
            crate::agents::origin::hold(&layout, child.id()).unwrap();
            child.id().to_string()
        };
        let save = |session: &str, topic: &str| crate::memory::tool::run(&layout, &project, session, None, json!({"action":"write","partition":"shared","topic":topic,"description":"Answer preference","type":"feedback","content":"Use short answers."}).as_object().unwrap());
        let owners_child = start(Some("one"));
        let strangers_child = start(Some("other"));
        let paired = (paired_session(&layout, &owners_child), save(&owners_child, "owners-child"));
        let stranger = (paired_session(&layout, &strangers_child), save(&strangers_child, "strangers-child"));
        let damaged = crate::session::live::LiveSession::start(&layout, Default::default(), 4096, &project, "test/model", Default::default(), None, None, None, None).unwrap();
        std::fs::create_dir_all(layout.session(damaged.id()).join("paired_owner")).unwrap();
        let damaged_child = crate::session::live::LiveSession::start_child(&layout, Default::default(), 4096, &project, "test/model", damaged.id(), &crate::session::subagent::SpawnParams::new("save the preference"), Default::default(), None).unwrap();
        let withheld = crate::agents::origin::carry_the_shelf_marker(&layout, damaged.id(), damaged_child.id());
        crate::agents::origin::hold(&layout, damaged_child.id()).unwrap();
        let unreadable = (withheld.clone(), paired_session(&layout, damaged_child.id()), save(damaged_child.id(), "unreadable-proof"));
        unpair(&home, "discord", Some("dm:one"), false).unwrap();
        let unpaired = (paired_session(&layout, &owners_child), save(&owners_child, "after-unpair"));
        eprintln!("child of the paired owner: proof {} save {:?}; child of a stranger's message: proof {} save {:?}; after unpair: proof {} save {:?}", paired.0, paired.1.as_ref().map(|_| "saved"), stranger.0, stranger.1.as_ref().map(|_| "saved"), unpaired.0, unpaired.1.as_ref().map(|_| "saved"));
        eprintln!("unreadable parent proof: carried {:?}, child proof {}, child save {:?}", unreadable.0, unreadable.1, unreadable.2.as_ref().map(|_| "saved"));
        let damaged_folder = layout.session(damaged.id()).display().to_string();
        std::fs::remove_dir_all(&home).unwrap();
        assert!(unreadable.0.as_ref().is_ok_and(|said| said.as_deref().is_some_and(|said| said.contains(&damaged_folder) && said.contains("pair the chat again from Settings"))), "an unreadable parent proof refused the sub-agent or did not say what to repair: {:?}", unreadable.0);
        assert!(!unreadable.1 && unreadable.2.is_err(), "a sub-agent whose parent proof could not be read got the paired owner's power");
        assert!(paired.0 && paired.1.is_ok(), "a sub-agent of the paired owner's chat could not save memory: {:?}", paired.1);
        assert!(!stranger.0 && stranger.1.is_err(), "the control failed: a sub-agent of an unproven message saved memory");
        assert!(!unpaired.0 && unpaired.1.as_ref().is_err_and(|why| why == crate::agents::connector::SHARED_MEMORY_WITHHELD), "unpairing left the sub-agent able to save memory: {:?}", unpaired.1);
    }

    #[test]
    fn an_install_paired_before_the_upgrade_is_told_once_that_its_chat_now_approves() {
        let notices = |home: &Path| std::fs::read_to_string(home.join("agents").join(super::super::platforms::THE_OWN_AGENT).join(crate::agents::notices::NOTICES_FILE)).unwrap_or_default().matches(APPROVALS_NOW_IN_THE_PAIRED_CHAT).count();
        let mut rows = Vec::new();
        for (setting, owner) in [("", true), ("", false), ("[platforms]\nowner_chat_approvals = true\n", true), ("[platforms]\nowner_chat_approvals = false\n", true), ("[platforms]\nallow_permission_prompts = true\n", true)] {
            let home = crate::storage::scratch::root().join(format!("approvals-upgrade-notice-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&home).unwrap();
            std::fs::write(home.join("config.toml"), setting).unwrap();
            let owners = if owner { json!([{"platform":"telegram","conversation":"42","sender":"42","username":"","display_name":"River Vale","added_chat":true}]) } else { json!([]) };
            crate::storage::atomic::write_replace(&path(&home), json!({"notice":null,"pending":[],"owners":owners}).to_string().as_bytes(), crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private).unwrap();
            tell_of_owner_chat_approvals(&home).unwrap();
            let first = notices(&home);
            tell_of_owner_chat_approvals(&home).unwrap();
            rows.push((setting, owner, first, notices(&home)));
            std::fs::remove_dir_all(&home).unwrap();
        }
        eprintln!("upgrade notice rows (setting, owner, after first start, after second start): {rows:?}");
        assert_eq!(rows.iter().map(|row| (row.2, row.3)).collect::<Vec<_>>(), vec![(1, 1), (0, 0), (0, 0), (0, 0), (0, 0)], "{rows:?}");
    }

    #[test]
    fn adding_another_account_is_explicit_and_unpair_keeps_manually_listed_chats() {
        let home = crate::storage::scratch::root().join(format!("pairing-add-account-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[platforms]\nallowed_chat_ids=['dm:manual']\n[platforms.discord]\ntoken='test-bot'\n").unwrap();
        for who in ["manual", "additional"] {
            let code = begin_options(&home, "discord", true).unwrap()["code"].as_str().unwrap().to_string();
            receive(&home, Platform::Discord, &format!("dm:{who}"), Some(who), &format!("pair {code}"), false).unwrap().unwrap();
        }
        assert_eq!(status(&home, "discord").unwrap()["owners"].as_array().unwrap().len(), 2);
        unpair(&home, "discord", None, false).unwrap();
        let config = std::fs::read_to_string(home.join("config.toml")).unwrap();
        assert!(config.contains("dm:manual") && !config.contains("dm:additional"));
        for kind in ["platform.pair.status", "platform.unpair"] {
            let request = super::super::protocol::ClientMessage::parse(&json!({"type":kind,"platform":"discord"}).to_string()).unwrap();
            assert_eq!(super::super::levels::level_needed(&request), super::super::levels::Level::Admin);
        }
        assert!(super::super::protocol::ClientMessage::parse(&json!({"type":"platform.unpair","platform":"discord","conversation":false}).to_string()).is_err());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn forwarded_platform_text_and_a_group_link_void_their_live_codes() {
        let home = crate::storage::scratch::root().join(format!("pairing-forwarded-proof-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[platforms.discord]\ntoken='test-bot'\n").unwrap();
        let code = begin(&home, "discord").unwrap()["code"].as_str().unwrap().to_string();
        let mut book = read(&home).unwrap();
        book.pending[0].platform = "telegram".into();
        save(&home, &book).unwrap();
        let update = crate::agents::telegram::updates_from(&json!({"ok":true,"result":[{"update_id":1,"message":{"chat":{"id":42},"from":{"id":42},"text":format!("/start {code}"),"forward_origin":{"type":"user","sender_user":{"id":7}}}}]})).unwrap().remove(0);
        assert!(update.forwarded);
        let refused = receive(&home, Platform::Telegram, &update.chat_id, update.from.as_deref(), &update.text, update.forwarded).unwrap().unwrap_err();
        assert!(refused.contains("now void"), "{refused}");
        assert!(!waiting(&home, Platform::Telegram));
        let code = begin(&home, "discord").unwrap()["code"].as_str().unwrap().to_string();
        assert!(receive(&home, Platform::Discord, "guild:room", Some("one"), &format!("https://t.me/known_bot?start={code}"), false).unwrap().unwrap().is_empty());
        assert!(!waiting(&home, Platform::Discord));
        std::fs::remove_dir_all(home).unwrap();
    }

}
