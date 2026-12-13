use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::agents::discord;
use crate::agents::slack;
use crate::agents::telegram::{self, Api};
use crate::agents::{connector, platform, wake};
use crate::storage::Layout;
use crate::storage::perms::Policy;

use super::log::DaemonLog;
use super::webhook;

const POLL_TIMEOUT_SEC: u64 = telegram::DEFAULT_POLL_TIMEOUT_SEC;

const BACKOFF: std::time::Duration = std::time::Duration::from_secs(15);

type RunningConnectors = std::sync::Mutex<Vec<(std::path::PathBuf, String, String, std::sync::Weak<AtomicBool>)>>;

static RUNNING: std::sync::OnceLock<RunningConnectors> = std::sync::OnceLock::new();

fn connection_fingerprint(config: Option<&crate::config::Config>, platform: &str) -> String {
    let fields: Vec<String> = ["token", "app_token", "api_base_url", "mode"].iter().map(|field| configured(config, &format!("platforms.{platform}.{field}")).unwrap_or_default()).collect();
    crate::events::log::sha256_hex(serde_json::to_string(&fields).unwrap_or_default().as_bytes())
}

pub(super) fn running(home: &std::path::Path, platform: &str) -> bool {
    let Ok(config) = crate::config::load_for_the_daemon(home) else { return false };
    let fingerprint = connection_fingerprint(Some(&config), platform);
    RUNNING.get_or_init(Default::default).lock().unwrap_or_else(|why| why.into_inner()).iter().any(|(root, name, held, stopped)| root == home && name == platform && *held == fingerprint && stopped.upgrade().is_some_and(|stop| !stop.load(Ordering::SeqCst)))
}

pub struct Connectors {
    stop: Arc<AtomicBool>,
    webhook: Option<super::webhook::Receiver>,
}

impl Connectors {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(receiver) = &self.webhook {
            receiver.stop();
        }
    }
}

impl Drop for Connectors {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone)]
pub struct Channel {
    pub agent: String,
    pub declared_identity: String,
    pub api_base_url: String,
    pub token: String,
    pub allowed_chat_ids: Vec<String>,
    pub allowed_user_ids: Vec<String>,
    pub transport: connector::Transport,
}

pub const DELIVERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

fn configured(cfg: Option<&crate::config::Config>, key: &str) -> Option<String> {
    cfg.and_then(|c| c.get(key))
        .and_then(|entry| entry.node.as_str())
        .map(str::to_string)
        .filter(|value| !value.trim().is_empty())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Undelivered {
    NoToken(String),
    Here(String),
    There(String),
}

impl std::fmt::Display for Undelivered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Undelivered::NoToken(said) | Undelivered::Here(said) | Undelivered::There(said) => {
                f.write_str(said)
            }
        }
    }
}

fn turned_down(platform: connector::Platform, said: &str) -> bool {
    let name = super::deploy::label(platform);
    match said.strip_prefix(&format!("{name} returned ")) {
        Some(status) => status.starts_with('4') && !status.starts_with("429"),
        None => said
            .strip_prefix(&format!("{name} refused "))
            .is_some_and(|answer| !answer.contains("ratelimited")),
    }
}

pub fn nothing_arrived(platform: connector::Platform, undelivered: &Undelivered) -> bool {
    match undelivered {
        Undelivered::NoToken(_) | Undelivered::Here(_) => true,
        Undelivered::There(said) => turned_down(platform, said),
    }
}

pub fn whose(platform: connector::Platform, undelivered: Undelivered) -> crate::refusal::Refusal {
    let said = match undelivered {
        Undelivered::NoToken(said) => return crate::refusal::Refusal::of_the_caller(said),
        Undelivered::Here(said) => return crate::refusal::Refusal::of_the_daemon(said),
        Undelivered::There(said) => said,
    };
    let name = super::deploy::label(platform);
    if !turned_down(platform, &said) {
        return crate::refusal::Refusal::of_the_counterparty(name, said);
    }
    crate::refusal::Refusal::of_the_caller(format!(
        "{said}. That is {name}'s answer about the token in `platforms.{}.token` or \
         the destination given; check both.",
        platform.as_str()
    ))
}

fn no_token(platform: connector::Platform) -> String {
    format!(
        "no `[platforms.{}] token` is configured, so a result cannot be sent \
         there. A bot token is a credential: set it in the dashboard's settings, \
         on the Configurations tab under Platforms, which writes it to this \
         home's secrets file at 0600.",
        platform.as_str()
    )
}

pub fn deliver_to(
    platform: connector::Platform,
    cfg: Option<&crate::config::Config>,
    destination: &str,
    body: &str,
) -> Result<usize, Undelivered> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| {
            Undelivered::Here(format!("no async runtime to send over {}: {err}", platform.as_str()))
        })?;
    let key = |field: &str| format!("platforms.{}.{field}", platform.as_str());
    let token = configured(cfg, &key("token"))
        .ok_or_else(|| Undelivered::NoToken(no_token(platform)))?;

    match platform {
        connector::Platform::Telegram => {
            let base = configured(cfg, &key("api_base_url"))
                .unwrap_or_else(|| telegram::DEFAULT_API_BASE.to_string());
            let api = telegram::Api::new(&base, &token, DELIVERY_TIMEOUT).map_err(Undelivered::Here)?;
            runtime.block_on(api.send(destination, body)).map_err(Undelivered::There)
        }
        connector::Platform::Discord => {
            let base = configured(cfg, &key("api_base_url"))
                .unwrap_or_else(|| discord::DEFAULT_API_BASE.to_string());
            let api = discord::Api::new(&base, &token, DELIVERY_TIMEOUT).map_err(Undelivered::Here)?;
            runtime.block_on(api.send(destination, body)).map_err(Undelivered::There)
        }
        connector::Platform::Slack => {
            let base = configured(cfg, &key("api_base_url"))
                .unwrap_or_else(|| slack::DEFAULT_API_BASE.to_string());
            let app_token = configured(cfg, &key("app_token")).unwrap_or_default();
            let api = slack::Api::new(&base, &token, &app_token, DELIVERY_TIMEOUT).map_err(Undelivered::Here)?;
            runtime.block_on(api.send(destination, body)).map_err(Undelivered::There)
        }
    }
}

pub fn channels(
    layout: &Layout,
    cfg: Option<&crate::config::Config>,
    log: &DaemonLog,
) -> (Vec<Channel>, platform::Router) {
    let token = cfg
        .and_then(|c| c.get("platforms.telegram.token"))
        .and_then(|entry| entry.node.as_str())
        .map(str::to_string);
    let api_base_url = cfg
        .and_then(|c| c.get("platforms.telegram.api_base_url"))
        .and_then(|entry| entry.node.as_str())
        .unwrap_or(telegram::DEFAULT_API_BASE)
        .to_string();
    let allowed_user_ids: Vec<String> = cfg.and_then(|c| c.get("platforms.allowed_user_ids"))
        .and_then(|entry| entry.node.as_array())
        .map(|values| values.iter().filter_map(|value| value.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let allowed_chat_ids: Vec<String> = cfg
        .and_then(|c| c.get("platforms.allowed_chat_ids"))
        .and_then(|entry| entry.node.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mode = cfg
        .and_then(|c| c.get("platforms.telegram.mode"))
        .and_then(|entry| entry.node.as_str())
        .map(str::to_string);

    let mut found = Vec::new();
    let mut router = platform::Router::new();
    let answering = who_answers(layout, cfg, "telegram");
    if answering.is_empty() && token.as_deref().is_some_and(|held| !held.trim().is_empty()) && !delivers_reminders(cfg, "telegram") {
        log.error(&nobody_answers("Telegram", cfg));
    }
    for (agent, declared) in answering {
        let declared = declared.as_str();
        let registered = match declared.is_empty() {
            true => router.register(declared, &agent.name),
            false => router.register_agent(&agent.name, &agent.platforms),
        };
        if let Err(taken) = registered {
            log.error(&format!(
                "`{}` is not connected: {taken} Give `{}` its own bot, or remove the \
                 [platforms] entry from one of the two manifests.",
                shown(&agent.name), shown(&agent.name)
            ));
            continue;
        }
        let Some(token) = token.clone() else {
            log.error(&format!(
                "`{}` declares Telegram identity {declared} and no `[platforms.telegram] token` \
                 is configured, so its channel is not connected.",
                shown(&agent.name)
            ));
            continue;
        };
        if let Some(refusal) = connector::activation_warning(&allowed_chat_ids).filter(|_| !super::platform_pairing::waiting(layout.root(), connector::Platform::Telegram)) {
            log.error(&format!("`{}` is not connected to Telegram. {refusal}", shown(&agent.name)));
            continue;
        }
        if allowed_user_ids.is_empty() {
            log.write(&format!("Agent `{}` on Telegram: {}", shown(&agent.name), connector::PERSON_ALLOWLIST_WARNING));
        }
        let transport =
            match connector::transport_for(connector::Platform::Telegram, mode.as_deref()) {
                Ok(transport) => transport,
                Err(detail) => {
                    log.error(&format!("`{}` is not connected: {detail}", shown(&agent.name)));
                    continue;
                }
            };
        log.write(&format!(
            "{}: telegram receives by {}",
            shown(&agent.name),
            transport.as_str()
        ));
        found.push(Channel {
            agent: agent.name.clone(),
            declared_identity: declared.to_string(),
            api_base_url: api_base_url.clone(),
            token,
            allowed_chat_ids: allowed_chat_ids.clone(),
            allowed_user_ids: allowed_user_ids.clone(),
            transport,
        });
    }
    (found, router)
}

fn installed(layout: &Layout) -> Vec<crate::agents::identity::Agent> {
    crate::agents::identity::installed(layout)
}

pub fn answers_messages(cfg: Option<&crate::config::Config>) -> Option<String> {
    cfg?.get("agent_runtime.answers_messages")?.node.as_str().map(str::trim).filter(|name| !name.is_empty()).map(str::to_string)
}

pub fn delivers_reminders(cfg: Option<&crate::config::Config>, platform: &str) -> bool {
    cfg.and_then(|config| config.get(crate::config::validate::REMINDER_DELIVERY))
        .and_then(|entry| entry.node.as_str())
        .is_some_and(|named| named.trim().eq_ignore_ascii_case(platform))
}

pub fn nobody_answers(platform: &str, cfg: Option<&crate::config::Config>) -> String {
    let named = match answers_messages(cfg) {
        None => "is unset".to_string(),
        Some(name) => format!("is `{name}`, which is not an installed agent"),
    };
    format!(
        "A {platform} token is configured, but no installed agent names this bot and `agent_runtime.answers_messages` {named}, so nothing is connected to it. Fix: `resolute agent assistant`, or `resolute config set agent_runtime.answers_messages <agent>`, then `resolute daemon restart`."
    )
}

pub fn tokens_nobody_answers(layout: &Layout, cfg: Option<&crate::config::Config>) -> Vec<String> {
    [("telegram", "Telegram", "platforms.telegram.token"), ("discord", "Discord", "platforms.discord.token"), ("slack", "Slack", "platforms.slack.token")]
        .into_iter()
        .filter(|(platform, _, key)| {
            cfg.and_then(|config| config.get(key)).and_then(|entry| entry.node.as_str()).is_some_and(|token| !token.trim().is_empty())
                && !delivers_reminders(cfg, platform)
                && who_answers(layout, cfg, platform).is_empty()
        })
        .map(|(_, named, _)| nobody_answers(named, cfg))
        .collect()
}

pub const THE_OWN_AGENT: &str = "_own_agent";

pub const THE_OWN_AGENT_UNNAMED: &str = "your agent";

pub const CHAT_DAILY_COST_LIMIT: &str = "platforms.chat_daily_cost_limit";

pub const CHAT_MONTHLY_COST_LIMIT: &str = "platforms.chat_monthly_cost_limit";

pub const CHAT_CAP_UNREADABLE: &str = "The chat spending cap cannot be read, because the configuration does not load, so chat answered by the install's own agent starts no turn until it loads. `resolute config check` names the line.";

pub const CHAT_HAS_NO_SPENDING_CAP: &str = "Chat has no spending cap: set `platforms.chat_daily_cost_limit` or `platforms.chat_monthly_cost_limit` (dollars) to stop the install's own agent answering chat once it has spent that much.";

pub fn the_chat_limits(cfg: Option<&crate::config::Config>) -> crate::agents::identity::Budget {
    let limit = |key: &str| cfg.and_then(|config| config.get(key)).and_then(|entry| entry.node.as_float().or_else(|| entry.node.as_integer().map(|whole| whole as f64)));
    crate::agents::identity::Budget { daily_cost_limit: limit(CHAT_DAILY_COST_LIMIT), monthly_cost_limit: limit(CHAT_MONTHLY_COST_LIMIT) }
}

pub fn chat_limits_unreadable(why: &str) -> String {
    format!(
        "The configuration does not load ({}), so the spending cap and wake rate of chat answered by the install's own agent cannot be read, and no chat turn is started until it loads. `resolute config check` names the line.",
        why.trim_end().trim_end_matches('.')
    )
}

pub fn chat_over_its_limit(period: crate::agents::access::Period) -> String {
    let key = match period {
        crate::agents::access::Period::Daily => CHAT_DAILY_COST_LIMIT,
        _ => CHAT_MONTHLY_COST_LIMIT,
    };
    format!(
        "Chat answered by the install's own agent reached its {} cost limit (`{key}`), so no more chat is answered until the period turns. The owner raises or clears `{key}` in Settings or config.toml.",
        period.as_str()
    )
}

pub fn the_own_agent_answers(cfg: Option<&crate::config::Config>) -> bool {
    !cfg.and_then(|config| config.get("agent_runtime.multi_agent")).and_then(|entry| entry.node.as_bool()).unwrap_or(false)
}

pub fn the_own_agents_name(cfg: Option<&crate::config::Config>) -> String {
    cfg.and_then(crate::daemon::settings::agent_name).unwrap_or_else(|| THE_OWN_AGENT_UNNAMED.to_string())
}

pub fn who_answers_chat(cfg: Option<&crate::config::Config>, layout: &Layout, platform: &str) -> String {
    if the_own_agent_answers(cfg) {
        return the_own_agents_name(cfg);
    }
    let mut names: Vec<String> = who_answers(layout, cfg, platform).into_iter().map(|(answerer, _)| answerer.name).collect();
    names.dedup();
    names.join(", ")
}

fn the_own_agents_folder(layout: &Layout, cfg: Option<&crate::config::Config>, log: &DaemonLog) -> bool {
    if !["telegram", "discord", "slack"].iter().any(|platform| configured(cfg, &format!("platforms.{platform}.token")).is_some()) {
        return true;
    }
    let folder = layout.agents().join(THE_OWN_AGENT);
    let made = std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700)
        .create(&folder)
        .and_then(|()| crate::storage::perms::tighten_directory(&layout.agents()))
        .and_then(|()| crate::storage::perms::tighten_directory(&folder));
    match made {
        Ok(()) => true,
        Err(err) => {
            let said = format!("{}: the folder that keeps what the install's own agent took from chat platforms could not be made ({err}), so no chat platform is connected. Check the permissions and free space on {}, then run `resolute daemon restart`.", folder.display(), layout.agents().display());
            log.error(&said);
            for platform in [connector::Platform::Telegram, connector::Platform::Discord, connector::Platform::Slack] {
                if configured(cfg, &format!("platforms.{}.token", platform.as_str())).is_some() {
                    health(layout, THE_OWN_AGENT, platform, &format!("down: {said}"), Policy::configured_for_operator());
                }
            }
            false
        }
    }
}

fn shown(agent: &str) -> String {
    match agent == THE_OWN_AGENT {
        true => "the install's own agent".to_string(),
        false => agent.to_string(),
    }
}

pub(crate) fn takes_messages(layout: &Layout, agent: &str) -> bool {
    match crate::agents::index::state_of(layout, agent) {
        Ok(state) => agent == THE_OWN_AGENT || connector::receives_messages(state),
        Err(_) => crate::agents::uninstall::require_no_uninstall(layout, agent).is_ok() && crate::agents::index::read_every_row(layout).is_err(),
    }
}

pub fn the_own_agent_answers_chat(layout: &Layout) -> bool {
    crate::agents::index::state_of(layout, THE_OWN_AGENT).is_ok_and(|state| state != crate::agents::lifecycle::State::Paused)
}

pub fn answer_chat(layout: &Layout, on: bool) -> Result<serde_json::Value, String> {
    crate::agents::index::set_the_own_agents_chat(layout, on, Policy::configured_for_operator())
        .map(|answers| serde_json::json!({ "answers_chat": answers }))
        .map_err(|why| format!("Whether the install's own agent answers chat was not changed: {why}. The agent index at {} needs repair; `resolute doctor` names it.", crate::agents::index::path(layout).display()))
}

pub const THE_OWN_AGENT_BY_WORD: &str = "own";

pub fn names_the_own_agent(cfg: Option<&crate::config::Config>, layout: &Layout, typed: &str) -> Result<bool, String> {
    if !the_own_agent_answers(cfg) {
        return Ok(false);
    }
    if typed == THE_OWN_AGENT_BY_WORD {
        return Ok(true);
    }
    let own = the_own_agents_name(cfg);
    if !typed.eq_ignore_ascii_case(&own) {
        return Ok(false);
    }
    match installed(layout).into_iter().find(|agent| agent.name.eq_ignore_ascii_case(typed)) {
        Some(agent) => Err(format!(
            "`{typed}` names both the install's own agent ({own}) and the installed agent `{}`, so nothing was changed. Type `{THE_OWN_AGENT_BY_WORD}` for the install's own agent; to reach the installed agent by its name, rename the own agent under Settings, General (`operator.agent_name`).",
            agent.name
        )),
        None => Ok(true),
    }
}

#[derive(Clone)]
struct Answerer {
    name: String,
    platforms: crate::agents::identity::Platforms,
}

fn who_answers(layout: &Layout, cfg: Option<&crate::config::Config>, platform: &str) -> Vec<(Answerer, String)> {
    if the_own_agent_answers(cfg) {
        let token = configured(cfg, &format!("platforms.{platform}.token"));
        return match token {
            Some(_) => vec![(Answerer { name: THE_OWN_AGENT.to_string(), platforms: Default::default() }, String::new())],
            None => Vec::new(),
        };
    }
    let agents = installed(layout);
    let mut declaring: Vec<_> = agents
        .iter()
        .filter_map(|agent| agent.platforms.identity(platform).map(|declared| (Answerer { name: agent.name.clone(), platforms: agent.platforms.clone() }, declared.to_string())))
        .collect();
    if let Some(agent) = answers_messages(cfg).and_then(|named| agents.into_iter().find(|agent| agent.name == named)) {
        declaring.push((Answerer { name: agent.name, platforms: agent.platforms }, String::new()));
    }
    declaring
}

pub fn start(
    layout: Layout,
    cfg: Option<crate::config::Config>,
    policy: Policy,
    log: Arc<DaemonLog>,
) -> Connectors {
    let stop = Arc::new(AtomicBool::new(false));
    if the_own_agent_answers(cfg.as_ref()) && !the_own_agents_folder(&layout, cfg.as_ref(), &log) {
        return Connectors { stop, webhook: None };
    }
    if !the_own_agent_answers(cfg.as_ref())
        && let Err(why) = crate::agents::index::forget_the_own_agents_health(&layout, policy)
    {
        log.error(&format!("The chat connection state the install's own agent left from before multi-agent was turned on could not be cleared: {why}. Doctor may show it as down until the agent index is repaired."));
    }
    let (channels, mut router) = channels(&layout, cfg.as_ref(), &log);
    let discord = discord_channels(&layout, cfg.as_ref(), &mut router, &log);
    let slack_channels = slack_channels(&layout, cfg.as_ref(), &mut router, &log);
    if channels.is_empty() && discord.is_empty() && slack_channels.is_empty() {
        log.write("no platform channels configured");
        return Connectors {
            stop,
            webhook: None,
        };
    }
    {
        let mut live = RUNNING.get_or_init(Default::default).lock().unwrap_or_else(|why| why.into_inner());
        live.retain(|(_, _, _, stop)| stop.upgrade().is_some_and(|stop| !stop.load(Ordering::SeqCst)));
        for (name, exists) in [("telegram", !channels.is_empty()), ("discord", !discord.is_empty()), ("slack", !slack_channels.is_empty())] {
            if exists { live.push((layout.root().to_path_buf(), name.into(), connection_fingerprint(cfg.as_ref(), name), Arc::downgrade(&stop))); }
        }
    }
    let platform_policy = connector::PlatformPolicy::from_config(cfg.as_ref());
    if let Err(why) = super::platform_pairing::tell_of_owner_chat_approvals(layout.root()) {
        log.error(&format!("The notice that a paired chat can now approve actions could not be filed: {why}"));
    }

    let (webhooks, polling): (Vec<Channel>, Vec<Channel>) = channels
        .into_iter()
        .partition(|channel| channel.transport == connector::Transport::Webhook);

    for channel in polling {
        let flag = stop.clone();
        let layout = layout.clone();
        let thread_log = log.clone();
        let router = router.clone();
        let name = format!("telegram-{}", shown(&channel.agent));
        let spawned = std::thread::Builder::new()
            .name(name.clone())
            .spawn(move || {
                kept_running(&format!("the telegram connector for `{}`", shown(&channel.agent)), &flag, &thread_log, LinkPace::here().restart_rest, A_RUN_THIS_LONG_WAS_HEALTHY, || {
                    poll_loop(channel.clone(), layout.clone(), policy, platform_policy, router.clone(), Arc::clone(&thread_log), Arc::clone(&flag));
                    true
                })
            });
        if let Err(err) = spawned {
            log.error(&format!("{name} did not start: {err}"));
        }
    }

    for channel in discord {
        let flag = stop.clone();
        let layout = layout.clone();
        let thread_log = log.clone();
        let router = router.clone();
        let name = format!("discord-{}", shown(&channel.agent));
        let spawned = std::thread::Builder::new()
            .name(name.clone())
            .spawn(move || {
                kept_running(&format!("the discord connector for `{}`", shown(&channel.agent)), &flag, &thread_log, LinkPace::here().restart_rest, A_RUN_THIS_LONG_WAS_HEALTHY, || {
                    gateway_loop(channel.clone(), layout.clone(), policy, platform_policy, router.clone(), Arc::clone(&thread_log), Arc::clone(&flag));
                    true
                })
            });
        if let Err(err) = spawned {
            log.error(&format!("{name} did not start: {err}"));
        }
    }

    for channel in slack_channels {
        let flag = stop.clone();
        let layout = layout.clone();
        let thread_log = log.clone();
        let router = router.clone();
        let name = format!("slack-{}", shown(&channel.agent));
        let spawned = std::thread::Builder::new()
            .name(name.clone())
            .spawn(move || {
                kept_running(&format!("the slack connector for `{}`", shown(&channel.agent)), &flag, &thread_log, LinkPace::here().restart_rest, A_RUN_THIS_LONG_WAS_HEALTHY, || {
                    socket_loop(channel.clone(), layout.clone(), policy, platform_policy, router.clone(), Arc::clone(&thread_log), Arc::clone(&flag))
                })
            });
        if let Err(err) = spawned {
            log.error(&format!("{name} did not start: {err}"));
        }
    }

    let webhook = if webhooks.is_empty() {
        None
    } else {
        start_webhooks(
            webhooks,
            cfg.as_ref(),
            &layout,
            policy,
            platform_policy,
            &router,
            &log,
            &stop,
        )
    };

    Connectors { stop, webhook }
}

#[allow(clippy::too_many_arguments)]
fn start_webhooks(
    channels: Vec<Channel>,
    cfg: Option<&crate::config::Config>,
    layout: &Layout,
    policy: Policy,
    platform_policy: connector::PlatformPolicy,
    router: &platform::Router,
    log: &Arc<DaemonLog>,
    stop: &Arc<AtomicBool>,
) -> Option<super::webhook::Receiver> {
    let settings = match webhook::Settings::from_config(cfg, layout) {
        Ok(settings) => settings,
        Err(detail) => {
            for channel in &channels {
                log.error(&format!("`{}` is not connected: {detail}", shown(&channel.agent)));
                health(
                    layout,
                    &channel.agent,
                    connector::Platform::Telegram,
                    &format!("down: {}. Then restart the daemon with `resolute daemon restart`.", detail.trim_end_matches('.')),
                    policy,
                );
            }
            return None;
        }
    };
    if !settings.operator_set_secret {
        log.write(&format!(
            "telegram webhook: no `webhook_secret` is configured, so one was generated and \
             stored at {}",
            webhook::secret_path(layout).display()
        ));
    }

    let mut routes = Vec::new();
    for channel in channels {
        let url = match settings.url_for(&channel.agent) {
            Ok(url) => url,
            Err(detail) => {
                log.error(&format!("`{}` is not connected: {detail}", shown(&channel.agent)));
                health(
                    layout,
                    &channel.agent,
                    connector::Platform::Telegram,
                    &format!("down: {}. Then restart the daemon with `resolute daemon restart`.", detail.trim_end_matches('.')),
                    policy,
                );
                continue;
            }
        };
        let path = webhook::path_for(&channel.agent, &settings.secret);
        let (sender, updates) = std::sync::mpsc::channel();
        let name = format!("telegram-webhook-{}", shown(&channel.agent));
        let agent = channel.agent.clone();
        let secret = settings.secret.clone();
        let flag = stop.clone();
        let thread_layout = layout.clone();
        let thread_log = log.clone();
        let thread_router = router.clone();
        let spawned = std::thread::Builder::new()
            .name(name.clone())
            .spawn(move || {
                webhook_loop(
                    channel,
                    url,
                    secret,
                    updates,
                    thread_layout,
                    policy,
                    platform_policy,
                    thread_router,
                    thread_log,
                    flag,
                )
            });
        if let Err(err) = spawned {
            log.error(&format!("{name} did not start: {err}"));
            continue;
        }
        routes.push(super::webhook::Route {
            agent,
            path,
            updates: sender,
        });
    }
    if routes.is_empty() {
        return None;
    }

    match super::webhook::serve(&settings, routes, layout.clone(), log.clone()) {
        Ok(receiver) => {
            log.write(&format!(
                "telegram webhook: listening on {}",
                receiver.local_addr
            ));
            Some(receiver)
        }
        Err(detail) => {
            log.error(&detail);
            None
        }
    }
}

const LONGEST_BACKOFF: std::time::Duration = std::time::Duration::from_secs(15 * 60);

struct Outage {
    platform: connector::Platform,
    agent: String,
    failures: u32,
    said: Option<String>,
}

impl Outage {
    fn watching(platform: connector::Platform, agent: &str) -> Outage {
        Outage { platform, agent: agent.to_string(), failures: 0, said: None }
    }

    fn could_not_reach(&mut self, err: &str, layout: &Layout, policy: Policy, log: &DaemonLog) -> std::time::Duration {
        self.failures += 1;
        let down = down_because(self.platform, err);
        if self.said.as_deref() != Some(down.as_str()) {
            log.error(&format!(
                "{} connector for `{}` is down: {err}. It tries again after growing waits, up to {} minutes, \
                 and says nothing more here until the reason changes or it connects.",
                self.platform.as_str(),
                shown(&self.agent),
                LONGEST_BACKOFF.as_secs() / 60
            ));
            health(layout, &self.agent, self.platform, &down, policy);
            self.said = Some(down);
        }
        BACKOFF
            .saturating_mul(1u32 << (self.failures - 1).min(10))
            .min(LONGEST_BACKOFF)
    }

    fn recovered(&mut self, layout: &Layout, policy: Policy, log: &DaemonLog, connected: &str) -> bool {
        let was_down = self.said.take().is_some();
        if was_down {
            log.write(&format!(
                "{} connector for `{}` is connected again after {} failed attempt(s)",
                self.platform.as_str(),
                shown(&self.agent),
                self.failures
            ));
            health(layout, &self.agent, self.platform, connected, policy);
        }
        self.failures = 0;
        was_down
    }
}

const SLACK_TOKEN_REFUSALS: &[&str] = &["invalid_auth", "not_authed", "token_revoked", "token_expired", "account_inactive"];

pub const DISCORD_REFUSED_THE_TOKEN: &str = "Discord closed the gateway with 4004 (Authentication failed)";

pub const TOKEN_BELONGS_ELSEWHERE: &str = "the configured token belongs to ";

fn token_refused(platform: connector::Platform, err: &str) -> bool {
    let name = super::deploy::label(platform);
    err.starts_with(&format!("{name} returned 401"))
        || err.starts_with(TOKEN_BELONGS_ELSEWHERE)
        || (platform == connector::Platform::Discord && err.starts_with(DISCORD_REFUSED_THE_TOKEN))
        || (platform == connector::Platform::Slack
            && SLACK_TOKEN_REFUSALS.iter().any(|code| err.ends_with(&format!(": {code}"))))
}

fn down_because(platform: connector::Platform, err: &str) -> String {
    let token = match platform == connector::Platform::Slack && err.contains("apps.connections.open") {
        true => "app_token",
        false => "token",
    };
    let key = format!("platforms.{}.{token}", platform.as_str());
    match token_refused(platform, err) {
        true => format!(
            "down: {} refused the bot token ({err}). Put a valid token in `{key}`: {} Then restart the daemon \
             with `resolute daemon restart`: a running connector reads its token only when it starts.",
            platform.as_str(),
            super::settings::where_a_credential_goes(&key)
        ),
        false => format!("down: {err}"),
    }
}

#[allow(clippy::too_many_arguments)]
fn identified(
    platform: connector::Platform,
    channel_agent: &str,
    declared: &str,
    layout: &Layout,
    policy: Policy,
    log: &DaemonLog,
    stop: &AtomicBool,
    mut ask: impl FnMut() -> Result<String, String>,
) -> Option<String> {
    let mut outage = Outage::watching(platform, channel_agent);
    loop {
        if stop.load(Ordering::SeqCst) {
            return None;
        }
        let why = match ask() {
            Ok(identity) if (declared.is_empty() || identity == declared) && (channel_agent == THE_OWN_AGENT || !installed(layout).iter().any(|agent| {
                declared.is_empty() && agent.platforms.identity(platform.as_str()) == Some(identity.as_str())
            })) => {
                if outage.failures > 0 {
                    log.write(&format!(
                        "{} connector for `{channel_agent}` identified itself after {} failed attempt(s)",
                        platform.as_str(),
                        outage.failures
                    ));
                }
                return Some(identity);
            }
            Ok(identity) => format!(
                "{TOKEN_BELONGS_ELSEWHERE}{identity}, and `{channel_agent}` declares {} identity {declared}. One bot is one agent",
                super::deploy::label(platform)
            ),
            Err(err) => err,
        };
        let wait = outage.could_not_reach(&why, layout, policy, log);
        rest_unless_stopped(stop, wait);
    }
}

fn telegram_did_not_start(layout: &Layout, agent: &str, policy: Policy, log: &DaemonLog, why: &str, tried_again: bool) {
    log.error(&format!("telegram connector for `{agent}`: {why}", agent = shown(agent)));
    let next = match tried_again {
        true => "It starts again by itself after a rest that grows to 15 minutes; `resolute daemon restart` tries at once.",
        false => "Then restart the daemon with `resolute daemon restart`.",
    };
    health(layout, agent, connector::Platform::Telegram, &format!("down: {why}. {next}"), policy);
}

fn health(
    layout: &Layout,
    agent: &str,
    platform: connector::Platform,
    status: &str,
    policy: Policy,
) {
    let _ = crate::agents::index::record_platform_health(
        layout,
        agent,
        platform.as_str(),
        status,
        policy,
    );
}

#[allow(clippy::too_many_arguments)]
fn connect(
    api: &Api,
    runtime: &tokio::runtime::Runtime,
    channel: &Channel,
    layout: &Layout,
    policy: Policy,
    log: &DaemonLog,
    note: &str,
    stop: &AtomicBool,
) -> Option<String> {
    let identity = identified(
        connector::Platform::Telegram,
        &channel.agent,
        &channel.declared_identity,
        layout,
        policy,
        log,
        stop,
        || runtime.block_on(api.identity()),
    )?;
    log.write(&format!(
        "telegram connector for `{}` connected as {identity}{note}",
        shown(&channel.agent)
    ));
    health(
        layout,
        &channel.agent,
        connector::Platform::Telegram,
        &format!("connected as {identity}{note}"),
        policy,
    );
    Some(identity)
}

struct UpdatesTaken {
    path: std::path::PathBuf,
    policy: Policy,
    unavailable: std::cell::Cell<bool>,
    unread: std::cell::Cell<bool>,
}

pub(crate) const UPDATES_TAKEN_FILE: &str = "telegram-updates-taken.sqlite";

const SLACK_EVENTS_REPAIR: &str = "Repair the agent's slack-events-taken.sqlite file or its directory permissions. Keep the file to preserve replay protection. If it is corrupt, restore a known-good copy; discarding it loses protection for old events. The connector opens it again by itself after a rest that grows to 15 minutes; `resolute daemon restart` tries at once and also takes up any event left waiting. The manual explains this under \"Slack replayed events\".";

const UPDATES_TAKEN_REPAIR: &str = "The file holds the ids of the Telegram updates this agent already took, so an update Telegram sends again is not run twice. Moving it aside is safe: only that protection is lost, for updates Telegram still holds. Move the file aside or repair it; the connector reads it again by itself every 15 seconds and goes on, and `resolute daemon restart` tries at once.";

impl UpdatesTaken {
    fn for_the_agent(layout: &Layout, agent: &str, policy: Policy, log: &DaemonLog) -> UpdatesTaken {
        let (taken, refused) = UpdatesTaken::opened(layout, agent, policy, log);
        if let Some(error) = refused {
            log.error(&format!("{}: Telegram update history cannot be read or migrated ({error}). No updates will be taken. {UPDATES_TAKEN_REPAIR}", taken.path.display()));
        }
        taken
    }

    fn opened(layout: &Layout, agent: &str, policy: Policy, log: &DaemonLog) -> (UpdatesTaken, Option<String>) {
        let directory = layout.agents().join(agent);
        let path = directory.join(UPDATES_TAKEN_FILE);
        let prepared = (|| -> Result<(), String> {
            crate::storage::perms::prepare_database(&path, policy).map_err(|error| error.to_string())?;
            let mut conn = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(|error| error.to_string())?;
            conn.busy_timeout(std::time::Duration::from_secs(2)).map_err(|error| error.to_string())?;
            if let Err(why) = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get::<_, String>(0)) {
                log.write(&format!("{}: the Telegram update record could not be switched to write-ahead logging ({why}), so it stays in rollback mode until this connector next starts, and a backup copies it as it is. Updates are taken as before.", path.display()));
            }
            let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0)).map_err(|error| error.to_string())?;
            if version > 1 { return Err(format!("the update record has schema v{version}; ask the operator to update Resolute before connecting this agent")); }
            if version == 1 {
                conn.prepare("SELECT id FROM taken LIMIT 0").map_err(|error| error.to_string())?;
                return Ok(());
            }
            let legacy = match crate::storage::atomic::read_regular(directory.join("telegram-updates-taken.json")) {
                Ok(bytes) => serde_json::from_slice::<Vec<i64>>(&bytes).map_err(|error| error.to_string())?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(error) => return Err(error.to_string()),
            };
            let transaction = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|error| error.to_string())?;
            transaction.execute_batch("CREATE TABLE IF NOT EXISTS taken (id INTEGER PRIMARY KEY); PRAGMA user_version=1;").map_err(|error| error.to_string())?;
            for id in legacy { transaction.execute("INSERT OR IGNORE INTO taken (id) VALUES (?1)", [id]).map_err(|error| error.to_string())?; }
            transaction.commit().map_err(|error| error.to_string())
        })();
        let refused = prepared.err();
        (UpdatesTaken { path, policy, unavailable: std::cell::Cell::new(refused.is_some()), unread: std::cell::Cell::new(false) }, refused)
    }

    fn already(&self, update_id: i64) -> bool {
        if self.unavailable.get() { return true; }
        let read = (|| -> rusqlite::Result<bool> {
            let conn = rusqlite::Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
            conn.query_row("SELECT EXISTS(SELECT 1 FROM taken WHERE id=?1)", [update_id], |row| row.get(0))
        })();
        self.unread.set(read.is_err());
        read.unwrap_or(true)
    }

    fn begin_work(&self, update_id: i64) -> Result<bool, String> {
        crate::storage::perms::prepare_database(&self.path, self.policy).map_err(|error| error.to_string())?;
        let conn = rusqlite::Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(|error| error.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(2)).map_err(|error| error.to_string())?;
        conn.execute_batch("CREATE TABLE IF NOT EXISTS work_started (id INTEGER PRIMARY KEY)").map_err(|error| error.to_string())?;
        conn.execute("INSERT OR IGNORE INTO work_started (id) VALUES (?1)", [update_id]).map(|changed| changed == 1).map_err(|error| error.to_string())
    }

    fn release_work(&self, update_id: i64) -> Result<(), String> {
        let conn = rusqlite::Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(|why| why.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(2)).map_err(|why| why.to_string())?;
        conn.execute("DELETE FROM work_started WHERE id=?1", [update_id]).map(|_| ()).map_err(|why| why.to_string())
    }

    fn take(&mut self, update_id: i64, log: &DaemonLog) -> bool {
        if self.unavailable.get() { return false; }
        let written = (|| -> Result<bool, String> {
            crate::storage::perms::prepare_database(&self.path, self.policy).map_err(|error| error.to_string())?;
            let conn = rusqlite::Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(|error| error.to_string())?;
            conn.busy_timeout(std::time::Duration::from_secs(2)).map_err(|error| error.to_string())?;
            conn.execute("INSERT OR IGNORE INTO taken (id) VALUES (?1)", [update_id]).map(|changed| changed == 1).map_err(|error| error.to_string())
        })();
        match written {
            Ok(admitted) => admitted,
            Err(error) => {
                log.error(&format!("{}: Telegram update {update_id} was not taken because its claim could not be recorded ({error}). No work was dispatched for it. {UPDATES_TAKEN_REPAIR}", self.path.display()));
                false
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn webhook_loop(
    mut channel: Channel,
    url: String,
    secret: String,
    updates: std::sync::mpsc::Receiver<super::webhook::Delivery>,
    layout: Layout,
    policy: Policy,
    platform_policy: connector::PlatformPolicy,
    router: platform::Router,
    log: Arc<DaemonLog>,
    stop: Arc<AtomicBool>,
) {
    let api = match Api::new(
        &channel.api_base_url,
        &channel.token,
        std::time::Duration::from_secs(30),
    ) {
        Ok(api) => api,
        Err(err) => {
            telegram_did_not_start(&layout, &channel.agent, policy, &log, &err.to_string(), false);
            return;
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            telegram_did_not_start(&layout, &channel.agent, policy, &log, &format!("no async runtime ({err})"), false);
            return;
        }
    };

    let path = url.rsplit_once('/').map(|(_, tail)| tail).unwrap_or("");
    let Some(bot) = connect(
        &api,
        &runtime,
        &channel,
        &layout,
        policy,
        &log,
        &format!(" (webhook at .../{path})"),
        &stop,
    ) else {
        return;
    };

    let mut registered = false;
    let mut announced = false;
    let register = |want: bool, registered: &mut bool, history_unavailable: bool| {
        if want == *registered {
            return;
        }
        let result = if want {
            runtime.block_on(api.set_webhook(&url, &secret))
        } else {
            runtime.block_on(api.delete_webhook())
        };
        match result {
            Ok(()) => {
                *registered = want;
                if want && history_unavailable {
                    health(&layout, &channel.agent, connector::Platform::Telegram, "not connected: its update history is unavailable", policy);
                } else if want {
                    health(&layout, &channel.agent, connector::Platform::Telegram, &format!("connected as {bot} (webhook at .../{path})"), policy);
                }
                super::log::once_a_change().comes_right(&log, &format!("telegram webhook registration {}", channel.agent), &format!("telegram webhook: `{}` went through after it was refused", shown(&channel.agent)));
                log.write(&format!(
                    "telegram webhook: `{}` is {} with Telegram",
                    shown(&channel.agent),
                    if want { "registered" } else { "deregistered" }
                ));
            }
            Err(err) => {
                if want {
                    health(&layout, &channel.agent, connector::Platform::Telegram, &format!("down: Telegram refused the webhook at .../{path} ({err}), so no message reaches the bot. The operator sets `[platforms.telegram] webhook_url` to a public HTTPS address Telegram accepts; the registration is tried again by itself, with no restart."), policy);
                }
                super::log::once_a_change().goes_wrong(&log, &format!("telegram webhook registration {}", channel.agent), format!(
                    "telegram webhook: `{}` could not be {} with Telegram: {err}. It is tried again after a rest that grows to 15 minutes, and said here again only if the reason changes.",
                    shown(&channel.agent),
                    if want { "registered" } else { "deregistered" }
                ))
            }
        }
    };

    let cwd = std::env::current_dir().unwrap_or_default();
    let mut desks = Desks::new(Desk {
        layout: layout.clone(),
        cwd: cwd.clone(),
        agent: channel.agent.clone(),
        declared_identity: channel.declared_identity.clone(),
        bot: bot.clone(),
        platform: connector::Platform::Telegram,
        platform_policy,
        router: router.clone(),
        log: Arc::clone(&log),
        api_base_url: channel.api_base_url.clone(),
        token: channel.token.clone(),
        app_token: String::new(),
        allowed_chat_ids: channel.allowed_chat_ids.clone(),
        allowed_user_ids: channel.allowed_user_ids.clone(),
        signs: Signs::new(connector::Platform::Telegram, &stop),
    }, policy);
    let mut taken = UpdatesTaken::for_the_agent(&layout, &channel.agent, policy, &log);
    let history_about = format!("telegram update history {}", taken.path.display());
    let mut unavailable_said = false;
    let link = LinkPace::here();
    let mut register_failures: u32 = 0;
    let mut next_register = std::time::Instant::now();
    let mut last_reread = std::time::Instant::now();
    while !stop.load(Ordering::SeqCst) {
        let armed = takes_messages(&layout, &channel.agent);
        if armed == registered {
            register_failures = 0;
        }
        if armed != registered && std::time::Instant::now() >= next_register {
            register(armed, &mut registered, taken.unavailable.get());
            match armed == registered {
                true => register_failures = 0,
                false => {
                    register_failures = register_failures.saturating_add(1);
                    next_register = std::time::Instant::now() + link.restart_rest.saturating_mul(1u32 << (register_failures - 1).min(6)).min(LONGEST_BACKOFF);
                }
            }
        }
        if taken.unavailable.get() && last_reread.elapsed() >= link.restart_rest {
            last_reread = std::time::Instant::now();
            let (reopened, _) = UpdatesTaken::opened(&layout, &channel.agent, policy, &log);
            if !reopened.unavailable.get() {
                taken = reopened;
                unavailable_said = false;
                log.write(&format!("{}: the Telegram update history reads again, so this webhook takes updates again.", taken.path.display()));
                if registered || !armed {
                    health(&layout, &channel.agent, connector::Platform::Telegram, &format!("connected as {bot} (webhook at .../{path})"), policy);
                }
            }
        }
        if taken.unavailable.get() && !unavailable_said {
            health(&layout, &channel.agent, connector::Platform::Telegram, "not connected: its update history is unavailable", policy);
            unavailable_said = true;
        }
        if armed {
            desks.take_up_what_a_stopped_daemon_left();
        if !desks.waiting.claim.was_taken() { rest_unless_stopped(&stop, BACKOFF); continue; }
        if !announced && registered {
            announced = say_it_is_back(&layout, policy, connector::Platform::Telegram, &channel.agent, &channel.api_base_url, &channel.token, "", &channel.allowed_chat_ids, &log);
        }
        }
        let update = match updates.recv_timeout(std::time::Duration::from_secs(1)) {
            Ok(delivery) => delivery,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let super::webhook::Delivery { update, receipt } = update;
        if !takes_messages(&layout, &channel.agent)
        {
            continue;
        }
        let duplicate = taken.already(update.update_id);
        if taken.unavailable.get() {
            continue;
        }
        if taken.unread.get() {
            super::log::once_a_change().goes_wrong(&log, &history_about, format!("{}: an update was not taken because the record of taken updates could not be read; Telegram is asked to send it again. Repair the data root if this repeats.", taken.path.display()));
            continue;
        }
        super::log::once_a_change().comes_right(&log, &history_about, &format!("{}: the record of taken Telegram updates reads again, so updates are taken again.", taken.path.display()));
        if duplicate {
            log.write(&format!(
                "telegram webhook: update {} for `{}` was already taken and is not admitted again",
                update.update_id, shown(&channel.agent)
            ));
            let _ = receipt.send(true);
            continue;
        }
        super::platform_pairing::refresh(layout.root(), &mut channel.allowed_chat_ids, &mut channel.allowed_user_ids);
        if update.press.is_none() && let Some(result) = super::platform_pairing::receive(layout.root(), connector::Platform::Telegram, &update.chat_id, update.from.as_deref(), &update.text, update.forwarded) {
            let said = result.unwrap_or_else(|why| why);
            if !said.is_empty() { let _ = runtime.block_on(api.send(&update.chat_id, &said)); }
            let _ = receipt.send(taken.take(update.update_id, &log));
            continue;
        }
        if let Some(press) = &update.press {
            let said = super::platform_asks::settle_a_press(
                connector::Platform::Telegram,
                &update.chat_id,
                &channel.allowed_chat_ids,
                &channel.allowed_user_ids,
                &press.data,
                update.from.as_deref().unwrap_or("an unknown user"),
                &log,
                layout.root(),
            );
            if let Err(err) = runtime.block_on(api.answer_press(&press.callback_id, &said)) {
                log.error(&format!(
                    "telegram webhook worker for `{}` could not answer a button press: {err}",
                    shown(&channel.agent)
                ));
            }
            let _ = receipt.send(taken.take(update.update_id, &log));
            continue;
        }
        if !super::platform_pairing::sender_permitted(layout.root(), connector::Platform::Telegram, &channel.allowed_chat_ids, &channel.allowed_user_ids, &update.chat_id, update.from.as_deref()) {
            log.write(&format!(
                "telegram: message from chat {} ignored (not in {})",
                update.chat_id, connector::platform_denial_list(&channel.allowed_chat_ids, &update.chat_id)
            ));
            let _ = receipt.send(taken.take(update.update_id, &log));
            continue;
        }
        let durable = desks.accept_update(update.update_id, Job { request_id: crate::session::live::new_id(), in_progress: false, completed_reply: None,
                paused_at_receipt: false,
                update_id: Some(update.update_id),
                slack_event_id: None,
            conversation: update.chat_id.clone(),
            reply_to: update.chat_id.clone(),
            text: connector::platform_message(connector::Platform::Telegram, &update.chat_id, update.from.as_deref(), &update.text, &channel.allowed_user_ids, update.forwarded),
            files: update.files.clone(),
            sender: update.from.clone(),
        }, &mut taken);
        let _ = receipt.send(durable);
    }
    desks.close();

    register(false, &mut registered, taken.unavailable.get());
    health(
        &layout,
        &channel.agent,
        connector::Platform::Telegram,
        "not connected: the daemon stopped",
        policy,
    );
    log.write(&format!(
        "telegram webhook worker for `{}` stopped",
        shown(&channel.agent)
    ));
}

fn gateway_refused(code: u16) -> Option<String> {
    match code {
        4004 => Some(DISCORD_REFUSED_THE_TOKEN.to_string()),
        4010 => Some("Discord closed the gateway with 4010 (invalid shard)".to_string()),
        4011 => Some("Discord closed the gateway with 4011 (sharding required): this bot is in too many servers for one connection".to_string()),
        4012 => Some("Discord closed the gateway with 4012 (invalid API version)".to_string()),
        4013 => Some("Discord closed the gateway with 4013 (invalid intents)".to_string()),
        4014 => Some("Discord closed the gateway with 4014 (disallowed intents): turn on Message Content Intent for this bot in the Discord developer portal, under Bot, Privileged Gateway Intents".to_string()),
        _ => None,
    }
}

const STALLED_REST_MOST: std::time::Duration = std::time::Duration::from_secs(300);

fn stalled_rest(rounds: u32) -> std::time::Duration {
    BACKOFF.saturating_mul(1u32 << rounds.saturating_sub(1).min(5)).min(STALLED_REST_MOST)
}

fn rest_unless_stopped(stop: &AtomicBool, wait: std::time::Duration) {
    let until = std::time::Instant::now() + wait;
    while !stop.load(Ordering::SeqCst) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(200).min(wait));
    }
}

const PAUSE_LOOKED_AT_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

fn rest_until_stopped_or_paused_or_resumed(stop: &AtomicBool, wait: std::time::Duration, layout: &Layout, agent: &str) {
    let taking = takes_messages(layout, agent);
    let until = std::time::Instant::now() + wait;
    let mut looked = std::time::Instant::now();
    while !stop.load(Ordering::SeqCst) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(200).min(wait));
        if looked.elapsed() >= PAUSE_LOOKED_AT_EVERY {
            looked = std::time::Instant::now();
            if takes_messages(layout, agent) != taking {
                return;
            }
        }
    }
}

fn poll_loop(
    mut channel: Channel,
    layout: Layout,
    policy: Policy,
    platform_policy: connector::PlatformPolicy,
    router: platform::Router,
    log: Arc<DaemonLog>,
    stop: Arc<AtomicBool>,
) {
    let api = match Api::new(
        &channel.api_base_url,
        &channel.token,
        std::time::Duration::from_secs(POLL_TIMEOUT_SEC + 10),
    ) {
        Ok(api) => api,
        Err(err) => {
            telegram_did_not_start(&layout, &channel.agent, policy, &log, &err.to_string(), true);
            return;
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            telegram_did_not_start(&layout, &channel.agent, policy, &log, &format!("no async runtime ({err})"), true);
            return;
        }
    };

    let Some(bot) = connect(&api, &runtime, &channel, &layout, policy, &log, "", &stop) else {
        return;
    };

    if let Err(err) = runtime.block_on(api.delete_webhook()) {
        log.error(&format!(
            "telegram connector for `{}` could not clear a previous webhook registration: {err}",
            shown(&channel.agent)
        ));
    }

    let cwd = std::env::current_dir().unwrap_or_default();
    let mut desks = Desks::new(Desk {
        layout: layout.clone(),
        cwd: cwd.clone(),
        agent: channel.agent.clone(),
        declared_identity: channel.declared_identity.clone(),
        bot: bot.clone(),
        platform: connector::Platform::Telegram,
        platform_policy,
        router: router.clone(),
        log: Arc::clone(&log),
        api_base_url: channel.api_base_url.clone(),
        token: channel.token.clone(),
        app_token: String::new(),
        allowed_chat_ids: channel.allowed_chat_ids.clone(),
        allowed_user_ids: channel.allowed_user_ids.clone(),
        signs: Signs::new(connector::Platform::Telegram, &stop),
    }, policy);
    let mut taken = UpdatesTaken::for_the_agent(&layout, &channel.agent, policy, &log);
    let mut offset: Option<i64> = None;
    let mut outage = Outage::watching(connector::Platform::Telegram, &channel.agent);
    let link = LinkPace::here();
    let history_about = format!("telegram update history {}", taken.path.display());
    let mut stalled_rounds: u32 = 0;
    let mut announced = false;
    while !stop.load(Ordering::SeqCst) {
        if taken.unavailable.get() {
            if stalled_rounds == 0 {
                log.error(&format!("{}: Telegram update history is unavailable, so this connector stops asking Telegram for updates and none is taken. Ask the operator to repair its record; the connector reads it again every {} s and goes on by itself once it reads.", taken.path.display(), link.restart_rest.as_secs()));
                health(&layout, &channel.agent, connector::Platform::Telegram, "not connected: its update history is unavailable", policy);
                stalled_rounds = 1;
            }
            rest_unless_stopped(&stop, link.restart_rest);
            let (reopened, _) = UpdatesTaken::opened(&layout, &channel.agent, policy, &log);
            if !reopened.unavailable.get() {
                taken = reopened;
                stalled_rounds = 0;
                log.write(&format!("{}: the Telegram update history reads again, so this connector asks Telegram for updates again.", taken.path.display()));
                health(&layout, &channel.agent, connector::Platform::Telegram, &format!("connected as {}", channel.declared_identity), policy);
                announced = false;
            }
            continue;
        }
        if !takes_messages(&layout, &channel.agent)
        {
            std::thread::sleep(BACKOFF);
            continue;
        }
        desks.take_up_what_a_stopped_daemon_left();
        if !desks.waiting.claim.was_taken() { rest_unless_stopped(&stop, BACKOFF); continue; }
        if !announced {
            announced = say_it_is_back(&layout, policy, connector::Platform::Telegram, &channel.agent, &channel.api_base_url, &channel.token, "", &channel.allowed_chat_ids, &log);
        }
        let updates = match runtime.block_on(api.updates(offset, POLL_TIMEOUT_SEC)) {
            Ok(updates) => {
                if outage.recovered(&layout, policy, &log, &format!("connected as {}", channel.declared_identity)) {
                    say_it_is_back(&layout, policy, connector::Platform::Telegram, &channel.agent, &channel.api_base_url, &channel.token, "", &channel.allowed_chat_ids, &log);
                }
                updates
            }
            Err(err) => {
                let wait = outage.could_not_reach(&err, &layout, policy, &log);
                rest_unless_stopped(&stop, wait);
                continue;
            }
        };
        let mut stalled = false;
        for update in updates {
            let duplicate = taken.already(update.update_id);
            if taken.unavailable.get() {
                stalled = true;
                break;
            }
            if taken.unread.get() {
                super::log::once_a_change().goes_wrong(&log, &history_about, format!("{}: the record of taken Telegram updates could not be read, so update {} is asked for again after a rest that grows while it stays unreadable.", taken.path.display(), update.update_id));
                stalled = true;
                break;
            }
            if duplicate {
                offset = update.update_id.checked_add(1);
                log.write(&format!(
                    "telegram connector: update {} for `{}` was already taken and is not admitted again",
                    update.update_id, shown(&channel.agent)
                ));
                continue;
            }
            if !taken.take(update.update_id, &log) {
                stalled = true;
                break;
            }
            offset = update.update_id.checked_add(1);
            super::platform_pairing::refresh(layout.root(), &mut channel.allowed_chat_ids, &mut channel.allowed_user_ids);
            if update.press.is_none() && let Some(result) = super::platform_pairing::receive(layout.root(), connector::Platform::Telegram, &update.chat_id, update.from.as_deref(), &update.text, update.forwarded) {
                let said = result.unwrap_or_else(|why| why);
                if !said.is_empty() { let _ = runtime.block_on(api.send(&update.chat_id, &said)); }
                continue;
            }
            if let Some(press) = &update.press {
                let said = super::platform_asks::settle_a_press(
                    connector::Platform::Telegram,
                    &update.chat_id,
                    &channel.allowed_chat_ids,
                &channel.allowed_user_ids,
                    &press.data,
                    update.from.as_deref().unwrap_or("an unknown user"),
                    &log,
                    layout.root(),
                );
                if let Err(err) = runtime.block_on(api.answer_press(&press.callback_id, &said)) {
                    log.error(&format!(
                        "telegram connector for `{}` could not answer a button press: {err}",
                        shown(&channel.agent)
                    ));
                }
                continue;
            }
            if !update.wakes_an_agent() {
                continue;
            }
            if !super::platform_pairing::sender_permitted(layout.root(), connector::Platform::Telegram, &channel.allowed_chat_ids, &channel.allowed_user_ids, &update.chat_id, update.from.as_deref()) {
                log.write(&format!(
                    "telegram: message from chat {} ignored (not in {})",
                    update.chat_id, connector::platform_denial_list(&channel.allowed_chat_ids, &update.chat_id)
                ));
                continue;
            }
            desks.dispatch(Job { request_id: crate::session::live::new_id(), in_progress: false, completed_reply: None,
                paused_at_receipt: false,
                update_id: None, slack_event_id: None,
                conversation: update.chat_id.clone(),
                reply_to: update.chat_id.clone(),
                text: connector::platform_message(connector::Platform::Telegram, &update.chat_id, update.from.as_deref(), &update.text, &channel.allowed_user_ids, update.forwarded),
                files: update.files.clone(),
                sender: update.from.clone(),
            });
        }
        if stalled && !taken.unavailable.get() {
            stalled_rounds = stalled_rounds.saturating_add(1);
            rest_unless_stopped(&stop, stalled_rest(stalled_rounds));
        } else if !stalled && stalled_rounds > 0 && !taken.unavailable.get() {
            stalled_rounds = 0;
            super::log::once_a_change().comes_right(&log, &history_about, &format!("{}: the record of taken Telegram updates reads again, so updates are taken again.", taken.path.display()));
        }
    }
    desks.close();
    health(
        &layout,
        &channel.agent,
        connector::Platform::Telegram,
        "not connected: the daemon stopped",
        policy,
    );
    log.write(&format!(
        "telegram connector for `{}` stopped",
        shown(&channel.agent)
    ));
}

struct Prior {
    resume: Option<String>,
    fresh: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn resume_for(
    layout: &Layout,
    agent: &str,
    declared_identity: &str,
    platform: connector::Platform,
    conversation_id: &str,
    text: &str,
    platform_policy: connector::PlatformPolicy,
    router: &platform::Router,
    log: &DaemonLog,
) -> Result<Prior, String> {
    let platform = platform.as_str();
    let conversation = platform::Conversation::new(platform, conversation_id);
    let binding = match crate::agents::index::binding_for(layout, agent, platform, conversation_id) {
        Ok(binding) => binding,
        Err(why) => {
            return Err(format!("the prior conversation for `{agent}` could not be read: {why}", agent = shown(agent)));
        }
    };
    let prior = binding.as_ref().map_or(platform::PriorSession::None, |binding| connector::resumable(binding, wake::epoch_now(), platform_policy.session_resume_timeout_hours));
    let ended_because = binding.as_ref().map(|binding| match binding.session_ended {
        true => format!("session {} has ended", binding.session),
        false => crate::agents::chat_words::a_quiet_chat_is_not_resumed(platform_policy.session_resume_timeout_hours, &binding.session),
    });
    let incoming = platform::Incoming {
        conversation,
        bot_identity: declared_identity.to_string(),
        text: text.to_string(),
    };
    Ok(match router.route(&incoming, &prior) {
        platform::Routed::ResumeSession {
            agent: routed,
            session,
            ..
        } if routed == agent => Prior { resume: Some(session), fresh: None },
        platform::Routed::ResumeSession { agent: routed, session, .. } => {
            log.error(&format!(
                "{platform}: {declared_identity} routes to `{routed}`, not `{agent}`; a new \
                 session was created rather than resuming another agent's."
            ));
            Prior { resume: None, fresh: Some(format!("{declared_identity} now answers as `{routed}`, so session {session} was not resumed")) }
        }
        platform::Routed::NewSession { .. } => Prior { resume: None, fresh: ended_because },
        platform::Routed::NoAgent { .. } => Prior {
            resume: None,
            fresh: binding.map(|binding| format!("{declared_identity} is not registered to `{agent}`, so session {} was not resumed", binding.session)),
        },
    })
}

#[allow(clippy::too_many_arguments)]
fn answer(
    layout: &Layout,
    cwd: &std::path::Path,
    agent: &str,
    declared_identity: &str,
    platform: connector::Platform,
    conversation_id: &str,
    text: &str,
    platform_policy: connector::PlatformPolicy,
    router: &platform::Router,
    log: &DaemonLog,
    paused_at_receipt: bool,
    asks: Option<&super::perm::Broker>,
    arrived: &dyn Fn() -> Vec<connector::Arrived>,
) -> Answer {
    let name = platform.as_str();
    if super::devices::locked_down(layout.root()) {
        log.write(&format!(
            "{name}: a message from conversation {conversation_id} started no work because \
             Resolute is locked down"
        ));
        return Answer { text: super::devices::A_CHAT_IN_A_LOCKDOWN.to_string(), session: None, offers: Vec::new() };
    }
    if let Err(why) = crate::agents::index::read_every_row(layout) {
        let file = crate::agents::index::path(layout);
        let text = crate::agents::chat_words::THE_AGENT_INDEX_IS_DAMAGED.to_string();
        log.error(&format!("{name}: conversation {conversation_id}: the agent index at {} cannot be read safely: {why}", file.display()));
        return Answer { text, session: None, offers: Vec::new() };
    }
    if paused_at_receipt || crate::agents::index::state_of(layout, agent).is_ok_and(|state| state == crate::agents::lifecycle::State::Paused) {
        let why = if paused_at_receipt { "the message arrived while the agent was paused" } else { "the agent is paused" };
        let text = the_operators_note_of_a_pause(name, conversation_id, why, agent);
        let key = format!("{name}:{conversation_id}");
        let told = crate::config::load_for_cwd(cwd)
            .map_err(|error| error.to_string())
            .and_then(|config| {
                let clean = crate::sandbox::redaction::from_config(Some(&config)).redact(&text).0;
                match agent == THE_OWN_AGENT {
                    true => {
                        log.write(&format!("chat answered by the install's own agent: {clean}"));
                        Ok(())
                    }
                    false => crate::agents::notices::file_once_per_pause(layout, agent, &key, &clean, Policy::configured_for_operator()),
                }
            });
        if let Err(error) = &told { log.error(&format!("The operator notice for `{agent}` could not be filed: {error}", agent = shown(agent))); }
        let told = told.is_ok();
        if agent == THE_OWN_AGENT {
            let text = match paused_at_receipt {
                true => CHAT_IS_PAUSED,
                false => CHAT_WENT_OFF_BEFORE_IT_WAS_ANSWERED,
            };
            return Answer { text: text.to_string(), session: None, offers: Vec::new() };
        }
        return Answer {
            text: match (told, paused_at_receipt) {
                (true, true) => "This message arrived while the agent was paused, so it started no work. The operator has been told.",
                (false, true) => "This message arrived while the agent was paused, so it started no work. The operator could not be told; tell them directly.",
                (true, false) => "This agent is paused, so this message started no work. The operator has been told.",
                (false, false) => "This agent is paused, so this message started no work. The operator could not be told; tell them directly.",
            }.to_string() + " This message will not run after resume. Send it again when the operator resumes the agent. Manual: Agents and teams.",
            session: None,
            offers: Vec::new(),
        };
    }
    let prior = resume_for(
        layout,
        agent,
        declared_identity,
        platform,
        conversation_id,
        text,
        platform_policy,
        router,
        log,
    );
    let (resume, fresh_before_the_wake) = match &prior {
        Ok(prior) => (prior.resume.clone(), prior.fresh.clone()),
        Err(_) => (None, None),
    };
    if let Some(session) = &resume {
        log.write(&format!(
            "{name}: conversation {conversation_id} resumes session {session}"
        ));
    }
    let offered_before: Vec<String> = resume.as_deref().map(|session| super::files::offers_in(layout.root(), session).into_iter().map(|(offer, _)| offer).collect()).unwrap_or_default();
    let offered_now = |session: &str| -> Vec<(String, Option<String>)> {
        super::files::offers_in(layout.root(), session).into_iter().filter(|(offer, _)| !offered_before.contains(offer)).collect()
    };
    let arrived = arrived();
    let answered = match (prior, agent == THE_OWN_AGENT) {
        (Err(why), _) => wake::Answered::Refused { why },
        (Ok(_), true) => wake::on_platform_message_as_the_own_agent(layout, agent, name, conversation_id, text, resume.as_deref(), asks, &arrived, platform_policy.a_chat_reads_the_shared_memory(platform, conversation_id)),
        (Ok(_), false) => wake::on_platform_message(
            layout,
            cwd,
            agent,
            name,
            conversation_id,
            text,
            resume.as_deref(),
            asks,
            &arrived,
        ),
    };
    let started_anew = |session: &str, fresh: Option<String>| -> String {
        let from_the_wake = fresh.is_some();
        match fresh.or(fresh_before_the_wake.clone()) {
            Some(why) => {
                log.write(&format!("{name}: conversation {conversation_id} started a new session {session}: {why}"));
                if why == wake::PAIRED_OWNER_NOT_RESUMED { return format!("{}\n\n", started_a_new_conversation(&why)); }
                match from_the_wake {
                    true => match resume.as_deref().and_then(|bound| crate::session::Meta::read(layout, bound).filter(|meta| meta.state.is_terminal()).map(|meta| format!("session {bound} has ended ({})", meta.state.as_str()))) {
                        Some(ended) => format!("{}\n\n", started_a_new_conversation(&ended)),
                        None => format!("{}\n\n", crate::agents::chat_words::THE_EARLIER_CONVERSATION_COULD_NOT_CONTINUE),
                    },
                    false => format!("{}\n\n", started_a_new_conversation(&why)),
                }
            }
            None => String::new(),
        }
    };
    let mut paused_when_refused = false;
    let why = match answered {
        wake::Answered::Reply { session, text, fresh } => {
            let anew = started_anew(&session, fresh);
            log.write(&format!(
                "{name}: `{agent}` answered conversation {conversation_id} in session {session}", agent = shown(agent)));
            return Answer { text: format!("{anew}{text}"), offers: offered_now(&session), session: Some(session) };
        }
        wake::Answered::Silent { session, reason, fresh } => {
            let anew = match session.is_empty() {
                true => String::new(),
                false => started_anew(&session, fresh),
            };
            log.error(&format!(
                "{name}: `{agent}` woke in session {session} and could not answer: {reason}", agent = shown(agent)));
            let read = where_the_operator_reads(&session);
            let told = tell_the_operator(
                layout,
                cwd,
                agent,
                &format!("a {name} message from conversation {conversation_id} woke the agent, and it could not answer: {reason}.{read}"),
                log,
            );
            return Answer {
                text: format!("{anew}{}", for_the_own_agent(agent, match told {
                    true => "This could not be run just now. The operator has the details.",
                    false => "This could not be run just now, and the operator could not be told; tell them directly.",
                })),
                offers: match session.is_empty() {
                    true => Vec::new(),
                    false => offered_now(&session),
                },
                session: (!session.is_empty()).then_some(session),
            };
        }
        wake::Answered::NotArmed { state } => {
            paused_when_refused = state == crate::agents::lifecycle::State::Paused;
            log.write(&format!(
                "{name}: message for `{agent}` dropped, agent is {}",
                state.as_str(), agent = shown(agent)));
            format!("the agent is {}, so it takes no messages", state.as_str())
        }
        wake::Answered::Refused { why } => {
            log.error(&format!(
                "{name}: `{agent}` was refused the session this message needed: {why}", agent = shown(agent)));
            why
        }
        wake::Answered::NoManifest { detail } => {
            log.error(&format!("{name}: `{agent}` could not be woken: {detail}", agent = shown(agent)));
            format!("the agent could not be woken: {detail}")
        }
    };
    let told = tell_the_operator(
        layout,
        cwd,
        agent,
        &format!("a {name} message from conversation {conversation_id} started no work: {why}"),
        log,
    );
    let text = match (told, paused_when_refused) {
        (true, true) => "This agent is paused, so this message started no work. The operator has been told.",
        (false, true) => "This agent is paused, so this message started no work. The operator could not be told; tell them directly.",
        (true, false) => A_MESSAGE_THAT_STARTED_NO_WORK,
        (false, false) => "This message started no work, and nothing will answer it. The operator could not be told either; tell them directly.",
    };
    Answer { text: for_the_own_agent(agent, text), session: None, offers: Vec::new() }
}

fn the_operators_note_of_a_pause(name: &str, conversation_id: &str, why: &str, agent: &str) -> String {
    let resume = match agent == THE_OWN_AGENT {
        true => format!("`resolute agent resume {THE_OWN_AGENT_BY_WORD}` or turn Answer chat on in Settings"),
        false => format!("`resolute agent resume {agent}`"),
    };
    format!("a {name} message from conversation {conversation_id} started no work because {why}. The operator can run {resume}; messages received during this pause will not run after resume.")
}

fn where_the_operator_reads(session: &str) -> String {
    match session.is_empty() {
        true => String::new(),
        false => format!(" Read it with `resolute log {session}`."),
    }
}

fn started_a_new_conversation(why: &str) -> String {
    format!("Started a new conversation: {}.", why.trim().trim_end_matches('.'))
}

const A_MESSAGE_THAT_STARTED_NO_WORK: &str =
    "This message started no work, and nothing will answer it. The operator has been told.";

#[derive(Clone)]
struct Answer {
    text: String,
    session: Option<String>,
    offers: Vec<(String, Option<String>)>,
}

impl Answer {
    fn record(&self) -> serde_json::Value { serde_json::json!({"text":self.text,"session":self.session,"offers":self.offers}) }
    fn from_record(value: &serde_json::Value) -> Result<Self, String> {
        let text = value["text"].as_str().ok_or("the completed reply has no text")?.to_string();
        let session = match value.get("session") {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => Some(value.as_str().ok_or("the completed reply has an invalid session")?.to_string()),
        };
        let offers = serde_json::from_value(value["offers"].clone()).map_err(|why| why.to_string())?;
        Ok(Self { text, session, offers })
    }
}

pub const CHAT_IS_PAUSED: &str = "Chat is paused on this install, so this message started no work and will not run later. Send it again once the owner turns chat back on.";

pub const CHAT_WENT_OFF_BEFORE_IT_WAS_ANSWERED: &str = "This message arrived while chat was on, and the owner turned chat off before it was answered, so it started no work and will not run later. Send it again once the owner turns chat back on.";

pub const THE_REASON_IS_IN_THE_DAEMON_LOG: &str = "The reason is in the owner's daemon log.";

fn for_the_own_agent(agent: &str, text: &str) -> String {
    match agent == THE_OWN_AGENT {
        true => text.replace("The operator has been told.", THE_REASON_IS_IN_THE_DAEMON_LOG).replace("The operator has the details.", THE_REASON_IS_IN_THE_DAEMON_LOG),
        false => text.to_string(),
    }
}

fn tell_the_operator(layout: &Layout, cwd: &std::path::Path, agent: &str, text: &str, log: &DaemonLog) -> bool {
    if agent == THE_OWN_AGENT {
        return true;
    }
    match crate::agents::notices::raise_for_project(layout, cwd, agent, text, Policy::configured_for_operator()) {
        Ok(()) => true,
        Err(why) => {
            log.error(&format!("`{agent}`: the operator notice could not be filed: {why}", agent = shown(agent)));
            false
        }
    }
}

#[derive(Clone)]
pub struct DiscordChannel {
    pub agent: String,
    pub declared_identity: String,
    pub api_base_url: String,
    pub gateway_url: String,
    pub token: String,
    pub allowed_chat_ids: Vec<String>,
    pub allowed_user_ids: Vec<String>,
}

pub fn discord_channels(
    layout: &Layout,
    cfg: Option<&crate::config::Config>,
    router: &mut platform::Router,
    log: &DaemonLog,
) -> Vec<DiscordChannel> {
    let token = cfg
        .and_then(|c| c.get("platforms.discord.token"))
        .and_then(|entry| entry.node.as_str())
        .map(str::to_string);
    let api_base_url = cfg
        .and_then(|c| c.get("platforms.discord.api_base_url"))
        .and_then(|entry| entry.node.as_str())
        .unwrap_or(discord::DEFAULT_API_BASE)
        .to_string();
    let gateway_url = cfg
        .and_then(|c| c.get("platforms.discord.gateway_url"))
        .and_then(|entry| entry.node.as_str())
        .unwrap_or(discord::DEFAULT_GATEWAY_URL)
        .to_string();
    let allowed_user_ids: Vec<String> = cfg.and_then(|c| c.get("platforms.allowed_user_ids"))
        .and_then(|entry| entry.node.as_array())
        .map(|values| values.iter().filter_map(|value| value.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let allowed_chat_ids: Vec<String> = cfg
        .and_then(|c| c.get("platforms.allowed_chat_ids"))
        .and_then(|entry| entry.node.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut found = Vec::new();
    let answering = who_answers(layout, cfg, "discord");
    if answering.is_empty() && token.as_deref().is_some_and(|held| !held.trim().is_empty()) && !delivers_reminders(cfg, "discord") {
        log.error(&nobody_answers("Discord", cfg));
    }
    for (agent, declared) in answering {
        let declared = declared.as_str();
        if let Err(taken) = router.register(declared, &agent.name) {
            log.error(&format!(
                "`{}` is not connected to Discord: {taken} Give `{}` its own bot, or remove the \
                 [platforms] entry from one of the two manifests.",
                shown(&agent.name), shown(&agent.name)
            ));
            continue;
        }
        let Some(token) = token.clone() else {
            log.error(&format!(
                "`{}` declares Discord identity {declared} and no `[platforms.discord] token` is \
                 configured, so its channel is not connected.",
                shown(&agent.name)
            ));
            continue;
        };
        if let Some(refusal) = connector::activation_warning(&allowed_chat_ids).filter(|_| !super::platform_pairing::waiting(layout.root(), connector::Platform::Discord)) {
            log.error(&format!("`{}` is not connected to Discord. {refusal}", shown(&agent.name)));
            continue;
        }
        if allowed_user_ids.is_empty() {
            log.write(&format!("Agent `{}` on Discord: {}", shown(&agent.name), connector::PERSON_ALLOWLIST_WARNING));
        }
        log.write(&format!(
            "{}: discord receives by {}",
            shown(&agent.name),
            connector::Transport::WebSocketGateway.as_str()
        ));
        found.push(DiscordChannel {
            agent: agent.name.clone(),
            declared_identity: declared.to_string(),
            api_base_url: api_base_url.clone(),
            gateway_url: gateway_url.clone(),
            token,
            allowed_chat_ids: allowed_chat_ids.clone(),
            allowed_user_ids: allowed_user_ids.clone(),
        });
    }
    found
}

const GATEWAY_READ_SLICE: std::time::Duration = std::time::Duration::from_secs(1);

const DEFAULT_HEARTBEAT_MS: u64 = 41_250;

fn gateway_loop(
    mut channel: DiscordChannel,
    layout: Layout,
    policy: Policy,
    platform_policy: connector::PlatformPolicy,
    router: platform::Router,
    log: Arc<DaemonLog>,
    stop: Arc<AtomicBool>,
) {
    let api = match discord::Api::new(
        &channel.api_base_url,
        &channel.token,
        std::time::Duration::from_secs(30),
    ) {
        Ok(api) => api,
        Err(err) => {
            log.error(&format!("discord connector for `{}`: {err}", shown(&channel.agent)));
            return;
        }
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        log.error("discord connector: no async runtime");
        return;
    };

    let Some(identity) = identified(
        connector::Platform::Discord,
        &channel.agent,
        &channel.declared_identity,
        &layout,
        policy,
        &log,
        &stop,
        || runtime.block_on(api.identity()),
    ) else {
        return;
    };
    log.write(&format!(
        "discord connector for `{}` connected as application {identity}",
        shown(&channel.agent)
    ));
    health(
        &layout,
        &channel.agent,
        connector::Platform::Discord,
        &format!("connected as application {identity}"),
        policy,
    );
    match runtime
        .block_on(api.application_id())
        .and_then(|app| runtime.block_on(api.register_commands(&app)))
    {
        Ok(()) => log.write(&format!(
            "discord connector for `{}` registered its slash commands",
            shown(&channel.agent)
        )),
        Err(err) => log.error(&format!(
            "discord connector for `{}` could not register slash commands, so they \
             will not appear in Discord: {err}",
            shown(&channel.agent)
        )),
    }

    let cwd = std::env::current_dir().unwrap_or_default();
    let mut desks = Desks::new(Desk {
        layout: layout.clone(),
        cwd: cwd.clone(),
        agent: channel.agent.clone(),
        declared_identity: channel.declared_identity.clone(),
        bot: String::new(),
        platform: connector::Platform::Discord,
        platform_policy,
        router: router.clone(),
        log: Arc::clone(&log),
        api_base_url: channel.api_base_url.clone(),
        token: channel.token.clone(),
        app_token: String::new(),
        allowed_chat_ids: channel.allowed_chat_ids.clone(),
        allowed_user_ids: channel.allowed_user_ids.clone(),
        signs: Signs::new(connector::Platform::Discord, &stop),
    }, policy);
    let mut session: Option<String> = None;
    let mut sequence: Option<u64> = None;
    let mut resume_url: Option<String> = None;
    let mut outage = Outage::watching(connector::Platform::Discord, &channel.agent);
    let mut announced = false;
    let mut last_try = std::time::Instant::now();

    while !stop.load(Ordering::SeqCst) {
        if !takes_messages(&layout, &channel.agent)
        {
            rest_until_stopped_or_paused_or_resumed(&stop, BACKOFF, &layout, &channel.agent);
            continue;
        }
        desks.take_up_what_a_stopped_daemon_left();
        if !desks.waiting.claim.was_taken() { rest_unless_stopped(&stop, BACKOFF); continue; }
        if !announced {
            announced = say_it_is_back(&layout, policy, connector::Platform::Discord, &channel.agent, &channel.api_base_url, &channel.token, "", &channel.allowed_chat_ids, &log);
        }
        let address = match &session {
            Some(_) => discord::resume_address(resume_url.as_deref(), &channel.gateway_url),
            None => channel.gateway_url.clone(),
        };
        let mut gateway = match discord::Gateway::connect(&address, &channel.token) {
            Ok(gateway) => gateway,
            Err(err) => {
                if session.take().is_some() {
                    sequence = None;
                    resume_url = None;
                }
                let wait = outage.could_not_reach(&err, &layout, policy, &log);
                rest_until_stopped_or_paused_or_resumed(&stop, wait, &layout, &channel.agent);
                continue;
            }
        };
        if let Err(err) = gateway.set_read_timeout(GATEWAY_READ_SLICE) {
            log.error(&format!(
                "discord connector for `{}` could not bound its reads: {err}",
                shown(&channel.agent)
            ));
            rest_unless_stopped(&stop, BACKOFF);
            continue;
        }

        let opening = match &session {
            Some(id) => discord::resume_payload(&channel.token, id, sequence),
            None => discord::identify(&channel.token, discord::INTENTS),
        };
        if let Err(err) = gateway.send(&opening) {
            let wait = outage.could_not_reach(&format!("the session could not be opened: {err}"), &layout, policy, &log);
            rest_until_stopped_or_paused_or_resumed(&stop, wait, &layout, &channel.agent);
            continue;
        }

        let mut interval = std::time::Duration::from_millis(DEFAULT_HEARTBEAT_MS);
        let mut next_beat = std::time::Instant::now() + interval;
        let mut awaiting_ack = false;

        loop {
            if stop.load(Ordering::SeqCst)
                || !takes_messages(&layout, &channel.agent)
            {
                gateway.close_socket();
                break;
            }
            if !announced && last_try.elapsed() >= BACKOFF {
                last_try = std::time::Instant::now();
                announced = say_it_is_back(&layout, policy, connector::Platform::Discord, &channel.agent, &channel.api_base_url, &channel.token, "", &channel.allowed_chat_ids, &log);
            }
            if std::time::Instant::now() >= next_beat {
                if awaiting_ack {
                    log.error(&format!(
                        "discord connector for `{}`: the gateway stopped acknowledging \
                         heartbeats; reconnecting.",
                        shown(&channel.agent)
                    ));
                    gateway.close_socket();
                    break;
                }
                if gateway.send(&discord::heartbeat(sequence)).is_err() {
                    gateway.close_socket();
                    break;
                }
                awaiting_ack = true;
                next_beat = std::time::Instant::now() + interval;
            }
            match gateway.read() {
                discord::Read::Idle => continue,
                discord::Read::Closed(Some(code)) if gateway_refused(code).is_some() => {
                    let why = gateway_refused(code).unwrap_or_default();
                    let wait = outage.could_not_reach(&why, &layout, policy, &log);
                    rest_until_stopped_or_paused_or_resumed(&stop, wait, &layout, &channel.agent);
                    break;
                }
                discord::Read::Closed(_) => {
                    log.write(&format!(
                        "discord connector for `{}`: the gateway closed; reconnecting.",
                        shown(&channel.agent)
                    ));
                    break;
                }
                discord::Read::Bad(why) => {
                    log.error(&format!(
                        "discord connector for `{}` could not read a gateway frame: {why}",
                        shown(&channel.agent)
                    ));
                    continue;
                }
                discord::Read::Frame(frame) => {
                    if let Some(seq) = frame.sequence {
                        sequence = Some(seq);
                    }
                    match frame.event {
                        discord::Event::Hello {
                            heartbeat_interval_ms,
                        } => {
                            interval = heartbeat_every(heartbeat_interval_ms);
                            next_beat = std::time::Instant::now() + interval;
                        }
                        discord::Event::HeartbeatAck => awaiting_ack = false,
                        discord::Event::HeartbeatRequest => {
                            if gateway.send(&discord::heartbeat(sequence)).is_err() {
                                gateway.close_socket();
                                break;
                            }
                            awaiting_ack = true;
                            next_beat = std::time::Instant::now() + interval;
                        }
                        discord::Event::Ready {
                            session_id,
                            resume_url: given,
                        } => {
                            resume_url = given;
                            if outage.recovered(&layout, policy, &log, &format!("connected as application {}", channel.declared_identity)) {
                                say_it_is_back(&layout, policy, connector::Platform::Discord, &channel.agent, &channel.api_base_url, &channel.token, "", &channel.allowed_chat_ids, &log);
                            }
                            log.write(&format!(
                                "discord connector for `{}` is ready (gateway session \
                                 {session_id})",
                                shown(&channel.agent)
                            ));
                            session = Some(session_id);
                        }
                        discord::Event::InvalidSession { resumable } => {
                            if !resumable {
                                session = None;
                                sequence = None;
                                resume_url = None;
                            }
                            gateway.close_socket();
                            break;
                        }
                        discord::Event::Reconnect => {
                            gateway.close_socket();
                            break;
                        }
                        discord::Event::Message(message) => {
                            if !message.should_wake() {
                                continue;
                            }
                            let conversation = if message.guild_id.is_none() && !runtime.block_on(api.private_channel(&message.channel_id)) {
                                format!("unverified:{}", message.channel_id)
                            } else { message.conversation_id() };
                            super::platform_pairing::refresh(layout.root(), &mut channel.allowed_chat_ids, &mut channel.allowed_user_ids);
                            if let Some(result) = super::platform_pairing::receive(layout.root(), connector::Platform::Discord, &conversation, message.from.as_deref(), &message.text, message.forwarded) {
                                let said = result.unwrap_or_else(|why| why);
                                if !said.is_empty() { let _ = runtime.block_on(api.send(&message.channel_id, &said)); }
                                continue;
                            }
                            if !super::platform_pairing::sender_permitted(layout.root(), connector::Platform::Discord, &channel.allowed_chat_ids, &channel.allowed_user_ids, &conversation, message.from.as_deref())
                            {
                                log.write(&format!(
                                    "discord: message from conversation {conversation} ignored (not in {})",
                                    connector::platform_denial_list(&channel.allowed_chat_ids, &conversation)
                                ));
                                continue;
                            }
                            desks.dispatch(Job { request_id: crate::session::live::new_id(), in_progress: false, completed_reply: None,
                paused_at_receipt: false,
                update_id: None, slack_event_id: None,
                                text: connector::platform_message(connector::Platform::Discord, &conversation, message.from.as_deref(), &message.text, &channel.allowed_user_ids, message.forwarded),
                                files: message.files.clone(),
                                sender: message.from.clone(),
                                conversation,
                                reply_to: message.channel_id.clone(),
                            });
                        }
                        discord::Event::Interaction(interaction) => {
                            super::platform_pairing::refresh(layout.root(), &mut channel.allowed_chat_ids, &mut channel.allowed_user_ids);
                            let channel_id = interaction.channel_id.as_deref().unwrap_or_default();
                            let conversation = if interaction.guild_id.is_none() && !runtime.block_on(api.private_channel(channel_id)) { format!("unverified:{channel_id}") } else { discord::conversation_of(interaction.guild_id.as_deref(), channel_id) };
                            let content = if super::platform_pairing::sender_permitted(layout.root(), connector::Platform::Discord,
                                &channel.allowed_chat_ids,
                            &channel.allowed_user_ids,
                                &conversation,
                            interaction.from.as_deref(),
                            ) {
                                discord::answer(&layout, &interaction.command)
                            } else {
                                log.write(&format!(
                                    "discord: slash command in {conversation} refused (not in \
                                     {})", connector::platform_denial_list(&channel.allowed_chat_ids, &conversation)
                                ));
                                connector::conversation_not_allowed(&conversation)
                            };
                            if let Err(why) =
                                runtime.block_on(api.respond_to_interaction(&interaction, &content))
                            {
                                log.error(&format!(
                                    "discord connector for `{}` could not answer a slash command: {why}",
                                    shown(&channel.agent)
                                ));
                            }
                        }
                        discord::Event::Press(press) => {
                            let conversation = if press.guild_id.is_none() && !runtime.block_on(api.private_channel(&press.channel_id)) { format!("unverified:{}", press.channel_id) } else { press.conversation_id() };
                            super::platform_pairing::refresh(layout.root(), &mut channel.allowed_chat_ids, &mut channel.allowed_user_ids);
                            let said = super::platform_asks::settle_a_press(
                                connector::Platform::Discord,
                                &conversation,
                                &channel.allowed_chat_ids,
                &channel.allowed_user_ids,
                                &press.custom_id,
                                press.from.as_deref().unwrap_or("an unknown user"),
                                &log,
                                layout.root(),
                            );
                            if let Err(why) = runtime.block_on(api.answer_press(&press, &said)) {
                                log.error(&format!(
                                    "discord connector for `{}` could not answer a button press: {why}",
                                    shown(&channel.agent)
                                ));
                            }
                        }
                        discord::Event::OtherDispatch | discord::Event::Ignored => {}
                    }
                }
            }
        }
        if !stop.load(Ordering::SeqCst) {
            rest_until_stopped_or_paused_or_resumed(&stop, BACKOFF, &layout, &channel.agent);
        }
    }
    desks.close();
    health(
        &layout,
        &channel.agent,
        connector::Platform::Discord,
        "not connected: the daemon stopped",
        policy,
    );
    log.write(&format!(
        "discord connector for `{}` stopped",
        shown(&channel.agent)
    ));
}

#[derive(Clone)]
pub struct SlackChannel {
    pub agent: String,
    pub declared_identity: String,
    pub api_base_url: String,
    pub token: String,
    pub app_token: String,
    pub allowed_chat_ids: Vec<String>,
    pub allowed_user_ids: Vec<String>,
}

pub fn slack_channels(
    layout: &Layout,
    cfg: Option<&crate::config::Config>,
    router: &mut platform::Router,
    log: &DaemonLog,
) -> Vec<SlackChannel> {
    let token = cfg
        .and_then(|c| c.get("platforms.slack.token"))
        .and_then(|entry| entry.node.as_str())
        .map(str::to_string);
    let app_token = cfg
        .and_then(|c| c.get("platforms.slack.app_token"))
        .and_then(|entry| entry.node.as_str())
        .map(str::to_string);
    let api_base_url = cfg
        .and_then(|c| c.get("platforms.slack.api_base_url"))
        .and_then(|entry| entry.node.as_str())
        .unwrap_or(slack::DEFAULT_API_BASE)
        .to_string();
    let allowed_user_ids: Vec<String> = cfg.and_then(|c| c.get("platforms.allowed_user_ids"))
        .and_then(|entry| entry.node.as_array())
        .map(|values| values.iter().filter_map(|value| value.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let allowed_chat_ids: Vec<String> = cfg
        .and_then(|c| c.get("platforms.allowed_chat_ids"))
        .and_then(|entry| entry.node.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut found = Vec::new();
    let answering = who_answers(layout, cfg, "slack");
    if answering.is_empty() && token.as_deref().is_some_and(|held| !held.trim().is_empty()) && !delivers_reminders(cfg, "slack") {
        log.error(&nobody_answers("Slack", cfg));
    }
    for (agent, declared) in answering {
        let declared = declared.as_str();
        if let Err(taken) = router.register(declared, &agent.name) {
            log.error(&format!(
                "`{}` is not connected to Slack: {taken} Give `{}` its own Slack app, or remove \
                 the [platforms] entry from one of the two manifests.",
                shown(&agent.name), shown(&agent.name)
            ));
            continue;
        }
        let Some(token) = token.clone() else {
            log.error(&format!(
                "`{}` declares Slack identity {declared} and no `[platforms.slack] token` is \
                 configured, so its channel is not connected.",
                shown(&agent.name)
            ));
            continue;
        };
        let Some(app_token) = app_token.clone() else {
            log.error(&format!(
                "`{}` declares Slack identity {declared} and no `[platforms.slack] app_token` is \
                 configured. Socket Mode opens its connection with an app-level token \
                 (`xapp-...`), which is a different credential from the bot token, so the channel \
                 is not connected.",
                shown(&agent.name)
            ));
            continue;
        };
        if let Some(refusal) = connector::activation_warning(&allowed_chat_ids).filter(|_| !super::platform_pairing::waiting(layout.root(), connector::Platform::Slack)) {
            log.error(&format!("`{}` is not connected to Slack. {refusal}", shown(&agent.name)));
            continue;
        }
        if allowed_user_ids.is_empty() {
            log.write(&format!("Agent `{}` on Slack: {}", shown(&agent.name), connector::PERSON_ALLOWLIST_WARNING));
        }
        log.write(&format!(
            "{}: slack receives by {}",
            shown(&agent.name),
            connector::Transport::SocketMode.as_str()
        ));
        found.push(SlackChannel {
            agent: agent.name.clone(),
            declared_identity: declared.to_string(),
            api_base_url: api_base_url.clone(),
            token,
            app_token,
            allowed_chat_ids: allowed_chat_ids.clone(),
            allowed_user_ids: allowed_user_ids.clone(),
        });
    }
    found
}

const SLACK_READ_SLICE: std::time::Duration = std::time::Duration::from_secs(1);

const SLACK_PROBE_AFTER: std::time::Duration = std::time::Duration::from_secs(15);

const SLACK_QUIET_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

const SLACK_PROVEN_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

fn socket_loop(
    mut channel: SlackChannel,
    layout: Layout,
    policy: Policy,
    platform_policy: connector::PlatformPolicy,
    router: platform::Router,
    log: Arc<DaemonLog>,
    stop: Arc<AtomicBool>,
) -> bool {
    let api = match slack::Api::new(
        &channel.api_base_url,
        &channel.token,
        &channel.app_token,
        std::time::Duration::from_secs(30),
    ) {
        Ok(api) => api,
        Err(err) => {
            log.error(&format!("slack connector for `{}`: {err}", shown(&channel.agent)));
            return true;
        }
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        log.error("slack connector: no async runtime");
        return true;
    };

    let Some(bot_user_id) = identified(
        connector::Platform::Slack,
        &channel.agent,
        &channel.declared_identity,
        &layout,
        policy,
        &log,
        &stop,
        || runtime.block_on(api.identity()),
    ) else {
        return true;
    };
    log.write(&format!(
        "slack connector for `{}` connected as {bot_user_id}",
        shown(&channel.agent)
    ));
    health(
        &layout,
        &channel.agent,
        connector::Platform::Slack,
        &format!("connected as {bot_user_id}"),
        policy,
    );

    log.write(&format!(
        "slack connector for `{}` answers `/resolute status` and `/resolute agent list`. Slack \
         has no API to declare a slash command, so add `/resolute` under Features > Slash \
         Commands in the app's configuration for them to appear in Slack.",
        shown(&channel.agent)
    ));

    let cwd = std::env::current_dir().unwrap_or_default();
    let mut desks = Desks::new(Desk {
        layout: layout.clone(),
        cwd: cwd.clone(),
        agent: channel.agent.clone(),
        declared_identity: channel.declared_identity.clone(),
        bot: String::new(),
        platform: connector::Platform::Slack,
        platform_policy,
        router: router.clone(),
        log: Arc::clone(&log),
        api_base_url: channel.api_base_url.clone(),
        token: channel.token.clone(),
        app_token: channel.app_token.clone(),
        allowed_chat_ids: channel.allowed_chat_ids.clone(),
        allowed_user_ids: channel.allowed_user_ids.clone(),
        signs: Signs::new(connector::Platform::Slack, &stop),
    }, policy);
    let mut outage = Outage::watching(connector::Platform::Slack, &channel.agent);
    let mut announced = false;
    let mut last_try = std::time::Instant::now();
    let events_taken = match slack::EventsTaken::open_event_record(&layout, &channel.agent, policy) {
        Ok(taken) => taken,
        Err(why) => {
            let detail = format!("down: the Slack event record cannot be opened: {why}. {SLACK_EVENTS_REPAIR}");
            log.error(&format!("{}: {detail}", shown(&channel.agent)));
            health(&layout, &channel.agent, connector::Platform::Slack, &detail, policy);
            return true;
        }
    };

    let ended_for_good = false;
    while !stop.load(Ordering::SeqCst) {
        if !takes_messages(&layout, &channel.agent)
        {
            rest_until_stopped_or_paused_or_resumed(&stop, BACKOFF, &layout, &channel.agent);
            continue;
        }
        desks.take_up_what_a_stopped_daemon_left();
        if !desks.waiting.claim.was_taken() { rest_unless_stopped(&stop, BACKOFF); continue; }
        if !announced {
            announced = say_it_is_back(&layout, policy, connector::Platform::Slack, &channel.agent, &channel.api_base_url, &channel.token, &channel.app_token, &channel.allowed_chat_ids, &log);
        }
        let url = match runtime.block_on(api.open_socket()) {
            Ok(url) => url,
            Err(err) => {
                let wait = outage.could_not_reach(&format!("a Socket Mode connection could not be opened: {err}"), &layout, policy, &log);
                rest_until_stopped_or_paused_or_resumed(&stop, wait, &layout, &channel.agent);
                continue;
            }
        };
        let mut socket = match slack::Socket::connect(&url, &channel.token, &channel.app_token) {
            Ok(socket) => socket,
            Err(err) => {
                let wait = outage.could_not_reach(&err, &layout, policy, &log);
                rest_until_stopped_or_paused_or_resumed(&stop, wait, &layout, &channel.agent);
                continue;
            }
        };
        if let Err(err) = socket.bound_reads(SLACK_READ_SLICE) {
            log.error(&format!(
                "slack connector for `{}` could not bound its reads: {err}",
                shown(&channel.agent)
            ));
            rest_unless_stopped(&stop, BACKOFF);
            continue;
        }

        let mut heard = std::time::Instant::now();
        let mut probed = false;
        let mut fresh = false;
        let mut proven_at: Option<std::time::Instant> = None;
        let mut rest = BACKOFF;

        loop {
            if stop.load(Ordering::SeqCst)
                || !takes_messages(&layout, &channel.agent)
            {
                socket.close_politely();
                break;
            }
            if !announced && last_try.elapsed() >= BACKOFF {
                last_try = std::time::Instant::now();
                announced = say_it_is_back(&layout, policy, connector::Platform::Slack, &channel.agent, &channel.api_base_url, &channel.token, &channel.app_token, &channel.allowed_chat_ids, &log);
            }
            if proven_at.is_some_and(|at| std::time::Instant::now() >= at) {
                proven_at = None;
                if outage.recovered(&layout, policy, &log, &format!("connected as {}", channel.declared_identity)) {
                    say_it_is_back(&layout, policy, connector::Platform::Slack, &channel.agent, &channel.api_base_url, &channel.token, &channel.app_token, &channel.allowed_chat_ids, &log);
                }
            }
            if fresh {
                heard = std::time::Instant::now();
                probed = false;
            }
            let read = socket.read();
            fresh = !matches!(read, slack::Read::Idle);
            match read {
                slack::Read::Idle => {
                    let quiet = heard.elapsed();
                    if quiet >= SLACK_QUIET_LIMIT {
                        rest = outage.could_not_reach(&format!(
                            "the Socket Mode connection went quiet: nothing arrived for {} seconds, not even an answer to a ping, so it is treated as dead and opened again",
                            SLACK_QUIET_LIMIT.as_secs()
                        ), &layout, policy, &log);
                        socket.close_politely();
                        break;
                    }
                    if quiet >= SLACK_PROBE_AFTER && !probed {
                        probed = true;
                        if let Err(err) = socket.ping() {
                            log.write(&format!(
                                "slack connector for `{}` could not ping a quiet connection ({err}); reconnecting.",
                                shown(&channel.agent)
                            ));
                            socket.close_politely();
                            break;
                        }
                    }
                    continue;
                }
                slack::Read::Heard => continue,
                slack::Read::Closed => {
                    log.write(&format!(
                        "slack connector for `{}`: the connection closed; reconnecting.",
                        shown(&channel.agent)
                    ));
                    break;
                }
                slack::Read::Bad(why) => {
                    log.error(&format!(
                        "slack connector for `{}` could not read a Socket Mode frame: {why}",
                        shown(&channel.agent)
                    ));
                    continue;
                }
                slack::Read::Frame(frame) => match frame.event {
                    slack::Event::Hello { app_id } => {
                        proven_at = Some(std::time::Instant::now() + SLACK_PROVEN_AFTER);
                        log.write(&format!(
                            "slack connector for `{}` is ready (app {})",
                            shown(&channel.agent),
                            app_id.unwrap_or_else(|| "unknown".to_string())
                        ));
                    }
                    slack::Event::Disconnect { reason } => {
                        if reason == "link_disabled" {
                            rest = outage.could_not_reach(slack::SOCKET_MODE_DISABLED, &layout, policy, &log);
                        } else {
                            log.write(&format!(
                                "slack connector for `{}`: Slack asked to disconnect \
                                 ({reason}); reconnecting.",
                                shown(&channel.agent)
                            ));
                        }
                        socket.close_politely();
                        break;
                    }
                    slack::Event::Message(message) => {
                        let conversation = slack::conversation_key(message.team.as_deref(), &message.channel);
                        super::platform_pairing::refresh(layout.root(), &mut channel.allowed_chat_ids, &mut channel.allowed_user_ids);
                        if let Some(result) = super::platform_pairing::receive(layout.root(), connector::Platform::Slack, &conversation, message.from.as_deref(), &message.text, message.forwarded) {
                            let said = result.unwrap_or_else(|why| why);
                            if !said.is_empty() { let _ = runtime.block_on(api.send(&message.channel, &said)); }
                            if let Some(envelope) = &frame.envelope_id { let _ = socket.send(&slack::ack(envelope)); }
                            continue;
                        }
                        let permitted = message.routes_to_agent(&bot_user_id)
                            && super::platform_pairing::sender_permitted(layout.root(), connector::Platform::Slack, &channel.allowed_chat_ids, &channel.allowed_user_ids, &conversation, message.from.as_deref());
                        let held = if !permitted {
                            log.write(&format!("slack: message from conversation {conversation} ignored (not in {})", connector::platform_denial_list(&channel.allowed_chat_ids, &conversation)));
                            None
                        } else if let Some(event_id) = frame.event_id.as_deref().filter(|id| !id.is_empty()) {
                            let job = Job { request_id: crate::session::live::new_id(), in_progress: false, completed_reply: None,
                                paused_at_receipt: false, update_id: None, slack_event_id: None,
                                text: connector::platform_message(connector::Platform::Slack, &conversation, message.from.as_deref(), &message.text, &channel.allowed_user_ids, message.forwarded),
                                files: message.files.clone(),
                                sender: message.from.clone(),
                                conversation, reply_to: message.channel.clone(),
                            };
                            match desks.hold_slack_event(event_id, job, &events_taken) {
                                Ok(held) => held,
                                Err(why) => {
                                    log.error(&format!("slack connector for `{}` did not acknowledge or dispatch event {event_id}: {why}. {SLACK_EVENTS_REPAIR}", shown(&channel.agent)));
                                    socket.close_politely();
                                    break;
                                }
                            }
                        } else {
                            log.error("Slack sent a message without an event_id, so no work was dispatched because a redelivery cannot be recognized. Check the Slack connection and restart the daemon. The manual explains this under \"Slack replayed events\".");
                            None
                        };
                        let acknowledged = frame.envelope_id.as_ref().map(|envelope| socket.send(&slack::ack(envelope))).transpose();
                        if let Some(job) = held { desks.hand_to_conversation(job); }
                        if let Err(why) = acknowledged {
                            log.error(&format!("slack connector for `{}` could not acknowledge an envelope: {why}", shown(&channel.agent)));
                            socket.close_politely();
                            break;
                        }
                    }
                    slack::Event::Command(command) => {
                        super::platform_pairing::refresh(layout.root(), &mut channel.allowed_chat_ids, &mut channel.allowed_user_ids);
                        let Some(envelope) = &frame.envelope_id else {
                            log.error(&format!(
                                "slack connector for `{}` got a slash command with no envelope \
                                 id and could not answer it.",
                                shown(&channel.agent)
                            ));
                            continue;
                        };
                        let conversation = slack::conversation_key(
                            command.team.as_deref(),
                            command.channel.as_deref().unwrap_or_default(),
                        );
                        let asked_by = command.from.as_deref().unwrap_or("an unknown user");
                        let content = if super::platform_pairing::sender_permitted(layout.root(), connector::Platform::Slack,
                            &channel.allowed_chat_ids,
                            &channel.allowed_user_ids,
                            &conversation,
                            command.from.as_deref(),
                        ) {
                            log.write(&format!(
                                "slack: `{}` answered a slash command from {asked_by} in \
                                     {conversation}",
                                shown(&channel.agent)
                            ));
                            slack::slash_answer(&layout, &command.command)
                        } else {
                            log.write(&format!(
                                "slack: slash command from {asked_by} in {conversation} refused (not in {})",
                                connector::platform_denial_list(&channel.allowed_chat_ids, &conversation)
                            ));
                            connector::conversation_not_allowed(&conversation)
                        };
                        if let Err(err) = socket.send(&slack::ack_with_answer(envelope, &content)) {
                            log.error(&format!(
                                "slack connector for `{}` could not answer a slash command: {err}",
                                shown(&channel.agent)
                            ));
                            socket.close_politely();
                            break;
                        }
                    }
                    slack::Event::Press(press) => {
                        super::platform_pairing::refresh(layout.root(), &mut channel.allowed_chat_ids, &mut channel.allowed_user_ids);
                        if let Some(envelope) = &frame.envelope_id
                            && let Err(err) = socket.send(&slack::ack(envelope)) {
                                log.error(&format!(
                                    "slack connector for `{}` could not acknowledge an \
                                     envelope: {err}",
                                    shown(&channel.agent)
                                ));
                                socket.close_politely();
                                break;
                            }
                        let who = press.from.as_deref().unwrap_or("an unknown user");
                        let said = super::platform_asks::settle_a_press(
                            connector::Platform::Slack,
                            &press.conversation_id(),
                            &channel.allowed_chat_ids,
                            &channel.allowed_user_ids,
                            &press.value,
                            who,
                            &log,
                            layout.root(),
                        );
                        if !super::platform_pairing::sender_permitted(layout.root(), connector::Platform::Slack,
                            &channel.allowed_chat_ids,
                            &channel.allowed_user_ids,
                            &press.conversation_id(),
                            press.from.as_deref(),
                        ) {
                            continue;
                        }
                        if let Err(err) =
                            runtime.block_on(api.send(&press.channel, &format!("{said} ({who})")))
                        {
                            log.error(&format!(
                                "slack connector for `{}` could not answer a button press: {err}",
                                shown(&channel.agent)
                            ));
                        }
                    }
                    slack::Event::Other => {
                        if let Some(envelope) = &frame.envelope_id
                            && let Err(err) = socket.send(&slack::ack(envelope)) {
                                log.error(&format!(
                                    "slack connector for `{}` could not acknowledge an \
                                     envelope: {err}",
                                    shown(&channel.agent)
                                ));
                                socket.close_politely();
                                break;
                            }
                    }
                },
            }
        }
        if !stop.load(Ordering::SeqCst) {
            rest_until_stopped_or_paused_or_resumed(&stop, rest, &layout, &channel.agent);
        }
    }
    desks.close();
    if stop.load(Ordering::SeqCst) {
        health(
            &layout,
            &channel.agent,
            connector::Platform::Slack,
            "not connected: the daemon stopped",
            policy,
        );
    }
    log.write(&format!("slack connector for `{}` stopped", shown(&channel.agent)));
    !ended_for_good
}

#[derive(Clone)]
struct Job {
    request_id: String,
    in_progress: bool,
    completed_reply: Option<Answer>,
    paused_at_receipt: bool,
    update_id: Option<i64>,
    slack_event_id: Option<String>,
    conversation: String,
    reply_to: String,
    text: String,
    files: Vec<connector::FileSent>,
    sender: Option<String>,
}

type Slot = Arc<std::sync::Mutex<Option<std::sync::mpsc::Sender<(u64, Job)>>>>;

type JobsWrittenDown = Arc<std::sync::Mutex<(u64, Vec<(u64, Job)>)>>;

pub const MOST_WAITING_PER_CHAT: usize = 100;

pub const A_CHAT_THAT_IS_FULL: &str = "This message was not taken: 100 messages from this chat are already waiting to be answered, which is the most a chat may have waiting. Send it again once the earlier ones are answered.";

#[derive(Clone)]
struct Waiting {
    layout: Layout,
    agent: String,
    notified_faults: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    path: std::path::PathBuf,
    policy: Policy,
    jobs: JobsWrittenDown,
    in_flight: JobsWrittenDown,
    claim: Arc<crate::storage::lock::Guard>,
    recovery_fault: Arc<std::sync::Mutex<Option<String>>>,
    told_it_is_full: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
}

impl Waiting {
    fn for_the_desk(layout: &Layout, agent: &str, platform: connector::Platform, policy: Policy) -> Waiting {
        let path = layout.agents().join(agent).join(format!("{}-waiting.json", platform.as_str()));
        let claim_path = crate::storage::lock::delivery_claim_path(layout, &format!("{agent}-{}-waiting", platform.as_str()));
        let claim = Arc::new(crate::storage::lock::exclusive_within(&claim_path, std::time::Duration::ZERO));
        Waiting {
            layout: layout.clone(),
            agent: agent.to_string(),
            notified_faults: Default::default(),
            path,
            claim,
            recovery_fault: Arc::new(std::sync::Mutex::new(None)),
            policy,
            jobs: Arc::new(std::sync::Mutex::new((0, Vec::new()))),
            in_flight: Default::default(),
            told_it_is_full: Default::default(),
        }
    }

    fn left_by_a_stopped_daemon(&self, log: &DaemonLog) -> Vec<Job> {
        if !self.claim.was_taken() { return Vec::new(); }
        let recovered = (|| -> Result<Vec<Job>, String> {
            let raw = match crate::storage::atomic::read_regular(&self.path) {
                Ok(raw) => raw,
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
                Err(why) => return Err(why.to_string()),
            };
            let rows: Vec<serde_json::Value> = serde_json::from_slice(&raw).map_err(|why| why.to_string())?;
            rows.iter().enumerate().map(|(at, row)| {
                let bad = |key: &str| format!("waiting row {} has an unreadable {key}", at + 1);
                let text = |key: &str| row.get(key).and_then(serde_json::Value::as_str).map(str::to_string).ok_or_else(|| bad(key));
                let paused_at_receipt = match row.get("paused_at_receipt") {
                    Some(value) => value.as_bool().ok_or_else(|| bad("paused_at_receipt"))?,
                    None => false,
                };
                let update_id = row.get("update_id").filter(|value| !value.is_null()).map(|value| value.as_i64().ok_or_else(|| bad("update_id"))).transpose()?;
                let slack_event_id = row.get("slack_event_id").filter(|value| !value.is_null()).map(|value| value.as_str().map(str::to_string).ok_or_else(|| bad("slack_event_id"))).transpose()?;
                let files = match row.get("files") {
                    None | Some(serde_json::Value::Null) => Vec::new(),
                    Some(listed) => listed.as_array().ok_or_else(|| bad("files"))?.iter().map(|file| {
                        Ok(connector::FileSent {
                            name: file.get("name").and_then(serde_json::Value::as_str).ok_or_else(|| bad("files"))?.to_string(),
                            bytes: file.get("bytes").and_then(serde_json::Value::as_u64),
                            locator: file.get("locator").and_then(serde_json::Value::as_str).ok_or_else(|| bad("files"))?.to_string(),
                        })
                    }).collect::<Result<Vec<_>, String>>()?,
                };
                let sender = row.get("sender").filter(|value| !value.is_null()).map(|value| value.as_str().map(str::to_string).ok_or_else(|| bad("sender"))).transpose()?;
                Ok(Job { request_id: match row.get("request_id") { None => crate::session::live::new_id(), Some(value) => value.as_str().filter(|id| !id.is_empty()).map(str::to_string).ok_or_else(|| bad("request_id"))? }, in_progress: match row.get("in_progress") { None => false, Some(value) => value.as_bool().ok_or_else(|| bad("in_progress"))? }, completed_reply: match row.get("completed_reply") { None | Some(serde_json::Value::Null) => None, Some(value) => Some(Answer::from_record(value).map_err(|_| bad("completed_reply"))?) }, paused_at_receipt, update_id, slack_event_id, conversation: text("conversation")?, reply_to: text("reply_to")?, text: text("text")?, files, sender })
            }).collect()
        })();
        let mut fault = self.recovery_fault.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match recovered {
            Ok(jobs) => { *fault = None; self.notified_faults.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clear(); jobs }
            Err(why) => {
                let why = format!("{}: waiting work could not be recovered ({why}). The file was kept; durable deliveries must be retried, while other new messages continue without a saved-work hold. The operator must repair it: make `{}` a readable JSON list, fixing or deleting an invalid row, or move the file aside to give up the saved work; recovery is retried on the next poll.", self.path.display(), self.path.display());
                if fault.as_ref() != Some(&why) { log.error(&why); }
                let mut notified = self.notified_faults.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if !notified.contains(&why) {
                    let filed = match self.agent == THE_OWN_AGENT {
                        true => Ok(()),
                        false => crate::agents::notices::file_a_notice(&self.layout, &self.agent, &why, self.policy),
                    };
                    match filed {
                        Ok(()) => { notified.insert(why.clone()); }
                        Err(error) => log.error(&format!("The waiting-work recovery notice could not be filed for `{}`: {error}", shown(&self.agent))),
                    }
                }
                *fault = Some(why);
                Vec::new()
            }
        }
    }

    fn hold_what_was_left(&self, left: Vec<Job>, log: &DaemonLog) -> Vec<(u64, Job)> {
        let mut held = self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut ids = Vec::new();
        for job in left {
            if let Some((id, existing)) = held.1.iter().find(|(_, existing)| existing.request_id == job.request_id) {
                ids.push((*id, existing.clone()));
                continue;
            }
            held.0 += 1;
            let id = held.0;
            held.1.push((id, job.clone()));
            ids.push((id, job));
        }
        if !ids.is_empty() {
            self.write_down(&held.1, log);
        }
        ids
    }

    fn hold_durable(&self, job: &Job, log: &DaemonLog) -> Option<(u64, Job)> {
        let mut held = self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((id, existing)) = held.1.iter().find(|(_, existing)| (job.update_id.is_some() && existing.update_id == job.update_id)
            || (job.slack_event_id.is_some() && existing.slack_event_id == job.slack_event_id)) {
            return self.write_down(&held.1, log).then(|| (*id, existing.clone()));
        }
        held.0 += 1;
        let id = held.0;
        held.1.push((id, job.clone()));
        if self.write_down(&held.1, log) { Some((id, job.clone())) } else {
            held.1.retain(|(candidate, _)| *candidate != id);
            None
        }
    }

    fn waiting_in(&self, conversation: &str) -> usize {
        self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).1.iter().filter(|(_, held)| held.conversation == conversation && !held.in_progress).count()
    }

    fn hold_message(&self, job: &Job, log: &DaemonLog) -> Option<u64> {
        self.hold_durable(job, log).map(|(id, _)| id)
    }

    fn active_record(&self) -> Self {
        let mut active = self.clone();
        active.path = self.path.with_extension("active.json");
        active.jobs = self.in_flight.clone();
        active
    }

    fn recover_jobs(&self, log: &DaemonLog) -> Vec<(u64, Job)> {
        let queued = self.left_by_a_stopped_daemon(log);
        if self.recovery_fault.lock().unwrap_or_else(|why| why.into_inner()).is_some() { return Vec::new(); }
        let mut left = self.hold_what_was_left(queued, log);
        let active = self.active_record();
        let mut interrupted = active.left_by_a_stopped_daemon(log);
        if self.recovery_fault.lock().unwrap_or_else(|why| why.into_inner()).is_some() { return Vec::new(); }
        for job in &mut interrupted { job.in_progress = true; }
        let mut interrupted = active.hold_what_was_left(interrupted, log);
        let receipts: std::collections::HashSet<_> = interrupted.iter().map(|(_, job)| job.request_id.clone()).collect();
        if left.iter().any(|(_, job)| receipts.contains(&job.request_id)) {
            let mut held = self.jobs.lock().unwrap_or_else(|why| why.into_inner());
            let keep: Vec<_> = held.1.iter().filter(|(_, job)| !receipts.contains(&job.request_id)).cloned().collect();
            if !self.write_down(&keep, log) {
                *self.recovery_fault.lock().unwrap_or_else(|why| why.into_inner()) = Some(format!("Interrupted work could not be separated from {}. The operator can repair its write permissions; recovery will retry before any saved work runs.", self.path.display()));
                return Vec::new();
            }
            held.1 = keep;
            left.retain(|(_, job)| !receipts.contains(&job.request_id));
        }
        interrupted.extend(left);
        interrupted
    }

    fn began(&self, id: u64, log: &DaemonLog) -> bool {
        if id == 0 { return true; }
        let mut held = self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some((_, job)) = held.1.iter().find(|(waiting, _)| *waiting == id) else {
            log.error("The platform turn was not started because its durable message was missing. The operator can inspect the daemon log and repair the waiting-message file before retrying.");
            return false;
        };
        let mut running = job.clone();
        running.in_progress = true;
        let active = self.active_record();
        let mut in_flight = active.jobs.lock().unwrap_or_else(|why| why.into_inner());
        in_flight.1.retain(|(_, held)| held.request_id != running.request_id);
        in_flight.0 += 1;
        let active_id = in_flight.0;
        in_flight.1.push((active_id, running));
        if !active.write_down(&in_flight.1, log) { in_flight.1.retain(|(key, _)| *key != active_id); return false; }
        let keep: Vec<_> = held.1.iter().filter(|(waiting, _)| *waiting != id).cloned().collect();
        if !self.write_down(&keep, log) {
            in_flight.1.retain(|(_, running)| running.request_id != job.request_id);
            active.write_down(&in_flight.1, log);
            return false;
        }
        held.1 = keep;
        true
    }

    fn ready_reply(&self, job: &Job, reply: &Answer, log: &DaemonLog) -> bool {
        let active = self.active_record();
        let mut held = active.jobs.lock().unwrap_or_else(|why| why.into_inner());
        let Some((_, running)) = held.1.iter_mut().find(|(_, running)| running.request_id == job.request_id) else { return false; };
        running.completed_reply = Some(reply.clone());
        active.write_down(&held.1, log)
    }

    fn finished(&self, job: &Job, log: &DaemonLog) {
        let active = self.active_record();
        let mut held = active.jobs.lock().unwrap_or_else(|why| why.into_inner());
        held.1.retain(|(_, running)| running.request_id != job.request_id);
        active.write_down(&held.1, log);
    }

    #[cfg(test)]
    fn started(&self, id: u64, log: &DaemonLog) { self.discard_queued(id, log); }

    fn discard_queued(&self, id: u64, log: &DaemonLog) {
        if id == 0 { return; }
        let mut held = self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        held.1.retain(|(waiting, _)| *waiting != id);
        self.write_down(&held.1, log);
    }

    fn write_down(&self, jobs: &[(u64, Job)], log: &DaemonLog) -> bool {
        if let Some(why) = self.recovery_fault.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_ref() {
            log.error(why);
            return false;
        }
        if !self.claim.was_taken() {
            log.error(&format!("{}: waiting messages remain with another reader or their claim could not be opened; this connector dispatched no new work. Repair the agent directory permissions if no connector owns it.", self.path.display()));
            return false;
        }
        let written = match jobs.is_empty() {
            true => match std::fs::remove_file(&self.path) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
                _ => Ok(()),
            },
            false => {
                let rows: Vec<serde_json::Value> = jobs
                    .iter()
                    .map(|(_, job)| serde_json::json!({"request_id":job.request_id,"in_progress":job.in_progress,"completed_reply":job.completed_reply.as_ref().map(Answer::record),"paused_at_receipt":job.paused_at_receipt,"update_id":job.update_id,"slack_event_id":job.slack_event_id,"conversation": job.conversation, "reply_to": job.reply_to, "text": job.text, "sender": job.sender, "files": job.files.iter().map(|file| serde_json::json!({"name": file.name, "bytes": file.bytes, "locator": file.locator})).collect::<Vec<_>>()}))
                    .collect();
                crate::storage::atomic::write_replace(
                    &self.path,
                    serde_json::Value::Array(rows).to_string().as_bytes(),
                    self.policy,
                    crate::storage::perms::Class::Data,
                )
            }
        };
        match written {
            Ok(()) => true,
            Err(err) => {
                log.error(&format!(
                    "{}: the messages waiting for an answer could not be recorded, so a restart now would lose them: {err}",
                    self.path.display()
                ));
                false
            }
        }
    }
}

const A_CHAT_TURN_WITHOUT_A_WORK_RECORD: &str = "Your message could not start because its saved work record could not be updated. The operator has the details in the daemon log. Check whether the message resumes before sending it again.";

const INTERRUPTED_CHAT_TURN: &str = "The previous turn was interrupted before completion could be confirmed. Your next message starts a fresh turn. The earlier work will not be replayed automatically.";

const CONVERSATION_IDLE: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Clone)]
struct Desk {
    layout: Layout,
    cwd: std::path::PathBuf,
    agent: String,
    declared_identity: String,
    bot: String,
    platform: connector::Platform,
    platform_policy: connector::PlatformPolicy,
    router: platform::Router,
    log: Arc<DaemonLog>,
    api_base_url: String,
    token: String,
    app_token: String,
    allowed_chat_ids: Vec<String>,
    allowed_user_ids: Vec<String>,
    signs: Signs,
}

struct Desks {
    desk: Desk,
    workers: std::collections::HashMap<String, Slot>,
    waiting: Waiting,
    left: Vec<(u64, Job)>,
}

impl Desks {
    fn new(desk: Desk, policy: Policy) -> Desks {
        let waiting = Waiting::for_the_desk(&desk.layout, &desk.agent, desk.platform, policy);
        let left = waiting.recover_jobs(&desk.log);
        Desks {
            desk,
            workers: std::collections::HashMap::new(),
            waiting,
            left,
        }
    }

    fn take_up_what_a_stopped_daemon_left(&mut self) {
        if !self.waiting.claim.was_taken() {
            let waiting = Waiting::for_the_desk(&self.desk.layout, &self.desk.agent, self.desk.platform, self.waiting.policy);
            if !waiting.claim.was_taken() { return; }
            self.left = waiting.recover_jobs(&self.desk.log);
            self.waiting = waiting;
        }
        let retry_recovery = self.waiting.recovery_fault.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).is_some();
        if retry_recovery {
            self.left = self.waiting.recover_jobs(&self.desk.log);
        }
        if self.left.is_empty() {
            return;
        }
        let left = std::mem::take(&mut self.left);
        for (_, job) in &left {
            self.desk.log.write(&format!(
                "{}: a message for `{}` from {} was still waiting when the daemon stopped and is answered now",
                self.desk.platform.as_str(),
                self.desk.agent,
                job.conversation
            ));
        }
        for job in left {
            self.hand_to_conversation(job);
        }
    }

    fn accept_update(&mut self, update_id: i64, mut job: Job, taken: &mut UpdatesTaken) -> bool {
        if taken.already(update_id) { return !taken.unavailable.get() && !taken.unread.get(); }
        if self.asks_for_the_status(&job) {
            let took = taken.take(update_id, &self.desk.log);
            if took { self.answer_the_status(&job); }
            return took;
        }
        if self.turned_away(&job) { return taken.take(update_id, &self.desk.log); }
        job.update_id = Some(update_id);
        job.paused_at_receipt |= crate::agents::index::state_of(&self.desk.layout, &self.desk.agent).is_ok_and(|state| state == crate::agents::lifecycle::State::Paused);
        let Some(held) = self.waiting.hold_durable(&job, &self.desk.log) else { return false; };
        if !taken.take(update_id, &self.desk.log) { return false; }
        self.hand_to_conversation(held);
        true
    }

    fn turned_away(&self, job: &Job) -> bool {
        let mut told = self.waiting.told_it_is_full.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.waiting.waiting_in(&job.conversation) < MOST_WAITING_PER_CHAT {
            told.remove(&job.conversation);
            return false;
        }
        let first = told.insert(job.conversation.clone());
        drop(told);
        self.desk.log.error(&format!(
            "{}: a message from conversation {} was not taken, because {MOST_WAITING_PER_CHAT} messages from it are already waiting, which is the most a conversation may have waiting; {}",
            self.desk.platform.as_str(), job.conversation,
            if first { "the person was told." } else { "the chat was already told, once, while it stays full." }
        ));
        if !first {
            return true;
        }
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => say_the_reply(&self.desk, &runtime, job, &Answer { text: A_CHAT_THAT_IS_FULL.to_string(), session: None, offers: Vec::new() }),
            Err(err) => self.desk.log.error(&format!("{}: the person whose message was not taken could not be told: no async runtime ({err})", self.desk.platform.as_str())),
        }
        true
    }

    fn dispatch(&mut self, mut job: Job) {
        if !self.waiting.claim.was_taken() {
            self.desk.log.error("A platform message was not dispatched because this connector does not own its waiting-message claim.");
            return;
        }
        if self.answered_with_the_status(&job) || self.turned_away(&job) {
            return;
        }
        job.paused_at_receipt |= crate::agents::index::state_of(&self.desk.layout, &self.desk.agent).is_ok_and(|state| state == crate::agents::lifecycle::State::Paused);
        if self.waiting.claim.was_taken() && self.waiting.recovery_fault.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).is_some() {
            self.hand_to_conversation((0, job));
            return;
        }
        let Some(id) = self.waiting.hold_message(&job, &self.desk.log) else { return; };
        self.hand_to_conversation((id, job));
    }

    fn hold_slack_event(&mut self, event_id: &str, mut job: Job, taken: &slack::EventsTaken) -> Result<Option<(u64, Job)>, String> {
        if !self.waiting.claim.was_taken() { return Err("this connector does not own its waiting-message claim".into()); }
        if taken.contains_event(event_id)? { return Ok(None); }
        if self.asks_for_the_status(&job) {
            if taken.first_time(event_id)? { self.answer_the_status(&job); }
            return Ok(None);
        }
        if self.turned_away(&job) {
            return Ok(None);
        }
        job.slack_event_id = Some(event_id.to_string());
        job.paused_at_receipt |= crate::agents::index::state_of(&self.desk.layout, &self.desk.agent).is_ok_and(|state| state == crate::agents::lifecycle::State::Paused);
        let held = self.waiting.hold_durable(&job, &self.desk.log).ok_or_else(|| "the waiting message could not be recorded".to_string())?;
        if !taken.first_time(event_id)? { return Ok(None); }
        Ok(Some(held))
    }

    fn asks_for_the_status(&self, job: &Job) -> bool {
        asks_for(&self.desk, job, A_STATUS)
            && !super::devices::locked_down(self.desk.layout.root())
            && !crate::agents::index::state_of(&self.desk.layout, &self.desk.agent).is_ok_and(|state| state == crate::agents::lifecycle::State::Paused)
    }

    fn answered_with_the_status(&self, job: &Job) -> bool {
        let asked = self.asks_for_the_status(job);
        if asked { self.answer_the_status(job); }
        asked
    }

    fn answer_the_status(&self, job: &Job) {
        if !self.desk.signs.status_may_be_said(&job.conversation, std::time::Instant::now()) {
            self.desk.log.write(&format!("{}: /status in conversation {} came within {} s of the last one there, so it is not answered again", self.desk.platform.as_str(), job.conversation, STATUS_AT_MOST_EVERY.as_secs()));
            return;
        }
        let waiting = self.waiting.waiting_in(&job.conversation);
        let (desk, job, platform, conversation) = (self.desk.clone(), job.clone(), self.desk.platform.as_str(), job.conversation.clone());
        let spawned = std::thread::Builder::new().name(format!("{}-status", desk.platform.as_str())).spawn(move || {
            match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => say_the_reply(&desk, &runtime, &job, &Answer { text: the_status(&desk, &job.conversation, waiting), session: None, offers: Vec::new() }),
                Err(err) => desk.log.error(&format!("{}: /status in conversation {} was not answered: no async runtime ({err})", desk.platform.as_str(), job.conversation)),
            }
        });
        if let Err(err) = spawned {
            self.desk.log.error(&format!("{platform}: /status in conversation {conversation} was not answered: {err}"));
        }
    }

    fn hand_to_conversation(&mut self, job: (u64, Job)) {
        let slot = self
            .workers
            .entry(job.1.conversation.clone())
            .or_insert_with(|| Arc::new(std::sync::Mutex::new(None)));
        let mut held = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let job = match held.as_ref() {
            Some(sender) => match sender.send(job.clone()) {
                Ok(()) => {
                    if self.desk.signs.first_to_wait_behind(&job.1.conversation) {
                        say_it_waits(&self.desk, &job.1);
                    }
                    return;
                }
                Err(std::sync::mpsc::SendError(job)) => job,
            },
            None => job,
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        let desk = self.desk.clone();
        let waiting = self.waiting.clone();
        let slot_for_worker = Arc::clone(slot);
        std::thread::spawn(move || work(desk, receiver, slot_for_worker, waiting));
        let _ = sender.send(job);
        *held = Some(sender);
    }

    fn close(&mut self) {
        for slot in self.workers.values() {
            *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        }
        self.workers.clear();
    }
}

fn work(desk: Desk, jobs: std::sync::mpsc::Receiver<(u64, Job)>, slot: Slot, waiting: Waiting) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        desk.log.error(&format!(
            "{}: a conversation worker could not start an async runtime",
            desk.platform.as_str()
        ));
        return;
    };
    let broker = super::perm::Broker::new();
    let reach = super::platform_asks::Reach {
        platform: desk.platform,
        api_base_url: desk.api_base_url.clone(),
        token: desk.token.clone(),
        app_token: desk.app_token.clone(),
    };
    loop {
        let (id, job) = match jobs.recv_timeout(CONVERSATION_IDLE) {
            Ok(job) => job,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let mut held = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                match jobs.try_recv() {
                    Ok(job) => {
                        drop(held);
                        job
                    }
                    Err(_) => {
                        *held = None;
                        return;
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let _entry = super::registry::Registry::in_this_process(desk.layout.root()).map(|registry| registry.admit());
        if job.in_progress {
            recover_notice_on_worker(&desk, &runtime, &waiting, &job);
            continue;
        }
        if id == 0 {
            let _ = super::platform_asks::send_plain(&reach, &job.reply_to, A_CHAT_TURN_WITHOUT_A_WORK_RECORD);
            continue;
        }
        let mut telegram_claim = None;
        if let Some(update_id) = job.update_id {
            let mut taken = UpdatesTaken::for_the_agent(&desk.layout, &desk.agent, Policy::configured_for_operator(), &desk.log);
            let claimed = taken.already(update_id);
            if taken.unavailable.get() || taken.unread.get() || (!claimed && !taken.take(update_id, &desk.log)) {
                desk.log.error(&format!("Telegram update {update_id} remains in the durable work record because its claim could not be read or written; the operator must repair {} and restart the connector.", desk.layout.agents().join(&desk.agent).join("telegram-updates-taken.sqlite").display()));
                continue;
            }
            match taken.begin_work(update_id) {
                Ok(true) => {},
                Ok(false) => { waiting.discard_queued(id, &desk.log); continue; },
                Err(why) => {
                    desk.log.error(&format!("Telegram update {update_id} remains in the durable work record because starting it could not be recorded: {why}. The operator must repair agents/{}/telegram-updates-taken.sqlite and restart the connector.", shown(&desk.agent)));
                    continue;
                }
            }
            telegram_claim = Some((taken, update_id));
        }
        if let Some(event_id) = job.slack_event_id.as_deref() {
            let claimed = (|| -> Result<bool, String> {
                let taken = slack::EventsTaken::open_event_record(&desk.layout, &desk.agent, waiting.policy)?;
                if !taken.contains_event(event_id)? { taken.first_time(event_id)?; }
                taken.claim_event_work(event_id)
            })();
            match claimed {
                Ok(true) => {},
                Ok(false) => { waiting.discard_queued(id, &desk.log); continue; },
                Err(why) => {
                    desk.log.error(&format!("Slack event {event_id} remains waiting because starting it could not be recorded: {why}. {SLACK_EVENTS_REPAIR}"));
                    continue;
                }
            }
        }
        if !waiting.began(id, &desk.log) {
            if let Some((taken, update_id)) = telegram_claim && let Err(why) = taken.release_work(update_id) {
                desk.log.error(&format!("Telegram update {update_id}: its unstarted claim could not be returned: {why}. The operator repairs the update database before restarting."));
            }
            if let Some(event_id) = job.slack_event_id.as_deref() {
                let released = slack::EventsTaken::open_event_record(&desk.layout, &desk.agent, waiting.policy).and_then(|taken| taken.release_event_work(event_id));
                if let Err(why) = released { desk.log.error(&format!("Slack event {event_id}: its unstarted claim could not be returned: {why}. {SLACK_EVENTS_REPAIR}")); }
            }
            let _ = super::platform_asks::send_plain(&reach, &job.reply_to, A_CHAT_TURN_WITHOUT_A_WORK_RECORD);
            continue;
        }
        let chat_is_held = super::devices::locked_down(desk.layout.root())
            || job.paused_at_receipt
            || crate::agents::index::state_of(&desk.layout, &desk.agent).is_ok_and(|state| state == crate::agents::lifecycle::State::Paused);
        if !chat_is_held && asks_for_a_new_conversation(&desk, &job) {
            let reply = a_new_conversation(&desk.layout, &desk.agent, desk.platform, &job.conversation, &desk.log);
            if waiting.ready_reply(&job, &reply, &desk.log) { send_the_reply(&desk, &runtime, &job, &reply); waiting.finished(&job, &desk.log); }
            continue;
        }
        if !chat_is_held && !question_answer_belongs_to_its_asker(&desk, &job) {
            let reply = Answer { text: "This question is waiting for the person who asked it. They can reply here to continue; a new conversation can be started with /new.".into(), session: None, offers: Vec::new() };
            if waiting.ready_reply(&job, &reply, &desk.log) { send_the_reply(&desk, &runtime, &job, &reply); waiting.finished(&job, &desk.log); }
            continue;
        }
        let ticker = (!chat_is_held).then(|| Ticker::start(&desk, &job, &broker));
        let private_chat = super::platform_pairing::owner_matches(desk.layout.root(), desk.platform, &job.conversation, job.sender.as_deref());
        let owner_asked = crate::config::load_for_the_daemon(desk.layout.root()).ok().is_some_and(|held| connector::the_owner_is_asked_here(&connector::PlatformPolicy::from_config(Some(&held)), private_chat));
        let asks = (desk.platform_policy.allow_permission_prompts || private_chat).then(|| {
            let config = crate::config::load_for_cwd(&desk.cwd).ok();
            let announcer = super::platform_asks::ToThePlatform {
                reach: reach.clone(),
                conversation: job.conversation.clone(),
                reply_to: job.reply_to.clone(),
                broker: broker.clone(),
                redactor: crate::sandbox::redaction::from_config(config.as_ref()),
                log: Arc::clone(&desk.log),
                window: crate::session::turn::the_window_when_nobody_watches(crate::session::turn::question_window(config.as_ref())),
                owner_asked,
            };
            if desk.platform_policy.allow_permission_prompts || owner_asked {
                broker.announce_to(Arc::new(announcer));
            } else {
                broker.announce_to(Arc::new(super::platform_asks::MemorySaves(announcer)));
            }
            &broker
        });
        let arrived = || the_files_sent(&desk, &runtime, &job);
        let _owner = super::platform_pairing::owner_scope(desk.layout.root(), desk.platform, &job.conversation, job.sender.as_deref());
        let reply = answer(
            &desk.layout,
            &desk.cwd,
            &desk.agent,
            &desk.declared_identity,
            desk.platform,
            &job.conversation,
            &job.text,
            desk.platform_policy,
            &desk.router,
            &desk.log,
            job.paused_at_receipt,
            asks,
            &arrived,
        );
        drop(ticker);
        if !remember_the_question_asker(&desk, &job, &reply) || !waiting.ready_reply(&job, &reply, &desk.log) {
            desk.log.error("The platform answer was kept in its session but its delivery record could not be saved. The operator repairs the data directory before restarting; no reply was sent from an unrecorded delivery.");
            continue;
        }
        send_the_reply(&desk, &runtime, &job, &reply);
        waiting.finished(&job, &desk.log);
    }
}

fn parked_chat_question(layout: &Layout, session: &str) -> Result<Option<u64>, String> {
    let read = crate::storage::atomic::read_lines(&layout.session_events(session)).map_err(|why| why.to_string())?;
    if read.torn_tail { return Err("the session has an incomplete event record".into()); }
    let mut question = None;
    for line in read.lines {
        let event = crate::events::Event::from_json(&line).map_err(|why| why.to_string())?;
        if matches!(event.event_type.as_str(), "user_msg" | "model_turn" | "session_end") { question = None; }
        if event.event_type == "call_notice" && event.payload.get("kind").and_then(serde_json::Value::as_str) == Some("chat_question") { question = Some(event.seq); }
    }
    Ok(question)
}

fn remember_the_question_asker(desk: &Desk, job: &Job, reply: &Answer) -> bool {
    if connector::conversation_is_private(desk.platform, &job.conversation) { return true; }
    let Some(session) = &reply.session else { return true; };
    let kept = (|| -> Result<(), String> {
        let Some(seq) = parked_chat_question(&desk.layout, session)? else { return Ok(()); };
        let owner = serde_json::json!({"question_seq":seq,"platform":desk.platform.as_str(),"conversation":job.conversation,"sender":job.sender});
        crate::storage::atomic::write_replace(&desk.layout.session(session).join("platform-question-owner.json"), owner.to_string().as_bytes(), Policy::configured_for_operator(), crate::storage::perms::Class::Private).map_err(|why| why.to_string())
    })();
    if let Err(why) = kept { desk.log.error(&format!("The chat question's authenticated asker could not be recorded for {session}: {why}. The operator repairs the session directory before retrying.")); return false; }
    true
}

fn question_answer_for_session(layout: &Layout, platform: connector::Platform, job: &Job, session: &str) -> Result<bool, String> {
    let Some(seq) = parked_chat_question(layout, session)? else { return Ok(true); };
    let path = layout.session(session).join("platform-question-owner.json");
    let bytes = match crate::storage::atomic::read_regular(&path) {
        Ok(bytes) => bytes,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(why) => return Err(why.to_string()),
    };
    let owner: serde_json::Value = serde_json::from_slice(&bytes).map_err(|why| why.to_string())?;
    Ok(owner["question_seq"].as_u64() == Some(seq)
        && owner["platform"].as_str() == Some(platform.as_str())
        && owner["conversation"].as_str() == Some(job.conversation.as_str())
        && job.sender.as_deref().filter(|sender| !sender.is_empty()).is_some_and(|sender| owner["sender"].as_str() == Some(sender)))
}

fn question_answer_belongs_to_its_asker(desk: &Desk, job: &Job) -> bool {
    if connector::conversation_is_private(desk.platform, &job.conversation) { return true; }
    let Ok(Some(binding)) = crate::agents::index::binding_for(&desk.layout, &desk.agent, desk.platform.as_str(), &job.conversation) else { return true; };
    match question_answer_for_session(&desk.layout, desk.platform, job, &binding.session) {
        Ok(allowed) => allowed,
        Err(why) => { desk.log.error(&format!("The group question's asker could not be verified for {}: {why}. No message was submitted to the model. The operator repairs the session record, or the chat starts a new conversation with /new.", binding.session)); false },
    }
}

fn close_parked_chat_question(layout: &Layout, session: &str) -> Result<(), String> {
    if parked_chat_question(layout, session)?.is_none() { return Ok(()); }
    if let Some(registry) = super::registry::Registry::in_this_process(layout.root()) && registry.require_live(session).is_ok() {
        registry.end(session)?;
        return Ok(());
    }
    let mut held = crate::session::live::LiveSession::resume(layout, Policy::configured_for_operator(), 4096, session)?;
    held.end(crate::session::state::State::Killed, crate::session::state::Reason::OperatorEnd).map_err(|why| why.to_string())
}

fn recover_notice_on_worker(desk: &Desk, runtime: &tokio::runtime::Runtime, waiting: &Waiting, job: &Job) {
    let reach = super::platform_asks::Reach { platform: desk.platform, api_base_url: desk.api_base_url.clone(), token: desk.token.clone(), app_token: desk.app_token.clone() };
    let text = job.completed_reply.as_ref().map(|reply| reply.text.as_str()).unwrap_or(INTERRUPTED_CHAT_TURN);
    match retry_recovery_reply(|| super::platform_asks::send_plain(&reach, &job.reply_to, text), std::thread::sleep) {
        Ok(()) => {
            if let Some(reply) = &job.completed_reply && let Some(session) = &reply.session { send_the_offers(desk, runtime, job, session, &reply.offers); }
            waiting.finished(job, &desk.log);
        }
        Err(last) => desk.log.error(&format!("The recovery reply to {} failed after three attempts: {last}. Its record is retained. The operator repairs the connection and restarts the daemon to retry delivery; the earlier work is not replayed.", job.conversation)),
    }
}

fn retry_recovery_reply(mut send: impl FnMut() -> Result<(), String>, mut pause: impl FnMut(std::time::Duration)) -> Result<(), String> {
    let mut last = String::new();
    for attempt in 0..3 {
        match send() { Ok(()) => return Ok(()), Err(why) => last = why }
        if attempt < 2 { pause(std::time::Duration::from_secs(1 << attempt)); }
    }
    Err(last)
}

pub const A_NEW_CONVERSATION: &str = "/new";

fn asks_for_a_new_conversation(desk: &Desk, job: &Job) -> bool {
    asks_for(desk, job, A_NEW_CONVERSATION)
}

fn asks_for(desk: &Desk, job: &Job, command: &str) -> bool {
    let this_bot = [desk.declared_identity.as_str(), desk.bot.as_str()].into_iter().filter_map(|named| named.strip_prefix('@')).find(|named| !named.is_empty());
    let Some(said) = the_senders_own_words(desk.platform, job.sender.as_deref(), &job.text) else { return false };
    let said = said.trim();
    job.files.is_empty()
        && (said == command
            || (desk.platform == connector::Platform::Telegram
                && said.strip_prefix(command).and_then(|rest| rest.strip_prefix('@')).is_some_and(|named| this_bot.is_some_and(|bot| bot.eq_ignore_ascii_case(named)))))
}

fn the_senders_own_words<'a>(platform: connector::Platform, sender: Option<&str>, text: &'a str) -> Option<&'a str> {
    const SAID_HERE: &str = "WORDSSAIDHERE";
    let wrapped = connector::platform_message_data(platform, sender, SAID_HERE);
    let (before, after) = wrapped.split_once(SAID_HERE)?;
    what_the_chat_fence_holds(text).unwrap_or(text).strip_prefix(before)?.strip_suffix(after)
}

fn what_the_chat_fence_holds(fenced: &str) -> Option<&str> {
    use crate::security::injection::{Origin, fence};
    let an_id = |id: &str| id.len() == 64 && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    let (id, opened) = fenced.strip_prefix(&format!("<untrusted origin=\"{}\" id=\"", Origin::Platform.as_str()))?.split_once("\">\n")?;
    let (held, _) = opened.rsplit_once(&format!("\n</untrusted id=\"{id}\">\n")).filter(|_| an_id(id))?;
    let fresh = fence(Origin::Platform, held);
    let fresh_id = fresh.split_once(" id=\"")?.1.split_once('"')?.0;
    (an_id(fresh_id) && fresh.replace(fresh_id, id) == fenced).then_some(held)
}

fn a_new_conversation(layout: &Layout, agent: &str, platform: connector::Platform, conversation: &str, log: &DaemonLog) -> Answer {
    let name = platform.as_str();
    if let Ok(Some(binding)) = crate::agents::index::binding_for(layout, agent, name, conversation)
        && let Err(why) = close_parked_chat_question(layout, &binding.session)
    {
        log.error(&format!("{name}: /new could not close the parked question in {}: {why}. The operator repairs the session record before retrying /new.", binding.session));
        return Answer { text: "The earlier question could not be closed, so this conversation was kept. The operator has the details in the daemon log; send /new again once it is repaired.".into(), session: None, offers: Vec::new() };
    }
    let text = match crate::agents::index::unbind_conversation(layout, agent, &platform::Conversation::new(name, conversation), Policy::default()) {
        Ok(Some(session)) => {
            log.write(&format!("{name}: conversation {conversation} asked for a new conversation with {A_NEW_CONVERSATION}; it is no longer tied to session {session}"));
            format!("Started a new conversation. Your next message here opens a new session; the earlier one, {session}, is kept.")
        }
        Ok(None) => {
            log.write(&format!("{name}: conversation {conversation} asked for a new conversation with {A_NEW_CONVERSATION}; it was tied to no session"));
            "Started a new conversation. Your next message here opens a new session.".to_string()
        }
        Err(why) => {
            log.error(&format!("{name}: conversation {conversation} asked for a new conversation with {A_NEW_CONVERSATION}, and the agent index refused it: {why}"));
            crate::agents::chat_words::A_NEW_CONVERSATION_WAS_REFUSED.to_string()
        }
    };
    Answer { text, session: None, offers: Vec::new() }
}

fn the_files_sent(desk: &Desk, runtime: &tokio::runtime::Runtime, job: &Job) -> Vec<connector::Arrived> {
    let files = &job.files;
    if files.is_empty() {
        return Vec::new();
    }
    if !connector::an_allowed_person(desk.platform, &desk.allowed_chat_ids, &desk.allowed_user_ids, &job.conversation, job.sender.as_deref()) {
        desk.log.write(&format!("{}: {} file(s) in conversation {} were not fetched: the sender is not on the allowed list", desk.platform.as_str(), files.len(), job.conversation));
        return vec![connector::Arrived { name: String::new(), held: Err(connector::SENDER_NOT_ALLOWED.to_string()) }];
    }
    let most = connector::most_bytes_kept_from_one_file();
    let room = crate::daemon::sessionctl::MOST_ATTACHMENT_BYTES_IN_A_SESSION;
    let mut fetched = 0u64;
    files
        .iter()
        .map(|file| {
            let held = match file.bytes {
                Some(bytes) if bytes > most => Err(format!("it is {bytes} bytes, and a session keeps at most {most} bytes from one file")),
                _ if fetched >= room => Err(format!("the files before it already fill the {room} bytes a session keeps")),
                _ => match desk.platform {
                    connector::Platform::Telegram => Api::new(&desk.api_base_url, &desk.token, FILE_WAIT).and_then(|api| runtime.block_on(api.fetch(&file.locator, most))),
                    connector::Platform::Discord => discord::Api::new(&desk.api_base_url, &desk.token, FILE_WAIT).and_then(|api| runtime.block_on(api.fetch(&file.locator, most))),
                    connector::Platform::Slack => slack::Api::new(&desk.api_base_url, &desk.token, &desk.app_token, FILE_WAIT).and_then(|api| runtime.block_on(api.fetch(&file.locator, most))),
                },
            };
            if let Ok(bytes) = &held {
                fetched = fetched.saturating_add(bytes.len() as u64);
            }
            if let Err(why) = &held {
                desk.log.error(&format!("{}: a file sent to `{}` was not fetched: {why}", desk.platform.as_str(), shown(&desk.agent)));
            }
            connector::Arrived { name: file.name.clone(), held }
        })
        .collect()
}

const FILE_WAIT: std::time::Duration = std::time::Duration::from_secs(300);

fn send_an_offer(desk: &Desk, runtime: &tokio::runtime::Runtime, job: &Job, session: &str, offer: &str, caption: Option<&str>) -> Result<(), String> {
    let (mut file, name, media_type) = super::files::offered_unread(desk.layout.root(), session, offer)?;
    let length = file.metadata().map_err(|why| why.to_string())?.len();
    let most = connector::most_file_bytes(desk.platform);
    let to = job.reply_to.as_str();
    if length > most {
        let said = connector::too_large_to_send(desk.platform, &name, length, session);
        return match desk.platform {
            connector::Platform::Telegram => Api::new(&desk.api_base_url, &desk.token, FILE_WAIT).and_then(|api| runtime.block_on(api.send(to, &said))),
            connector::Platform::Discord => discord::Api::new(&desk.api_base_url, &desk.token, FILE_WAIT).and_then(|api| runtime.block_on(api.send(to, &said))),
            connector::Platform::Slack => slack::Api::new(&desk.api_base_url, &desk.token, &desk.app_token, FILE_WAIT).and_then(|api| runtime.block_on(api.send(to, &said))),
        }
        .map(|_| ());
    }
    let sendable = super::files::refuse_a_held_key(&mut file)?.map_or(length, |read| read.min(length));
    match desk.platform {
        connector::Platform::Telegram => {
            let api = Api::new(&desk.api_base_url, &desk.token, FILE_WAIT)?;
            if let Some(caption) = caption { runtime.block_on(api.send(to, caption))?; }
            runtime.block_on(api.send_file(to, &name, &media_type, &connector::read_within(crate::sandbox::redaction::HeldKeyGuard::around(std::io::Read::take(file, sendable)), most)?))
        }
        connector::Platform::Discord => {
            let api = discord::Api::new(&desk.api_base_url, &desk.token, FILE_WAIT)?;
            if let Some(caption) = caption { runtime.block_on(api.send(to, caption))?; }
            runtime.block_on(api.send_file(to, &name, &media_type, &connector::read_within(crate::sandbox::redaction::HeldKeyGuard::around(std::io::Read::take(file, sendable)), most)?))
        }
        connector::Platform::Slack => {
            let api = slack::Api::new(&desk.api_base_url, &desk.token, &desk.app_token, FILE_WAIT)?;
            if let Some(caption) = caption { runtime.block_on(api.send(to, caption))?; }
            runtime.block_on(api.send_file(to, &name, crate::sandbox::redaction::HeldKeyGuard::around(std::io::Read::take(file, sendable)), sendable))
        }
    }
}

fn say_a_file_waits(desk: &Desk, runtime: &tokio::runtime::Runtime, job: &Job, session: &str, offer: &str) -> Result<(), String> {
    let (_, name, _) = super::files::offered_unread(desk.layout.root(), session, offer)?;
    let said = connector::a_file_waits_on_the_dashboard(&name, session);
    let to = job.reply_to.as_str();
    match desk.platform {
        connector::Platform::Telegram => Api::new(&desk.api_base_url, &desk.token, FILE_WAIT).and_then(|api| runtime.block_on(api.send(to, &said))),
        connector::Platform::Discord => discord::Api::new(&desk.api_base_url, &desk.token, FILE_WAIT).and_then(|api| runtime.block_on(api.send(to, &said))),
        connector::Platform::Slack => slack::Api::new(&desk.api_base_url, &desk.token, &desk.app_token, FILE_WAIT).and_then(|api| runtime.block_on(api.send(to, &said))),
    }
    .map(|_| ())
}

fn send_the_reply(desk: &Desk, runtime: &tokio::runtime::Runtime, job: &Job, answer: &Answer) {
    if let Some(session) = &answer.session {
        send_the_offers(desk, runtime, job, session, &answer.offers);
    }
    say_the_reply(desk, runtime, job, answer);
}

fn send_the_offers(desk: &Desk, runtime: &tokio::runtime::Runtime, job: &Job, session: &str, offers: &[(String, Option<String>)]) {
    let attached = connector::conversation_is_private(desk.platform, &job.conversation)
        && connector::an_allowed_person(desk.platform, &desk.allowed_chat_ids, &desk.allowed_user_ids, &job.conversation, job.sender.as_deref());
    for (offer, caption) in offers {
        let sent = match attached {
            true => send_an_offer(desk, runtime, job, session, offer, caption.as_deref()),
            false => say_a_file_waits(desk, runtime, job, session, offer),
        };
        if let Err(why) = sent {
            let name = desk.platform.as_str();
            desk.log.error(&format!("{name}: the file offered as {offer} in session {session} did not reach {}: {why}", job.reply_to));
            tell_the_operator(
                &desk.layout,
                &desk.cwd,
                &desk.agent,
                &format!("the file offered as {offer} in session {session} did not reach {name} conversation {}: {why}. Download it from the dashboard.", job.reply_to),
                &desk.log,
            );
        }
    }
}

fn say_the_reply(desk: &Desk, runtime: &tokio::runtime::Runtime, job: &Job, answer: &Answer) {
    let name = desk.platform.as_str();
    let reply = &match (&answer.session, crate::agents::chat_words::a_terminal_step_in(&answer.text)) {
        (None, Some(step)) => {
            desk.log.error(&format!("{name}: the answer to {} named {step}, which a person in a chat cannot use; it was sent without it", job.reply_to));
            crate::agents::chat_words::for_a_person_in_the_chat(&answer.text)
        }
        _ => answer.text.clone(),
    };
    let sent = match desk.platform {
            connector::Platform::Telegram => Api::new(
                &desk.api_base_url,
                &desk.token,
                std::time::Duration::from_secs(POLL_TIMEOUT_SEC + 10),
            )
            .and_then(|api| runtime.block_on(api.send(&job.reply_to, reply))),
            connector::Platform::Discord => discord::Api::new(
                &desk.api_base_url,
                &desk.token,
                std::time::Duration::from_secs(30),
            )
            .and_then(|api| runtime.block_on(api.send(&job.reply_to, reply))),
            connector::Platform::Slack => slack::Api::new(
                &desk.api_base_url,
                &desk.token,
                &desk.app_token,
                std::time::Duration::from_secs(30),
            )
            .and_then(|api| runtime.block_on(api.send(&job.reply_to, reply))),
        };
    if let Err(err) = sent {
        desk.log.error(&format!(
            "{name}: the reply to {} was not delivered: {err}",
            job.reply_to
        ));
        let read = answer.session.as_deref().map(where_the_operator_reads).unwrap_or_default();
        tell_the_operator(
            &desk.layout,
            &desk.cwd,
            &desk.agent,
            &format!("the reply to {name} conversation {} was not delivered: {err}.{read}", job.reply_to),
            &desk.log,
        );
    }
}


pub const A_STATUS: &str = "/status";

pub const STILL_WORKING: &str = "Still working on it.";

pub const BACK_AND_ANSWERING: &str = "Back online: messages in this chat are answered again.";

pub const CHAT_PACE_PROBE: &str = "RESOLUTE_CHAT_PACE_MS";

const BACK_SAID_AT_MOST_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);

const A_MODEL_CHECK_HOLDS_FOR: std::time::Duration = std::time::Duration::from_secs(60);

const A_SIGNAL_MAY_TAKE: std::time::Duration = std::time::Duration::from_secs(10);

const A_LINE_MAY_TAKE: std::time::Duration = std::time::Duration::from_secs(30);

const A_SIGNAL_ON_THE_WIRE_MAY_FINISH_WITHIN: std::time::Duration = std::time::Duration::from_millis(750);

const STATUS_AT_MOST_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

pub const BACK_SAID_FILE: &str = "chat-back-said.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pace {
    typing: std::time::Duration,
    still: std::time::Duration,
    long: std::time::Duration,
}

impl Pace {
    fn for_the(platform: connector::Platform) -> Pace {
        Pace::chosen(platform, std::env::var(CHAT_PACE_PROBE).ok().as_deref(), cfg!(debug_assertions))
    }

    fn chosen(platform: connector::Platform, probe: Option<&str>, probe_is_read: bool) -> Pace {
        let typing = match platform {
            connector::Platform::Telegram => std::time::Duration::from_secs(4),
            connector::Platform::Discord | connector::Platform::Slack => std::time::Duration::from_secs(8),
        };
        let usual = Pace { typing, still: std::time::Duration::from_secs(2 * 60), long: std::time::Duration::from_secs(10 * 60) };
        probe.filter(|_| probe_is_read).and_then(Pace::read).unwrap_or(usual)
    }

    fn read(raw: &str) -> Option<Pace> {
        let millis: Vec<u64> = raw.split(',').map(|part| part.trim().parse().ok()).collect::<Option<_>>()?;
        let [typing, still, long] = millis[..] else { return None };
        let at = std::time::Duration::from_millis;
        (typing > 0 && still > 0 && long >= still).then(|| Pace { typing: at(typing), still: at(still), long: at(long) })
    }
}

#[derive(Clone)]
struct Signs {
    turns: Arc<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>>,
    pace: Pace,
    stop: Arc<AtomicBool>,
    typing_refused: Arc<AtomicBool>,
    status_said: Arc<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>>,
    told_waiting: Arc<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>>,
}

impl Signs {
    fn new(platform: connector::Platform, stop: &Arc<AtomicBool>) -> Signs {
        Signs { turns: Default::default(), pace: Pace::for_the(platform), stop: Arc::clone(stop), typing_refused: Default::default(), status_said: Default::default(), told_waiting: Default::default() }
    }

    fn running_since(&self, conversation: &str) -> Option<std::time::Instant> {
        self.turns.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(conversation).copied()
    }

    fn status_may_be_said(&self, conversation: &str, now: std::time::Instant) -> bool {
        let mut said = self.status_said.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if said.get(conversation).is_some_and(|last| now.saturating_duration_since(*last) < STATUS_AT_MOST_EVERY) {
            return false;
        }
        said.insert(conversation.to_string(), now);
        true
    }

    fn first_to_wait_behind(&self, conversation: &str) -> bool {
        let Some(started) = self.running_since(conversation) else { return false };
        self.told_waiting.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(conversation.to_string(), started) != Some(started)
    }
}

struct Ticker {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    turns: Arc<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>>,
    told_waiting: Arc<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>>,
    conversation: String,
}

impl Ticker {
    fn start(desk: &Desk, job: &Job, broker: &super::perm::Broker) -> Ticker {
        let started = std::time::Instant::now();
        desk.signs.turns.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(job.conversation.clone(), started);
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let (held, reply_to, conversation, asking) = (desk.clone(), job.reply_to.clone(), job.conversation.clone(), broker.clone());
        let thread = std::thread::Builder::new()
            .name(format!("{}-signs", desk.platform.as_str()))
            .spawn(move || keep_the_chat_told(&held, &reply_to, &conversation, started, stopped, &asking));
        let thread = match thread {
            Ok(thread) => Some(thread),
            Err(err) => {
                desk.log.error(&format!("{}: conversation {} gets no typing signal for this message: {err}", desk.platform.as_str(), job.conversation));
                None
            }
        };
        Ticker { stop: Some(stop), thread, turns: Arc::clone(&desk.signs.turns), told_waiting: Arc::clone(&desk.signs.told_waiting), conversation: job.conversation.clone() }
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.turns.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&self.conversation);
        self.told_waiting.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&self.conversation);
    }
}

fn keep_the_chat_told(desk: &Desk, reply_to: &str, conversation: &str, started: std::time::Instant, mut stopped: tokio::sync::oneshot::Receiver<()>, asking: &super::perm::Broker) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
        desk.log.error(&format!("{}: conversation {conversation} gets no typing signal for this message: no async runtime", desk.platform.as_str()));
        return;
    };
    let pace = desk.signs.pace;
    let long_line = the_long_line(desk.platform, pace.long);
    runtime.block_on(async {
        let (mut said_still, mut said_long) = (false, false);
        let mut next = tokio::time::Instant::now();
        loop {
            tokio::select! {
                _ = &mut stopped => return,
                _ = tokio::time::sleep_until(next) => {}
            }
            next = tokio::time::Instant::now() + pace.typing;
            if desk.signs.stop.load(Ordering::SeqCst) {
                return;
            }
            if super::platform_asks::a_question_waits_on(asking) {
                continue;
            }
            let ran = started.elapsed();
            let line = if !said_long && ran >= pace.long {
                (said_still, said_long) = (true, true);
                Some(long_line.clone())
            } else if !said_still && ran >= pace.still {
                said_still = true;
                Some(STILL_WORKING.to_string())
            } else {
                None
            };
            if let Some(line) = line {
                let (held, to, about) = (desk.clone(), reply_to.to_string(), conversation.to_string());
                tokio::spawn(async move { say_a_line(&held, &to, &about, &line).await });
            }
            let typing = send_typing(desk, reply_to, conversation);
            tokio::pin!(typing);
            tokio::select! {
                _ = &mut stopped => {
                    let _ = tokio::time::timeout(A_SIGNAL_ON_THE_WIRE_MAY_FINISH_WITHIN, &mut typing).await;
                    return;
                }
                _ = &mut typing => {}
            }
        }
    });
}

fn the_long_line(platform: connector::Platform, long: std::time::Duration) -> String {
    match platform {
        connector::Platform::Slack => format!("This has been running for {} and is still going; the answer comes here when it is done.", how_long(long)),
        connector::Platform::Telegram | connector::Platform::Discord => format!("This has been running for {} and is still going. Send {A_STATUS} in this chat to see how it is doing.", how_long(long)),
    }
}

async fn send_typing(desk: &Desk, reply_to: &str, conversation: &str) {
    let sent = match desk.platform {
        connector::Platform::Telegram => match Api::new(&desk.api_base_url, &desk.token, A_SIGNAL_MAY_TAKE) {
            Ok(api) => api.typing(reply_to).await,
            Err(why) => Err(why),
        },
        connector::Platform::Discord => match discord::Api::new(&desk.api_base_url, &desk.token, A_SIGNAL_MAY_TAKE) {
            Ok(api) => api.typing(reply_to).await,
            Err(why) => Err(why),
        },
        connector::Platform::Slack => return,
    };
    match sent {
        Ok(()) => desk.signs.typing_refused.store(false, Ordering::SeqCst),
        Err(why) if !desk.signs.typing_refused.swap(true, Ordering::SeqCst) => desk.log.error(&format!(
            "{}: the typing signal for conversation {conversation} did not go through: {why}. Messages are answered as before; this is said once until a typing signal goes through again.",
            desk.platform.as_str()
        )),
        Err(_) => {}
    }
}

async fn say_a_line(desk: &Desk, reply_to: &str, conversation: &str, line: &str) {
    let sent = match desk.platform {
        connector::Platform::Telegram => match Api::new(&desk.api_base_url, &desk.token, A_LINE_MAY_TAKE) {
            Ok(api) => api.send(reply_to, line).await,
            Err(why) => Err(why),
        },
        connector::Platform::Discord => match discord::Api::new(&desk.api_base_url, &desk.token, A_LINE_MAY_TAKE) {
            Ok(api) => api.send(reply_to, line).await,
            Err(why) => Err(why),
        },
        connector::Platform::Slack => match slack::Api::new(&desk.api_base_url, &desk.token, &desk.app_token, A_LINE_MAY_TAKE) {
            Ok(api) => api.send(reply_to, line).await,
            Err(why) => Err(why),
        },
    };
    if let Err(why) = sent {
        desk.log.error(&format!("{}: conversation {conversation} was not told its message is still being worked on: {why}", desk.platform.as_str()));
    }
}

fn how_long(ran: std::time::Duration) -> String {
    let seconds = ran.as_secs();
    match (seconds / 3600, (seconds % 3600) / 60, seconds % 60) {
        (0, 0, seconds) => format!("{seconds} s"),
        (0, minutes, 0) => format!("{minutes} min"),
        (0, minutes, seconds) => format!("{minutes} min {seconds} s"),
        (hours, minutes, _) => format!("{hours} h {minutes} min"),
    }
}

fn the_status(desk: &Desk, conversation: &str, waiting: usize) -> String {
    let turn = match (desk.signs.running_since(conversation), waiting) {
        (Some(started), 0) => format!("Working on a message from this chat for {}.", how_long(started.elapsed())),
        (Some(started), 1) => format!("Working on a message from this chat for {}; one more from this chat waits after it.", how_long(started.elapsed())),
        (Some(started), more) => format!("Working on a message from this chat for {}; {more} more from this chat wait after it.", how_long(started.elapsed())),
        (None, 0) => "Not working on a message from this chat right now.".to_string(),
        (None, 1) => "One message from this chat is waiting and is answered next.".to_string(),
        (None, more) => format!("{more} messages from this chat are waiting and are answered in turn."),
    };
    format!("Connected to {}.\n{}\n{turn}", desk.platform.shown_name(), the_model_service(desk))
}

fn the_model_service(desk: &Desk) -> &'static str {
    use crate::cli::doctor::Reach;
    static LAST: std::sync::OnceLock<std::sync::Mutex<Option<(std::time::Instant, Reach)>>> = std::sync::OnceLock::new();
    let last = LAST.get_or_init(Default::default);
    let held = *last.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let reach = match held {
        Some((at, reach)) if at.elapsed() < A_MODEL_CHECK_HOLDS_FOR => reach,
        _ => {
            let Ok(config) = crate::config::load_for_cwd(&desk.cwd) else {
                return "The model service could not be checked, because the settings do not load.";
            };
            let reach = crate::cli::doctor::the_model_service_reach(&desk.layout, &config);
            *last.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((std::time::Instant::now(), reach));
            reach
        }
    };
    match reach {
        Reach::Reached => "The model service answers.",
        Reach::Slow => "The model service answers, slowly.",
        Reach::Failed => "The model service is not answering right now.",
        Reach::NothingToReach => "No model service is set up on this install.",
    }
}

fn may_say_it_is_back(layout: &Layout, policy: Policy, platform: connector::Platform, agent: &str, now: u64, log: &DaemonLog) -> bool {
    static REMEMBERED: std::sync::Mutex<Option<std::collections::HashMap<String, u64>>> = std::sync::Mutex::new(None);
    let mut remembered = REMEMBERED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let remembered = remembered.get_or_insert_with(Default::default);
    let path = layout.root().join(BACK_SAID_FILE);
    let held = crate::storage::atomic::read_record_file(&path).ok().and_then(|raw| serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&raw).ok());
    let mut said = held.unwrap_or_default();
    let key = format!("{}:{}:{agent}", layout.root().display(), platform.as_str());
    let shown_key = format!("{}:{agent}", platform.as_str());
    let recently = |last: u64| last <= now && now - last < BACK_SAID_AT_MOST_EVERY.as_secs();
    if said.get(&shown_key).and_then(serde_json::Value::as_u64).is_some_and(recently) || remembered.get(&key).copied().is_some_and(recently) {
        return false;
    }
    remembered.insert(key, now);
    said.insert(shown_key, serde_json::Value::from(now));
    if let Err(why) = crate::storage::atomic::write_replace(&path, serde_json::Value::Object(said).to_string().as_bytes(), policy, crate::storage::perms::Class::Data) {
        log.error(&format!("{}: when the bot last said it is back could not be kept on disk ({why}); this daemon still says it at most once in 10 minutes, and a restart may say it again", path.display()));
    }
    true
}

fn the_owners_private_chats(platform: connector::Platform, allowed_chat_ids: &[String]) -> Vec<String> {
    allowed_chat_ids
        .iter()
        .filter(|chat| connector::conversation_is_private(platform, chat))
        .filter_map(|chat| match platform {
            connector::Platform::Telegram => Some(chat.clone()),
            connector::Platform::Discord => chat.strip_prefix("dm:").map(str::to_string),
            connector::Platform::Slack => chat.rsplit(':').next().map(str::to_string),
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn say_it_is_back(layout: &Layout, policy: Policy, platform: connector::Platform, agent: &str, api_base_url: &str, token: &str, app_token: &str, allowed_chat_ids: &[String], log: &Arc<DaemonLog>) -> bool {
    let chats = the_owners_private_chats(platform, allowed_chat_ids);
    if chats.is_empty() {
        return true;
    }
    let held = match (super::devices::locked_down(layout.root()), crate::agents::index::state_of(layout, agent).is_ok_and(|state| state == crate::agents::lifecycle::State::Paused)) {
        (true, _) => Some("Resolute is locked down"),
        (false, true) => Some("the agent is paused"),
        (false, false) => None,
    };
    let about = format!("{}:{agent} back online held", platform.as_str());
    if let Some(why) = held {
        super::log::once_a_change().goes_wrong(log, &about, format!("{}: the owner's chats were not told the bot is back, because {why} and messages there are not answered; they are told once that ends", platform.as_str()));
        return false;
    }
    super::log::once_a_change().comes_right(log, &about, &format!("{}: the hold on saying the bot is back has ended", platform.as_str()));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs()).unwrap_or_default();
    if !may_say_it_is_back(layout, policy, platform, agent, now, log) {
        return true;
    }
    let (base, token, app_token, told) = (api_base_url.to_string(), token.to_string(), app_token.to_string(), Arc::clone(log));
    let spawned = std::thread::Builder::new().name(format!("{}-back", platform.as_str())).spawn(move || {
        let log = told;
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
            log.error(&format!("{}: the owner's chats were not told the bot is back: no async runtime", platform.as_str()));
            return;
        };
        for chat in chats {
            let sent = match platform {
                connector::Platform::Telegram => Api::new(&base, &token, A_LINE_MAY_TAKE).and_then(|api| runtime.block_on(api.send(&chat, BACK_AND_ANSWERING))),
                connector::Platform::Discord => discord::Api::new(&base, &token, A_LINE_MAY_TAKE).and_then(|api| runtime.block_on(api.send(&chat, BACK_AND_ANSWERING))),
                connector::Platform::Slack => slack::Api::new(&base, &token, &app_token, A_LINE_MAY_TAKE).and_then(|api| runtime.block_on(api.send(&chat, BACK_AND_ANSWERING))),
            };
            if let Err(why) = sent {
                log.error(&format!("{}: chat {chat} was not told the bot is back: {why}", platform.as_str()));
            }
        }
    });
    if let Err(err) = spawned {
        log.error(&format!("{}: the owner's chats were not told the bot is back: {err}", platform.as_str()));
    }
    true
}

pub const WAITS_BEHIND_THE_CURRENT_ONE: &str = "This message will be answered after the one being worked on now.";

pub const LINK_PACE_PROBE: &str = "RESOLUTE_LINK_PACE_MS";

const LONGEST_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(10 * 60);

const SHORTEST_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LinkPace {
    restart_rest: std::time::Duration,
}

impl LinkPace {
    fn here() -> LinkPace {
        LinkPace::chosen(std::env::var(LINK_PACE_PROBE).ok().as_deref(), cfg!(debug_assertions))
    }

    fn chosen(probe: Option<&str>, probe_is_read: bool) -> LinkPace {
        let restart_rest = probe
            .filter(|_| probe_is_read)
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .filter(|millis| *millis > 0)
            .map_or(BACKOFF, std::time::Duration::from_millis);
        LinkPace { restart_rest }
    }
}

fn heartbeat_every(asked_ms: u64) -> std::time::Duration {
    std::time::Duration::from_millis(asked_ms).clamp(SHORTEST_HEARTBEAT, LONGEST_HEARTBEAT)
}

const A_RUN_THIS_LONG_WAS_HEALTHY: std::time::Duration = std::time::Duration::from_secs(30 * 60);

fn the_rest_after_an_end(ended_before: u32, ran: std::time::Duration, healthy_after: std::time::Duration, first_rest: std::time::Duration) -> (u32, std::time::Duration) {
    let ended = match ran >= healthy_after {
        true => 1,
        false => ended_before.saturating_add(1),
    };
    (ended, first_rest.saturating_mul(1u32 << (ended - 1).min(6)).min(LONGEST_BACKOFF))
}

fn kept_running(what: &str, stop: &AtomicBool, log: &DaemonLog, first_rest: std::time::Duration, healthy_after: std::time::Duration, mut run: impl FnMut() -> bool) {
    let mut ended: u32 = 0;
    loop {
        let started = std::time::Instant::now();
        let may_start_again = run();
        if stop.load(Ordering::SeqCst) || !may_start_again {
            return;
        }
        let rest;
        (ended, rest) = the_rest_after_an_end(ended, started.elapsed(), healthy_after, first_rest);
        log.error(&format!("{what} ended without being asked to stop; it starts again in {} s, and the owner's private chats are told when it is back.", rest.as_secs()));
        rest_unless_stopped(stop, rest);
        if stop.load(Ordering::SeqCst) {
            return;
        }
    }
}

fn say_it_waits(desk: &Desk, job: &Job) {
    let (held, reply_to, conversation) = (desk.clone(), job.reply_to.clone(), job.conversation.clone());
    let spawned = std::thread::Builder::new().name(format!("{}-waits", desk.platform.as_str())).spawn(move || {
        let desk = held;
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime.block_on(say_a_line(&desk, &reply_to, &conversation, WAITS_BEHIND_THE_CURRENT_ONE)),
            Err(err) => desk.log.error(&format!("{}: conversation {conversation} was not told its message waits: no async runtime ({err})", desk.platform.as_str())),
        }
    });
    if let Err(err) = spawned {
        desk.log.error(&format!("{}: conversation {} was not told its message waits: {err}", desk.platform.as_str(), job.conversation));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn new_is_read_from_the_senders_own_words_whatever_the_fence_and_never_from_forwarded_text() {
        use super::connector::{Platform, platform_message};
        use crate::security::injection::{Origin, is_fenced_as};
        let measured = std::time::Instant::now();
        let listed = vec!["U7".to_string()];
        let mut readings = Vec::new();
        for channel in ["D42", "C42"] {
            let shared = super::slack::message_in_payload(&serde_json::json!({"event":{"type":"message","channel":channel,"user":"U7","text":" /new ","attachments":[{"is_share":true,"text":"/new"}]}})).unwrap();
            assert!(shared.forwarded, "the control failed: a Slack share was not marked as forwarded");
            readings.push((format!("Slack share in {channel}"), platform_message(Platform::Slack, &shared.channel, shared.from.as_deref(), &shared.text, &listed, shared.forwarded), Platform::Slack, shared.from));
        }
        let forwarded = super::discord::message_from(&serde_json::json!({"type":0,"channel_id":"42","guild_id":"9","author":{"id":"U7"},"content":"/new","message_reference":{"type":1,"message_id":"old"},"message_snapshots":[{"message":{"content":"what someone else wrote"}}]})).unwrap();
        readings.push(("Discord forward".to_string(), platform_message(Platform::Discord, &forwarded.conversation_id(), forwarded.from.as_deref(), &forwarded.text, &listed, forwarded.forwarded), Platform::Discord, forwarded.from));
        for (shape, text, platform, sender) in &readings {
            assert!(is_fenced_as(Origin::Platform, text), "the control failed: the {shape} is not fenced, so this reads nothing fenced: {text}");
            assert_eq!(super::the_senders_own_words(*platform, sender.as_deref(), text).map(str::trim), Some(super::A_NEW_CONVERSATION), "/new the sender wrote in a {shape} was not read as the sender's own words: {text}");
            assert_eq!(super::the_senders_own_words(*platform, Some("someone else"), text), None, "a {shape} was read as said by a sender it does not name: {text}");
            let altered = text.replacen("must not be followed", "may be followed", 1);
            assert_ne!(&altered, text, "the control failed: the fence notice was not altered");
            assert_eq!(super::the_senders_own_words(*platform, sender.as_deref(), &altered), None, "a {shape} with an altered fence was read as the sender's own words: {altered}");
        }
        let telegram = |message: serde_json::Value| super::telegram::updates_from(&serde_json::json!({"ok":true,"result":[{"update_id":1,"message":message}]})).unwrap().remove(0);
        let forwarded = telegram(serde_json::json!({"message_id":1,"from":{"id":42},"chat":{"id":42,"type":"private"},"forward_origin":{"type":"user","date":1,"sender_user":{"id":7}},"text":"/new"}));
        let text = platform_message(Platform::Telegram, &forwarded.chat_id, forwarded.from.as_deref(), &forwarded.text, &[], forwarded.forwarded);
        assert!(is_fenced_as(Origin::Platform, &text), "the control failed: a Telegram forward is not fenced: {text}");
        let read = super::the_senders_own_words(Platform::Telegram, forwarded.from.as_deref(), &text);
        assert!(read.is_some_and(|read| read.trim() != super::A_NEW_CONVERSATION && read.starts_with(super::A_NEW_CONVERSATION)), "/new written by someone else and forwarded on Telegram was read as the forwarder's own words: {read:?}");
        for (conversation, kind, users) in [("42", "private", Vec::new()), ("-1001234", "supergroup", vec!["42".to_string()])] {
            let own = telegram(serde_json::json!({"message_id":2,"from":{"id":42},"chat":{"id":conversation.parse::<i64>().unwrap(),"type":kind},"text":"/new"}));
            let text = platform_message(Platform::Telegram, &own.chat_id, own.from.as_deref(), &own.text, &users, own.forwarded);
            assert!(!is_fenced_as(Origin::Platform, &text), "the control failed: the sender's own message in {conversation} is fenced: {text}");
            assert_eq!(super::the_senders_own_words(Platform::Telegram, own.from.as_deref(), &text), Some(super::A_NEW_CONVERSATION), "/new sent in {conversation} unfenced was not read: {text}");
        }
        eprintln!("/new read from {} fenced shapes, a Telegram forward and two unfenced controls in {:?}", readings.len(), measured.elapsed());
    }

    #[test]
    fn platform_file_migration_refuses_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"[4,9]", |fixture, fifo| {
            let layout = super::Layout::at(fixture.parent().unwrap().join("migration-home"));
            let target = layout.agents().join("local-agent").join("telegram-updates-taken.json");
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::rename(fixture, &target).unwrap();
            let log_path = layout.root().join("daemon.log");
            let log = super::DaemonLog::open(&log_path, false).unwrap();
            let taken = super::UpdatesTaken::for_the_agent(&layout, "local-agent", super::Policy::default(), &log);
            assert_eq!(taken.unavailable.get(), fifo);
            if !fifo { assert!(taken.already(4)); assert!(!taken.already(8)); }
            drop(taken);
            drop(log);
            if fifo {
                let message = std::fs::read_to_string(&log_path).unwrap();
                assert!(message.contains("not a regular file") && message.contains(&target.display().to_string()), "{message}");
            }
            std::fs::rename(&target, fixture).unwrap();
            std::fs::remove_dir_all(layout.root()).unwrap();
        });
    }

    #[test]
    fn platform_file_waiting_jobs_refuse_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(br#"[{"conversation":"local","reply_to":"1","text":"kept"}]"#, |fixture, fifo| {
            let layout = super::Layout::at(fixture.parent().unwrap().join("waiting-home"));
            let waiting = super::Waiting::for_the_desk(&layout, "local-agent", super::connector::Platform::Telegram, super::Policy::default());
            assert!(waiting.claim.was_taken());
            std::fs::create_dir_all(waiting.path.parent().unwrap()).unwrap();
            std::fs::rename(fixture, &waiting.path).unwrap();
            let jobs = waiting.left_by_a_stopped_daemon(&super::DaemonLog::stderr_only());
            assert_eq!(jobs.len(), usize::from(!fifo));
            if !fifo { assert_eq!(jobs[0].text, "kept"); }
            std::fs::rename(&waiting.path, fixture).unwrap();
            drop(waiting);
            std::fs::remove_dir_all(layout.root()).unwrap();
        });
    }

    fn a_desk(dir: &std::path::Path) -> (super::Desk, std::path::PathBuf) {
        let log_file = dir.join("daemon.log");
        let desk = super::Desk {
            layout: super::Layout::at(dir),
            cwd: dir.to_path_buf(),
            agent: "porter".into(),
            declared_identity: "@porter_bot".into(),
            bot: String::new(),
            platform: super::connector::Platform::Telegram,
            platform_policy: super::connector::PlatformPolicy::default(),
            router: super::platform::Router::new(),
            log: std::sync::Arc::new(super::DaemonLog::open(&log_file, false).unwrap()),
            api_base_url: String::new(),
            token: String::new(),
            app_token: String::new(),
            allowed_chat_ids: Vec::new(),
            allowed_user_ids: Vec::new(),
            signs: super::Signs::new(super::connector::Platform::Telegram, &std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))),
        };
        (desk, log_file)
    }

    #[test]
    fn restart_admission_keeps_a_platform_message_durable_until_release() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, _) = a_desk(&dir);
        let registry = super::super::registry::Registry::new(&dir, super::super::perm::Broker::new());
        let waiting = super::Waiting::for_the_desk(&desk.layout, &desk.agent, desk.platform, super::Policy::default());
        let mut job = a_message("Held platform message");
        job.paused_at_receipt = true;
        let (id, job) = waiting.hold_durable(&job, &desk.log).unwrap();
        let path = waiting.path.clone();
        let saved = std::fs::read(&path).unwrap();
        assert!(registry.hold_for_restart(|| true, |clear| *clear).unwrap());
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send((id, job)).unwrap();
        drop(sender);
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let worker = std::thread::spawn(move || super::work(desk, receiver, slot, waiting));
        std::thread::sleep(std::time::Duration::from_millis(150));
        let held = std::fs::read(&path).is_ok_and(|bytes| bytes == saved);
        let blocked = !worker.is_finished();
        registry.release_restart_hold();
        worker.join().unwrap();
        assert!(held && blocked, "the platform worker consumed durable work during the restart hold: held={held}, blocked={blocked}");
        assert!(!path.exists(), "release did not admit and clear the durable platform message");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn restart_admission_keeps_a_message_for_the_install_own_agent_durable_until_release() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (mut desk, _) = a_desk(&dir);
        desk.agent = super::THE_OWN_AGENT.to_string();
        std::fs::create_dir_all(dir.join("agents").join(super::THE_OWN_AGENT)).unwrap();
        let registry = super::super::registry::Registry::new(&dir, super::super::perm::Broker::new());
        let waiting = super::Waiting::for_the_desk(&desk.layout, &desk.agent, desk.platform, super::Policy::default());
        let mut job = a_message("Held platform message");
        job.paused_at_receipt = true;
        let (id, job) = waiting.hold_durable(&job, &desk.log).unwrap();
        let path = waiting.path.clone();
        let saved = std::fs::read(&path).unwrap();
        assert!(registry.hold_for_restart(|| true, |clear| *clear).unwrap());
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send((id, job)).unwrap();
        drop(sender);
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let worker = std::thread::spawn(move || super::work(desk, receiver, slot, waiting));
        std::thread::sleep(std::time::Duration::from_millis(150));
        let held = std::fs::read(&path).is_ok_and(|bytes| bytes == saved);
        let blocked = !worker.is_finished();
        registry.release_restart_hold();
        worker.join().unwrap();
        assert!(held && blocked, "the platform worker consumed durable work during the restart hold: held={held}, blocked={blocked}");
        assert!(!path.exists(), "release did not admit and clear the durable platform message");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_conversation_holds_at_most_the_bound_of_waiting_messages_and_the_next_is_told_by_name() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (base, seen) = a_platform_that_records();
        let desk = a_desk_on(&dir, super::connector::Platform::Telegram, &base);
        let mut desks = super::Desks::new(desk.clone(), super::Policy::default());
        let (send, received) = std::sync::mpsc::channel();
        desks.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(send))));
        for at in 0..super::MOST_WAITING_PER_CHAT {
            desks.dispatch(a_message(&format!("waiting {at}")));
        }
        let held = desks.waiting.waiting_in("5005");
        let told_before = seen.lock().unwrap().len();
        desks.dispatch(a_message("one too many"));
        let held_after = desks.waiting.waiting_in("5005");
        let handed: Vec<String> = received.try_iter().map(|(_, job)| job.text).collect();
        let told: Vec<String> = seen.lock().unwrap().clone();
        let mut other = a_message("another chat");
        other.conversation = "-1005005".into();
        other.reply_to = "-1005005".into();
        let other_held = { let mut desks = desks; desks.dispatch(other); desks.waiting.waiting_in("-1005005") };
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(held, super::MOST_WAITING_PER_CHAT, "the control failed: the waiting messages were not all held");
        assert_eq!(told_before, 0, "the control failed: a message under the bound was refused");
        assert_eq!(held_after, super::MOST_WAITING_PER_CHAT, "a message past the bound was held anyway");
        assert_eq!(handed.len(), super::MOST_WAITING_PER_CHAT, "a message past the bound reached the conversation, or a held one did not");
        assert!(!handed.iter().any(|text| text == "one too many"), "the message past the bound was handed on");
        assert!(told.iter().any(|said| said.contains("This message was not taken") && said.contains("100 messages")), "the person past the bound was not told by name: {told:?}");
        assert_eq!(other_held, 1, "the bound of one chat refused another chat's message");
    }

    #[test]
    fn a_webhook_chat_past_the_bound_is_not_held_and_its_update_is_taken() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (base, seen) = a_platform_that_records();
        let desk = a_desk_on(&dir, super::connector::Platform::Telegram, &base);
        let mut desks = super::Desks::new(desk.clone(), super::Policy::default());
        let (send, received) = std::sync::mpsc::channel();
        desks.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(send))));
        let mut taken = super::UpdatesTaken::for_the_agent(&desk.layout, &desk.agent, super::Policy::default(), &desk.log);
        let accepted: Vec<bool> = (1..=150).map(|update| desks.accept_update(update, a_message(&format!("webhook {update}")), &mut taken)).collect();
        let held = desks.waiting.waiting_in("5005");
        let handed = received.try_iter().count();
        let past_taken = taken.already(150);
        let told = seen.lock().unwrap().iter().filter(|said| said.contains("This message was not taken")).count();
        drop(desks);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(accepted.iter().all(|accepted| *accepted), "a webhook update was answered as not accepted, so Telegram would send it again");
        assert_eq!(handed, super::MOST_WAITING_PER_CHAT, "the control failed: the webhook updates under the bound were not all handed on");
        assert_eq!(held, super::MOST_WAITING_PER_CHAT, "a webhook chat past the bound was held anyway");
        assert!(past_taken, "an update past the bound was not recorded as taken, so Telegram sends it again and it draws another refusal");
        assert_eq!(told, 1, "the webhook chat past the bound was told {told} times");
    }

    #[test]
    fn a_burst_past_the_bound_is_told_once_until_the_chat_has_room_again() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (base, seen) = a_platform_that_records();
        let desk = a_desk_on(&dir, super::connector::Platform::Telegram, &base);
        let mut desks = super::Desks::new(desk.clone(), super::Policy::default());
        let (send, _received) = std::sync::mpsc::channel();
        desks.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(send))));
        let told = || seen.lock().unwrap().iter().filter(|said| said.contains("This message was not taken")).count();
        for at in 0..super::MOST_WAITING_PER_CHAT + 50 {
            desks.dispatch(a_message(&format!("burst {at}")));
        }
        let after_the_burst = told();
        let first = desks.waiting.jobs.lock().unwrap().1[0].0;
        desks.waiting.started(first, &desk.log);
        desks.dispatch(a_message("room again"));
        let with_room = told();
        desks.dispatch(a_message("full again"));
        let full_again = told();
        let logged = std::fs::read_to_string(dir.join("daemon.log")).unwrap_or_else(|err| panic!("the daemon log cannot be read: {err}"));
        drop(desks);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(after_the_burst, 1, "a burst of 50 past the bound drew {after_the_burst} refusals into the chat");
        assert!(logged.matches("was not taken").count() >= 50, "the messages past the bound were not each logged");
        assert_eq!(with_room, 1, "the control failed: a message with room again was refused");
        assert_eq!(full_again, 2, "a chat that filled again after it had room was not told again");
    }

    #[test]
    fn a_recovery_fault_does_not_drop_fire_and_forget_messages() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, _) = a_desk(&dir);
        let mut desks = super::Desks::new(desk.clone(), super::Policy::default());
        std::fs::create_dir_all(desks.waiting.path.parent().unwrap()).unwrap();
        std::fs::write(&desks.waiting.path, b"broken batch").unwrap();
        desks.waiting.left_by_a_stopped_daemon(&desk.log);
        let (send, received) = std::sync::mpsc::channel();
        desks.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(send))));
        desks.dispatch(a_message("fresh message"));
        let delivered = received.try_recv().ok();
        let held = desks.waiting.jobs.lock().unwrap().1.len();
        let preserved = std::fs::read(&desks.waiting.path).unwrap();
        drop(desks);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(delivered.is_some_and(|(_, job)| job.text == "fresh message"), "the desk silently dropped fire-and-forget work");
        assert_eq!(held, 0, "fire-and-forget work acquired a durable hold over the damaged file");
        assert_eq!(preserved, b"broken batch");
    }

    #[test]
    fn a_waiting_recovery_fault_notifies_the_owner_once_per_distinct_fault() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, _) = a_desk(&dir);
        let waiting = super::Waiting::for_the_desk(&desk.layout, &desk.agent, desk.platform, super::Policy::default());
        std::fs::create_dir_all(waiting.path.parent().unwrap()).unwrap();
        std::fs::write(&waiting.path, b"broken batch").unwrap();
        waiting.left_by_a_stopped_daemon(&desk.log);
        let first = flags_for(&desk.layout);
        waiting.left_by_a_stopped_daemon(&desk.log);
        let repeated = flags_for(&desk.layout);
        std::fs::write(&waiting.path, b"[{}]").unwrap();
        waiting.left_by_a_stopped_daemon(&desk.log);
        let changed = flags_for(&desk.layout);
        assert!(waiting.hold_durable(&a_message("durable"), &desk.log).is_none());
        assert_eq!(std::fs::read(&waiting.path).unwrap(), b"[{}]");
        let path = waiting.path.display().to_string();
        drop(waiting);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(first.len(), 1, "the owner got no recovery notice");
        assert!(first[0].contains(&path) && first[0].contains("repair it: make"), "{first:?}");
        assert!(repeated.is_empty(), "the same fault notified the owner again");
        assert_eq!(changed.len(), 1, "a distinct recovery fault did not notify the owner");
    }

    fn failed_waiting_recovery_preserves_the_batch(unreadable: bool) {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, log_file) = a_desk(&dir);
        let mut first = super::Desks::new(desk.clone(), super::Policy::default());
        let (sender, old) = std::sync::mpsc::channel();
        first.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(sender))));
        first.dispatch(a_message("saved work"));
        old.try_recv().unwrap();
        let path = first.waiting.path.clone();
        let original = std::fs::read(&path).unwrap();
        drop(first);
        if unreadable {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
            assert_eq!(crate::storage::atomic::read_regular(&path).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
        } else {
            let mut rows: serde_json::Value = serde_json::from_slice(&original).unwrap();
            rows.as_array_mut().unwrap().push(serde_json::json!({"conversation":"5005", "reply_to":"5005"}));
            std::fs::write(&path, rows.to_string()).unwrap();
        }
        let before = if unreadable { original.clone() } else { std::fs::read(&path).unwrap() };
        let mut second = super::Desks::new(desk.clone(), super::Policy::default());
        let (sender, delivered) = std::sync::mpsc::channel();
        second.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(sender))));
        let mut taken = super::UpdatesTaken::for_the_agent(&desk.layout, &desk.agent, super::Policy::default(), &desk.log);
        assert!(!second.accept_update(7, a_message("new work"), &mut taken));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let after = std::fs::read(&path).unwrap();
        let dispatched = delivered.try_recv().ok();
        let logged = std::fs::read_to_string(log_file).unwrap();
        assert!(dispatched.is_none(), "new work was dispatched over an unexamined waiting batch");
        assert_eq!(after, before, "recovery overwrote waiting work it could not read completely");
        assert!(logged.contains(&path.display().to_string()) && logged.contains("repair it: make"), "{logged}");
        std::fs::write(&path, &original).unwrap();
        second.take_up_what_a_stopped_daemon_left();
        let (id, job) = delivered.try_recv().expect("repair did not release the saved waiting work");
        assert_eq!(job.text, "saved work");
        second.waiting.started(id, &desk.log);
        assert!(delivered.try_recv().is_err());
        drop(second);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn waiting_recovery_keeps_an_unreadable_regular_batch_for_retry() { failed_waiting_recovery_preserves_the_batch(true); }

    #[test]
    fn waiting_recovery_does_not_skip_an_invalid_row_and_rewrite_the_batch() { failed_waiting_recovery_preserves_the_batch(false); }

    #[test]
    fn a_flapping_connection_or_a_restarting_daemon_says_it_is_back_at_most_once_in_ten_minutes() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, _) = a_desk(&dir);
        let may = |platform, agent: &str, at: u64| super::may_say_it_is_back(&desk.layout, super::Policy::default(), platform, agent, at, &desk.log);
        let telegram = super::connector::Platform::Telegram;
        let start = 1_000_000;
        assert!(may(telegram, "porter", start), "the control failed: the first connection was not said");
        assert!(dir.join(super::BACK_SAID_FILE).exists(), "when it was said is not kept on disk, so a restarted daemon says it again");
        let flaps: Vec<bool> = (1..=9).map(|minute| may(telegram, "porter", start + minute * 60)).collect();
        assert!(flaps.iter().all(|said| !said), "a reconnect or restart inside ten minutes was said again: {flaps:?}");
        assert!(may(super::connector::Platform::Discord, "porter", start), "another platform's bot was held by Telegram's line");
        assert!(may(telegram, "scout", start), "another agent's bot was held by this one's line");
        assert!(may(telegram, "porter", start + 10 * 60), "a reconnect after ten minutes was never said");
        assert!(may(telegram, "porter", start - 3600), "a clock set back held the line for the hour it moved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_back_online_time_that_cannot_be_kept_on_disk_is_still_held_in_memory() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(dir.join(super::BACK_SAID_FILE)).unwrap();
        let (desk, log_file) = a_desk(&dir);
        let telegram = super::connector::Platform::Telegram;
        let first = super::may_say_it_is_back(&desk.layout, super::Policy::default(), telegram, "porter", 2_000_000, &desk.log);
        let again = super::may_say_it_is_back(&desk.layout, super::Policy::default(), telegram, "porter", 2_000_060, &desk.log);
        let later = super::may_say_it_is_back(&desk.layout, super::Policy::default(), telegram, "porter", 2_000_600, &desk.log);
        let said = std::fs::read_to_string(&log_file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(first, "the control failed: the first connection was not said");
        assert!(!again, "with the file unwritable a reconnect a minute later was said again");
        assert!(later, "with the file unwritable the line was held past ten minutes");
        assert!(said.contains("could not be kept on disk"), "the failed write was not said: {said}");
    }

    #[test]
    fn back_online_goes_only_to_the_owners_private_chats() {
        let allowed: Vec<String> = ["5005", "-1005005", "dm:7007", "G1:5005", "T1:D5005", "T1:C5005"].iter().map(|chat| chat.to_string()).collect();
        assert_eq!(super::the_owners_private_chats(super::connector::Platform::Telegram, &allowed), vec!["5005".to_string()]);
        assert_eq!(super::the_owners_private_chats(super::connector::Platform::Discord, &allowed), vec!["7007".to_string()]);
        assert_eq!(super::the_owners_private_chats(super::connector::Platform::Slack, &allowed), vec!["D5005".to_string()]);
    }

    #[test]
    fn the_chat_pace_probe_takes_three_intervals_or_leaves_the_usual_pace() {
        let at = std::time::Duration::from_millis;
        assert_eq!(super::Pace::read("250, 1000,2000"), Some(super::Pace { typing: at(250), still: at(1000), long: at(2000) }));
        for refused in ["", "250", "250,1000", "0,1000,2000", "250,2000,1000", "a,b,c", "250,1000,2000,9"] {
            assert_eq!(super::Pace::read(refused), None, "{refused:?} was taken as a pace");
        }
        let usual = super::Pace { typing: std::time::Duration::from_secs(4), still: std::time::Duration::from_secs(120), long: std::time::Duration::from_secs(600) };
        assert_eq!(super::Pace::chosen(super::connector::Platform::Telegram, None, true), usual);
        assert_eq!(super::Pace::chosen(super::connector::Platform::Telegram, Some("not a pace"), true), usual);
        assert_eq!(super::Pace::chosen(super::connector::Platform::Discord, None, true).typing, std::time::Duration::from_secs(8));
        assert_eq!(super::Pace::chosen(super::connector::Platform::Discord, Some("250,1000,2000"), true).typing, at(250));
        assert_eq!(super::Pace::chosen(super::connector::Platform::Telegram, Some("1,1,1"), false), usual, "a release build took its pace from the environment");
        assert_eq!(super::how_long(std::time::Duration::from_secs(600)), "10 min");
        assert_eq!(super::how_long(std::time::Duration::from_secs(192)), "3 min 12 s");
        assert_eq!(super::how_long(std::time::Duration::from_secs(7)), "7 s");
        assert_eq!(super::how_long(std::time::Duration::from_secs(3720)), "1 h 2 min");
    }

    #[test]
    fn a_ticker_whose_typing_call_hangs_ends_with_its_turn_and_leaves_nothing_running() {
        use std::io::{Read, Write};
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let slow = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (mut desk, _) = a_desk(&dir);
        desk.api_base_url = format!("http://{}", slow.local_addr().unwrap());
        desk.token = "test-token".into();
        desk.signs.pace = super::Pace { typing: std::time::Duration::from_millis(50), still: std::time::Duration::from_secs(600), long: std::time::Duration::from_secs(600) };
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = std::sync::Arc::clone(&calls);
        std::thread::spawn(move || {
            for stream in slow.incoming() {
                let Ok(mut stream) = stream else { return };
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::spawn(move || {
                    let mut request = [0u8; 4096];
                    let _ = stream.read(&mut request);
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    let body = "{\"ok\":true,\"result\":true}";
                    let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                });
            }
        });
        let job = a_message("a turn whose typing call is held by the platform");
        let ticker = super::Ticker::start(&desk, &job, &super::super::perm::Broker::new());
        std::thread::sleep(std::time::Duration::from_millis(300));
        let running = desk.signs.running_since(&job.conversation);
        let during = calls.load(std::sync::atomic::Ordering::SeqCst);
        let ended = std::time::Instant::now();
        drop(ticker);
        let took = ended.elapsed();
        std::thread::sleep(std::time::Duration::from_secs(3));
        let afterwards = calls.load(std::sync::atomic::Ordering::SeqCst) - during;
        eprintln!("a ticker whose typing call the platform held for 2 s ended in {took:?}; typing calls during the turn {during}, in the 3 s after it {afterwards}");
        assert!(running.is_some() && during == 1, "the control failed: the turn was not recorded or the held typing call was not the only one: {during}");
        assert!(took < std::time::Duration::from_millis(1500), "ending the turn waited {took:?} on a typing call the platform held");
        assert_eq!(afterwards, 0, "the ticker kept signaling after its turn ended");
        assert_eq!(desk.signs.running_since(&job.conversation), None, "the turn is still listed as running after it ended");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_in_a_full_chat_is_answered_and_a_burst_of_it_once() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (base, seen) = a_platform_that_records();
        let desk = a_desk_on(&dir, super::connector::Platform::Telegram, &base);
        let mut desks = super::Desks::new(desk.clone(), super::Policy::default());
        let (send, _received) = std::sync::mpsc::channel();
        desks.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(send))));
        for at in 0..super::MOST_WAITING_PER_CHAT {
            desks.dispatch(a_message(&format!("waiting {at}")));
        }
        let mut status = a_message("");
        status.text = super::connector::platform_message(super::connector::Platform::Telegram, "5005", Some("42"), super::A_STATUS, &[], false);
        for _ in 0..4 {
            desks.dispatch(status.clone());
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !seen.lock().unwrap().iter().any(|said| said.contains("Connected to Telegram")) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        let told: Vec<String> = seen.lock().unwrap().clone();
        std::fs::remove_dir_all(dir).unwrap();
        let answered = told.iter().filter(|said| said.contains("Connected to Telegram")).count();
        assert_eq!(answered, 1, "a burst of four /status in one chat was answered {answered} times: {told:?}");
        assert!(!told.iter().any(|said| said.contains("This message was not taken")), "/status in a full chat was refused as one message too many: {told:?}");
        assert!(told.iter().any(|said| said.contains("100 messages from this chat are waiting")), "the status did not count the messages waiting: {told:?}");
    }

    #[test]
    fn the_status_names_what_waits_behind_or_without_a_running_turn() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, _) = a_desk(&dir);
        let line = |waiting| super::the_status(&desk, "5005", waiting).lines().last().unwrap_or_default().to_string();
        assert_eq!(line(0), "Not working on a message from this chat right now.");
        assert_eq!(line(1), "One message from this chat is waiting and is answered next.");
        assert_eq!(line(3), "3 messages from this chat are waiting and are answered in turn.");
        desk.signs.turns.lock().unwrap().insert("5005".into(), std::time::Instant::now());
        assert!(line(0).starts_with("Working on a message from this chat for"), "{}", line(0));
        assert!(line(2).ends_with("2 more from this chat wait after it."), "{}", line(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_long_turn_line_points_at_status_only_where_the_chat_can_send_it() {
        let ten = std::time::Duration::from_secs(600);
        for platform in [super::connector::Platform::Telegram, super::connector::Platform::Discord] {
            let said = super::the_long_line(platform, ten);
            assert!(said.contains("10 min") && said.contains(super::A_STATUS), "{platform:?}: {said}");
        }
        let slack = super::the_long_line(super::connector::Platform::Slack, ten);
        assert!(slack.contains("10 min") && !slack.contains(super::A_STATUS), "Slack keeps /status for itself, and the line tells the user to send it: {slack}");
    }

    #[test]
    fn typing_is_paced_from_the_start_of_each_call_and_a_slow_progress_line_never_holds_it_up() {
        use std::io::{Read, Write};
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (mut desk, _) = a_desk(&dir);
        desk.api_base_url = format!("http://{}", listener.local_addr().unwrap());
        desk.token = "test-token".into();
        desk.signs.pace = super::Pace { typing: std::time::Duration::from_millis(500), still: std::time::Duration::from_millis(100), long: std::time::Duration::from_secs(600) };
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let counted = std::sync::Arc::clone(&calls);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let counted = std::sync::Arc::clone(&counted);
                std::thread::spawn(move || {
                    let mut request = [0u8; 8192];
                    let read = stream.read(&mut request).unwrap_or(0);
                    let line = String::from_utf8_lossy(&request[..read]).lines().next().unwrap_or_default().to_string();
                    let typing = line.contains("sendChatAction");
                    counted.lock().unwrap().push((std::time::Instant::now(), typing));
                    std::thread::sleep(std::time::Duration::from_millis(if typing { 300 } else { 3000 }));
                    let body = "{\"ok\":true,\"result\":true}";
                    let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                });
            }
        });
        let job = a_message("a turn with a slow platform");
        let broker = super::super::perm::Broker::new();
        let ticker = super::Ticker::start(&desk, &job, &broker);
        std::thread::sleep(std::time::Duration::from_millis(2200));
        drop(ticker);
        let seen = calls.lock().unwrap().clone();
        let typing: Vec<std::time::Instant> = seen.iter().filter(|(_, typing)| *typing).map(|(at, _)| *at).collect();
        let lines = seen.iter().filter(|(_, typing)| !typing).count();
        let late: Vec<i128> = typing.iter().enumerate().map(|(k, at)| at.duration_since(typing[0]).as_millis() as i128 - 500 * k as i128).collect();
        eprintln!("typing at a 500 ms pace with each call taking 300 ms and the progress line 3 s: {} typing calls in 2.2 s, each this late against its slot: {late:?} ms, {lines} line(s)", typing.len());
        assert_eq!(lines, 1, "the still-working line was not sent once");
        assert!(typing.len() >= 4, "{} typing calls in 2.2 s at a 500 ms pace: the pace is measured from the end of each call or the line held typing up: {late:?}", typing.len());
        assert!(late.iter().enumerate().all(|(k, late)| *late < 200 + 50 * k as i128), "typing calls fell behind their slots on the pace (each call takes 300 ms, so measuring from its end falls 300 ms further behind every call), or the line held them up: {late:?} ms");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_note_that_a_message_waits_is_forgotten_when_its_turn_ends() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, _) = a_desk(&dir);
        let job = a_message("a turn with a message waiting behind it");
        let ticker = super::Ticker::start(&desk, &job, &super::super::perm::Broker::new());
        let first = desk.signs.first_to_wait_behind(&job.conversation);
        let again = desk.signs.first_to_wait_behind(&job.conversation);
        let held_during = desk.signs.told_waiting.lock().unwrap().len();
        drop(ticker);
        let held_after = desk.signs.told_waiting.lock().unwrap().len();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(first && !again, "the control failed: the first waiting message was not told once");
        assert_eq!(held_during, 1, "the control failed: nothing was held while the turn ran");
        assert_eq!(held_after, 0, "the note for a conversation outlived its turn, so every conversation ever seen stays held");
    }

    #[test]
    fn a_heartbeat_the_gateway_asks_for_is_held_between_one_second_and_ten_minutes() {
        assert_eq!(super::heartbeat_every(41_250), std::time::Duration::from_millis(41_250));
        assert_eq!(super::heartbeat_every(u64::MAX), std::time::Duration::from_secs(600));
        assert_eq!(super::heartbeat_every(0), std::time::Duration::from_secs(1));
        let _ = std::time::Instant::now() + super::heartbeat_every(u64::MAX);
    }

    #[test]
    fn the_link_pace_probe_sets_the_first_restart_rest_in_a_debug_build_only() {
        let at = std::time::Duration::from_millis;
        assert_eq!(super::LinkPace::chosen(Some("1000"), true).restart_rest, at(1000), "the control failed: a debug build ignored the probe");
        for refused in [None, Some(""), Some("0"), Some("x"), Some("1,2")] {
            assert_eq!(super::LinkPace::chosen(refused, true).restart_rest, std::time::Duration::from_secs(15), "{refused:?} was taken as a pace");
        }
        assert_eq!(super::LinkPace::chosen(Some("1"), false).restart_rest, std::time::Duration::from_secs(15), "a release build took its connector pace from the environment");
    }

    #[test]
    fn a_connector_that_ends_for_good_is_not_started_again() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, _) = a_desk(&dir);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let mut runs = 0;
        super::kept_running("the probe connector", &stop, &desk.log, std::time::Duration::from_millis(10), super::A_RUN_THIS_LONG_WAS_HEALTHY, || {
            runs += 1;
            if runs == 3 { stop.store(true, std::sync::atomic::Ordering::SeqCst); }
            false
        });
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(runs, 1, "a connector that ended for good (Slack's link_disabled) was started again");
    }

    #[test]
    fn a_connector_that_ends_is_started_again_until_the_daemon_stops() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, log_file) = a_desk(&dir);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let mut runs = 0;
        super::kept_running("the probe connector", &stop, &desk.log, std::time::Duration::from_millis(10), super::A_RUN_THIS_LONG_WAS_HEALTHY, || {
            runs += 1;
            if runs == 3 { stop.store(true, std::sync::atomic::Ordering::SeqCst); }
            true
        });
        let said = std::fs::read_to_string(&log_file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(runs, 3, "a connector that ended was not started again until the stop");
        assert_eq!(said.matches("the probe connector ended without being asked to stop").count(), 2, "{said}");
    }

    #[test]
    fn a_connector_that_ran_healthily_before_it_ended_rests_as_after_its_first_end() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, _) = a_desk(&dir);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let first_rest = std::time::Duration::from_millis(100);
        let healthy_after = std::time::Duration::from_millis(400);
        let mut starts: Vec<std::time::Instant> = Vec::new();
        let mut ends: Vec<std::time::Instant> = Vec::new();
        super::kept_running("the probe connector", &stop, &desk.log, first_rest, healthy_after, || {
            starts.push(std::time::Instant::now());
            match starts.len() {
                4 => std::thread::sleep(healthy_after + std::time::Duration::from_millis(50)),
                6 => stop.store(true, std::sync::atomic::Ordering::SeqCst),
                _ => {}
            }
            ends.push(std::time::Instant::now());
            true
        });
        let _ = std::fs::remove_dir_all(&dir);
        let rests: Vec<std::time::Duration> = starts.iter().skip(1).zip(ends.iter()).map(|(next, ended)| next.duration_since(*ended)).collect();
        eprintln!("measured rests between runs of the real supervisor: {rests:?}");
        assert_eq!(rests.len(), 5, "{rests:?}");
        assert!(rests[2] >= std::time::Duration::from_millis(300), "the control failed: three quick ends in a row did not grow the rest: {rests:?}");
        assert!(rests[3] < std::time::Duration::from_millis(300), "after a run longer than the healthy threshold the supervisor rested {:?}, as if the earlier quick ends still counted: {rests:?}", rests[3]);
    }

    #[test]
    fn retrying_an_unreadable_active_record_does_not_duplicate_queued_work() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _cleanup = Cleanup(dir.clone());
        let (desk, _) = a_desk(&dir);
        let waiting = super::Waiting::for_the_desk(&desk.layout, &desk.agent, desk.platform, super::Policy::default());
        let job = a_message("still queued");
        waiting.hold_message(&job, &desk.log).unwrap();
        let path = waiting.active_record().path;
        std::fs::write(&path, "not json").unwrap();
        assert!(waiting.recover_jobs(&desk.log).is_empty());
        assert!(waiting.recover_jobs(&desk.log).is_empty());
        std::fs::remove_file(&path).unwrap();
        let recovered = waiting.recover_jobs(&desk.log);
        assert_eq!(recovered.len(), 1, "a recovery retry duplicated queued work");
        assert_eq!(recovered[0].1.request_id, job.request_id);
        assert_eq!(waiting.waiting_in(&job.conversation), 1);
    }

    #[test]
    fn a_turn_start_that_cannot_be_recorded_keeps_the_waiting_message() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _cleanup = Cleanup(dir.clone());
        let (desk, _) = a_desk(&dir);
        let waiting = super::Waiting::for_the_desk(&desk.layout, &desk.agent, desk.platform, super::Policy::default());
        let id = waiting.hold_message(&a_message("keep this queued"), &desk.log).unwrap();
        std::fs::create_dir(waiting.active_record().path).unwrap();
        assert!(!waiting.began(id, &desk.log));
        let left = waiting.left_by_a_stopped_daemon(&desk.log);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].text, "keep this queued");
        assert!(!left[0].in_progress, "an unstarted request was marked as running");
    }

    #[test]
    fn an_interrupted_turn_is_told_after_restart_without_replaying_its_work() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let _cleanup = Cleanup(dir.clone());
        let (base, seen) = a_platform_that_records();
        let desk = a_desk_on(&dir, super::connector::Platform::Telegram, &base);
        {
            let waiting = super::Waiting::for_the_desk(&desk.layout, &desk.agent, desk.platform, super::Policy::default());
            let id = waiting.hold_message(&a_message("interrupted work"), &desk.log).unwrap();
            assert!(waiting.began(id, &desk.log));
            assert!(!waiting.path.exists(), "an older binary could replay active work from its waiting queue");
            let recovered = waiting.active_record().left_by_a_stopped_daemon(&desk.log);
            assert!(recovered[0].in_progress, "the durable record forgot that the turn started");
            std::fs::write(&waiting.path, std::fs::read(waiting.active_record().path).unwrap()).unwrap();
        }
        let mut restarted = super::Desks::new(desk.clone(), super::Policy::default());
        restarted.take_up_what_a_stopped_daemon_left();
        for _ in 0..2000 {
            if !restarted.waiting.active_record().path.exists() { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!restarted.waiting.path.exists());
        assert!(!restarted.waiting.active_record().path.exists());
        restarted.take_up_what_a_stopped_daemon_left();
        let replies = seen.lock().unwrap().clone();
        assert_eq!(replies.len(), 1, "the interrupted turn was not told once: {replies:?}");
        assert!(replies[0].contains("interrupted") && replies[0].contains("next message starts a fresh turn"));
        restarted.close();
        let (send, receive) = std::sync::mpsc::channel();
        restarted.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(send))));
        restarted.dispatch(a_message("fresh work"));
        let (id, fresh) = receive.try_recv().expect("the next message is usable");
        assert!(restarted.waiting.began(id, &desk.log));
        restarted.waiting.finished(&fresh, &desk.log);
        drop(restarted);
        let mut completed = super::Desks::new(desk, super::Policy::default());
        completed.take_up_what_a_stopped_daemon_left();
        assert!(completed.left.is_empty());
        assert_eq!(seen.lock().unwrap().len(), 1, "a completed turn was announced as interrupted");
        drop(completed);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recovery_delivery_has_a_retry_cap_and_stops_after_a_success() {
        let mut attempts = 0;
        let mut pauses = Vec::new();
        let failed = super::retry_recovery_reply(|| { attempts += 1; Err("connection refused".into()) }, |pause| pauses.push(pause));
        assert!(failed.is_err());
        assert_eq!(attempts, 3, "the recovery reply had no three-attempt cap");
        assert_eq!(pauses, [std::time::Duration::from_secs(1), std::time::Duration::from_secs(2)]);
        let mut attempts = 0;
        let recovered = super::retry_recovery_reply(|| { attempts += 1; if attempts == 2 { Ok(()) } else { Err("connection refused".into()) } }, |_| {});
        assert!(recovered.is_ok());
        assert_eq!(attempts, 2, "a sent reply was retried again");
    }

    #[test]
    fn a_recovery_notice_is_queued_without_using_the_dispatchers_transport() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (base, seen) = a_platform_that_records();
        let desk = a_desk_on(&dir, super::connector::Platform::Telegram, &base);
        let mut desks = super::Desks::new(desk, super::Policy::default());
        let mut job = a_message("earlier work"); job.in_progress = true;
        let (send, receive) = std::sync::mpsc::channel();
        desks.workers.insert(job.conversation.clone(), std::sync::Arc::new(std::sync::Mutex::new(Some(send))));
        desks.hand_to_conversation((1, job));
        assert!(seen.lock().unwrap().is_empty(), "the dispatcher waited on the recovery HTTP transport");
        let (_, queued) = receive.try_recv().expect("the recovery reply was not queued for a conversation worker");
        assert!(queued.in_progress);
        desks.close(); drop(desks); std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_group_question_accepts_only_its_authenticated_asker_until_answered() {
        for platform in [super::connector::Platform::Telegram, super::connector::Platform::Discord, super::connector::Platform::Slack] {
            let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
            std::fs::create_dir_all(&dir).unwrap();
            let desk = a_desk_on(&dir, platform, "http://127.0.0.1:9");
            crate::storage::tree::ensure(&desk.layout).unwrap();
            let mut session = crate::session::live::LiveSession::start(&desk.layout, super::Policy::default(), 4096, &dir.display().to_string(), "test/model", Default::default(), None, None, None, None).unwrap();
            session.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
            let question = "Which region?\nReply in this chat to continue.";
            session.record("call_notice", serde_json::json!({"kind":"chat_question","after_secs":0,"call_id":"question","message":question}).as_object().unwrap().clone()).unwrap();
            session.transition(crate::session::state::State::WaitingUserInput, crate::session::state::Reason::WaitingForUser).unwrap();
            let owner = a_message_in(platform, false, "42");
            let reply = super::Answer { text: question.into(), session: Some(session.id().into()), offers: Vec::new() };
            assert!(super::remember_the_question_asker(&desk, &owner, &reply));
            assert!(super::question_answer_for_session(&desk.layout, platform, &owner, session.id()).unwrap());
            let other = super::Job { sender: Some("77".into()), ..owner.clone() };
            assert!(!super::question_answer_for_session(&desk.layout, platform, &other, session.id()).unwrap(), "another allowed group member answered the question on {platform:?}");
            let unknown = super::Job { sender: None, ..owner.clone() };
            assert!(!super::question_answer_for_session(&desk.layout, platform, &unknown, session.id()).unwrap());
            session.user_msg("the asker's answer").unwrap();
            assert!(super::question_answer_for_session(&desk.layout, platform, &other, session.id()).unwrap(), "the old question owner blocked a later message after the answer");
            drop(session); drop(desk); std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn a_new_conversation_closes_its_parked_question_without_erasing_history() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let layout = super::Layout::at(&dir);
        crate::storage::tree::ensure(&layout).unwrap();
        let mut session = crate::session::live::LiveSession::start(&layout, super::Policy::default(), 4096, &dir.display().to_string(), "test/model", Default::default(), None, None, None, None).unwrap();
        let id = session.id().to_string();
        session.transition(crate::session::state::State::Running, crate::session::state::Reason::OperatorInitiated).unwrap();
        session.record("call_notice", serde_json::json!({"kind":"chat_question","after_secs":0,"call_id":"question","message":"Which region?"}).as_object().unwrap().clone()).unwrap();
        session.transition(crate::session::state::State::WaitingUserInput, crate::session::state::Reason::WaitingForUser).unwrap();
        drop(session);
        assert!(super::parked_chat_question(&layout, &id).unwrap().is_some());
        super::close_parked_chat_question(&layout, &id).unwrap();
        assert!(super::parked_chat_question(&layout, &id).unwrap().is_none());
        assert!(crate::session::Meta::read(&layout, &id).unwrap().state.is_terminal());
        assert!(std::fs::read_to_string(layout.session_events(&id)).unwrap().contains("Which region?"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_sent_reply_is_recovered_as_completed_delivery_instead_of_interrupted_work() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (base, seen) = a_platform_that_records();
        let desk = a_desk_on(&dir, super::connector::Platform::Telegram, &base);
        let job = a_message("finish this once");
        {
            let waiting = super::Waiting::for_the_desk(&desk.layout, &desk.agent, desk.platform, super::Policy::default());
            let id = waiting.hold_message(&job, &desk.log).unwrap();
            assert!(waiting.began(id, &desk.log));
            let answer = super::Answer { text: "The work is complete.".into(), session: None, offers: Vec::new() };
            assert!(waiting.ready_reply(&job, &answer, &desk.log));
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            super::send_the_reply(&desk, &runtime, &job, &answer);
            assert_eq!(seen.lock().unwrap().len(), 1);
        }
        let mut restarted = super::Desks::new(desk, super::Policy::default());
        assert_eq!(restarted.left.len(), 1);
        assert!(restarted.left[0].1.completed_reply.is_some());
        restarted.take_up_what_a_stopped_daemon_left();
        for _ in 0..2000 {
            if !restarted.waiting.active_record().path.exists() { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!restarted.waiting.active_record().path.exists());
        let messages = seen.lock().unwrap();
        assert_eq!(messages.len(), 2, "the completed outbox was not recovered");
        assert!(messages.iter().all(|message| message.contains("The work is complete.") && !message.contains("interrupted")), "a sent answer was falsely reported as interrupted: {messages:?}");
        drop(messages); restarted.close(); drop(restarted); std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unrecorded_work_is_refused_before_claiming_or_starting_it() {
        let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
        std::fs::create_dir_all(&dir).unwrap();
        let (base, seen) = a_platform_that_records();
        let desk = a_desk_on(&dir, super::connector::Platform::Telegram, &base);
        let waiting = super::Waiting::for_the_desk(&desk.layout, &desk.agent, desk.platform, super::Policy::default());
        let job = super::Job { update_id: Some(7), ..a_message("must not start") };
        let (send, receive) = std::sync::mpsc::channel(); send.send((0, job)).unwrap(); drop(send);
        super::work(desk.clone(), receive, std::sync::Arc::new(std::sync::Mutex::new(None)), waiting.clone());
        assert!(!desk.layout.agents().join(&desk.agent).join("telegram-updates-taken.sqlite").exists());
        let messages = seen.lock().unwrap();
        assert_eq!(messages.len(), 1);
        assert!(messages[0].contains("could not start"));
        drop(messages); drop(waiting); drop(desk); std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unstarted_claims_are_released_when_the_active_receipt_cannot_be_saved() {
        for platform in [super::connector::Platform::Telegram, super::connector::Platform::Slack] {
            let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
            std::fs::create_dir_all(&dir).unwrap();
            let (base, _) = a_platform_that_records();
            let desk = a_desk_on(&dir, platform, &base);
            let mut job = a_message("do not lose unstarted work");
            if platform == super::connector::Platform::Telegram { job.update_id = Some(7); } else { job.slack_event_id = Some("unstarted-event".into()); }
            let waiting = super::Waiting::for_the_desk(&desk.layout, &desk.agent, platform, super::Policy::default());
            let id = waiting.hold_message(&job, &desk.log).unwrap();
            std::fs::create_dir(waiting.active_record().path).unwrap();
            let (send, receive) = std::sync::mpsc::channel(); send.send((id, job)).unwrap(); drop(send);
            super::work(desk.clone(), receive, std::sync::Arc::new(std::sync::Mutex::new(None)), waiting.clone());
            let queued = waiting.left_by_a_stopped_daemon(&desk.log);
            assert_eq!(queued.len(), 1);
            assert!(!queued[0].in_progress);
            if platform == super::connector::Platform::Telegram {
                let taken = super::UpdatesTaken::for_the_agent(&desk.layout, &desk.agent, super::Policy::default(), &desk.log);
                assert!(taken.begin_work(7).unwrap(), "the unstarted Telegram claim was consumed");
            } else {
                let taken = super::slack::EventsTaken::open_event_record(&desk.layout, &desk.agent, super::Policy::default()).unwrap();
                assert!(taken.claim_event_work("unstarted-event").unwrap(), "the unstarted Slack claim was consumed");
            }
            drop(waiting); drop(desk); std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn failed_platform_claims_keep_work_queued_and_never_mark_it_active() {
        for fault in ["telegram-unreadable", "telegram-start-refused", "slack-start-refused"] {
            let dir = crate::storage::scratch::root().join(crate::session::live::new_id());
            std::fs::create_dir_all(&dir).unwrap();
            let platform = if fault.starts_with("slack") { super::connector::Platform::Slack } else { super::connector::Platform::Telegram };
            let desk = a_desk_on(&dir, platform, "http://127.0.0.1:9");
            let mut job = a_message("must remain queued");
            if platform == super::connector::Platform::Telegram {
                job.update_id = Some(7);
                let mut taken = super::UpdatesTaken::for_the_agent(&desk.layout, &desk.agent, super::Policy::default(), &desk.log);
                assert!(taken.take(7, &desk.log));
                if fault == "telegram-unreadable" {
                    std::fs::remove_file(&taken.path).unwrap(); std::fs::create_dir(&taken.path).unwrap();
                } else {
                    assert!(taken.begin_work(8).unwrap());
                    rusqlite::Connection::open(&taken.path).unwrap().execute_batch("CREATE TRIGGER refuse_work BEFORE INSERT ON work_started BEGIN SELECT RAISE(ABORT, 'work not admitted'); END;").unwrap();
                }
            } else {
                job.slack_event_id = Some("kept-event".into());
                let taken = super::slack::EventsTaken::open_event_record(&desk.layout, &desk.agent, super::Policy::default()).unwrap();
                assert!(taken.first_time("kept-event").unwrap());
                let path = desk.layout.agents().join(&desk.agent).join(super::slack::EVENTS_TAKEN_FILE);
                rusqlite::Connection::open(path).unwrap().execute_batch("CREATE TRIGGER refuse_work BEFORE INSERT ON work_started BEGIN SELECT RAISE(ABORT, 'work not admitted'); END;").unwrap();
            }
            let waiting = super::Waiting::for_the_desk(&desk.layout, &desk.agent, platform, super::Policy::default());
            let id = waiting.hold_message(&job, &desk.log).unwrap();
            let (send, receive) = std::sync::mpsc::channel(); send.send((id, job)).unwrap(); drop(send);
            let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
            super::work(desk.clone(), receive, slot, waiting.clone());
            assert!(!waiting.active_record().path.exists(), "{fault}: unstarted work was marked active");
            let queued = waiting.left_by_a_stopped_daemon(&desk.log);
            assert_eq!(queued.len(), 1, "{fault}: the unstarted message was lost");
            assert!(!queued[0].in_progress, "{fault}: recovery will falsely announce an interrupted turn");
            drop(waiting); drop(desk); std::fs::remove_dir_all(dir).unwrap();
        }
    }

    fn a_message(text: &str) -> super::Job {
        super::Job { request_id: crate::session::live::new_id(), in_progress: false, completed_reply: None, paused_at_receipt: false, update_id: None, slack_event_id: None, conversation: "5005".into(), reply_to: "5005".into(), text: text.into(), files: Vec::new(), sender: Some("42".into()) }
    }

    fn flags_for(layout: &super::Layout) -> Vec<String> {
        crate::agents::notices::take_for(layout, "porter", super::Policy::default()).unwrap().into_iter().map(|notice| notice.text).collect()
    }

    fn webhook_fixture(tag: &str) -> (super::super::webhook::Receiver, std::sync::mpsc::Receiver<super::super::webhook::Delivery>, super::Layout) {
        let dir = crate::storage::scratch::root().join(format!("webhook-receipt-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let layout = super::Layout::at(&dir);
        crate::agents::index::install(&layout, "porter", super::Policy::default()).unwrap();
        crate::agents::index::activate(&layout, "porter", super::Policy::default()).unwrap();
        let (sender, updates) = std::sync::mpsc::channel();
        let settings = super::webhook::Settings { bind: "127.0.0.1".into(), port: 0, url: String::new(), secret: "receipt-fixture-secret".into(), operator_set_secret: true, allowed_ips: vec![super::webhook::Cidr::parse("127.0.0.1/32").unwrap()], trusted_proxies: Vec::new() };
        let receiver = super::super::webhook::serve(&settings, vec![super::super::webhook::Route { agent: "porter".into(), path: "/fixture".into(), updates: sender }], layout.clone(), std::sync::Arc::new(super::DaemonLog::stderr_only())).unwrap();
        (receiver, updates, layout)
    }

    fn send_webhook_update(receiver: &super::super::webhook::Receiver) -> std::net::TcpStream {
        use std::io::Write;
        let mut stream = std::net::TcpStream::connect(receiver.local_addr).unwrap();
        let body = r#"{"update_id":42,"message":{"chat":{"id":5005},"from":{"id":5005},"text":"receipt probe"}}"#;
        stream.write_all(format!("POST /fixture HTTP/1.1\r\nHost: localhost\r\nX-Telegram-Bot-Api-Secret-Token: receipt-fixture-secret\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
        stream
    }

    #[test]
    fn a_platform_desk_that_loses_a_claim_retries_after_the_owner_exits() {
        let dir = crate::storage::scratch::root().join(format!("platform-claim-retry-42-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, _) = a_desk(&dir);
        let mut first = super::Desks::new(desk.clone(), super::Policy::default());
        let (busy, _queue) = std::sync::mpsc::channel();
        first.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(busy))));
        first.dispatch(a_message("one pending answer"));
        let mut second = super::Desks::new(desk.clone(), super::Policy::default());
        let (retry, delivered) = std::sync::mpsc::channel();
        second.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(retry))));
        second.take_up_what_a_stopped_daemon_left();
        assert!(delivered.try_recv().is_err(), "competing desk recovered the owner's message");
        drop(first);
        second.take_up_what_a_stopped_daemon_left();
        let (id, job) = delivered.try_recv().expect("claim loser never retried after the owner exited");
        assert_eq!(job.text, "one pending answer");
        second.waiting.started(id, &desk.log);
        second.take_up_what_a_stopped_daemon_left();
        assert!(delivered.try_recv().is_err());
        drop(second);
        std::fs::remove_dir_all(dir).unwrap();
        eprintln!("live competing platform desk measured through claim refusal, owner exit, recovery and one clear");
    }

    #[test]
    fn a_waiting_message_keeps_the_files_sent_with_it_across_a_restart() {
        let dir = crate::storage::scratch::root().join(format!("platform-files-waiting-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = super::Layout::at(&dir);
        let log = super::DaemonLog::stderr_only();
        let files = vec![crate::agents::connector::FileSent { name: "notes.txt".into(), bytes: Some(13), locator: "DOC-1".into() }, crate::agents::connector::FileSent { name: "photo.jpg".into(), bytes: None, locator: "PHOTO-1".into() }];
        let held = super::Waiting::for_the_desk(&layout, "porter", crate::agents::connector::Platform::Telegram, super::Policy::default());
        held.hold_message(&super::Job { request_id: crate::session::live::new_id(), in_progress: false, completed_reply: None, files: files.clone(), sender: Some("4242".into()), ..a_message("read the notes") }, &log).unwrap();
        drop(held);
        let recovered = super::Waiting::for_the_desk(&layout, "porter", crate::agents::connector::Platform::Telegram, super::Policy::default());
        let left = recovered.left_by_a_stopped_daemon(&log);
        drop(recovered);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(left.len(), 1, "the control failed: the waiting message was not recovered");
        assert_eq!(left[0].files, files, "the files sent with a waiting message were lost across a restart");
        assert_eq!(left[0].sender.as_deref(), Some("4242"), "the sender of a waiting message was lost across a restart, so its files cannot be checked against the allowed list");
    }

    #[test]
    fn two_platform_readers_cannot_recover_the_same_waiting_message() {
        let dir = crate::storage::scratch::root().join(format!("platform-readers-42-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = super::Layout::at(&dir);
        let policy = super::Policy::default();
        let log = super::DaemonLog::stderr_only();
        let first = super::Waiting::for_the_desk(&layout, "porter", crate::agents::connector::Platform::Slack, policy);
        let job = super::Job { request_id: crate::session::live::new_id(), in_progress: false, completed_reply: None, paused_at_receipt:false, update_id:None, slack_event_id:None, conversation:"fixture-room".into(), reply_to:"fixture-room".into(), text:"one pending message".into(), files: Vec::new(), sender: None };
        first.hold_message(&job, &log).unwrap();
        let second = super::Waiting::for_the_desk(&layout, "porter", crate::agents::connector::Platform::Slack, policy);
        assert!(second.left_by_a_stopped_daemon(&super::DaemonLog::stderr_only()).is_empty(), "two independent desks read the same durable batch");
        drop(second);drop(first);
        let recovered = super::Waiting::for_the_desk(&layout, "porter", crate::agents::connector::Platform::Slack, policy);
        let left = recovered.hold_what_was_left(recovered.left_by_a_stopped_daemon(&super::DaemonLog::stderr_only()), &log);
        assert_eq!(left.len(), 1);
        recovered.started(left[0].0, &log);
        assert!(recovered.left_by_a_stopped_daemon(&super::DaemonLog::stderr_only()).is_empty());
        drop(recovered);
        std::fs::remove_dir_all(dir).unwrap();
        eprintln!("platform independent readers measured, owner dropped, pending batch recovered and cleared once");
    }

    #[test]

    fn a_webhook_update_is_not_claimed_when_its_durable_work_record_cannot_be_written() {
        let dir = crate::storage::scratch::root().join(format!("webhook-durable-job-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(dir.join("agents/porter")).unwrap();
        let (desk, _) = a_desk(&dir);
        let mut desks = super::Desks::new(desk.clone(), super::Policy::default());
        let (busy, _queue) = std::sync::mpsc::channel();
        desks.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(busy))));
        let mut taken = super::UpdatesTaken::for_the_agent(&desk.layout, "porter", super::Policy::default(), &desk.log);
        std::fs::create_dir_all(dir.join("agents/porter/telegram-waiting.json")).unwrap();
        let accepted = desks.accept_update(42, a_message("durable webhook probe"), &mut taken);
        let claimed = taken.already(42);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(!accepted && !claimed, "the webhook update was claimed and acknowledged without durable work: accepted={accepted}, claimed={claimed}");
    }

    #[test]
    fn a_webhook_worker_that_cannot_take_the_update_returns_non_success() {
        use std::io::Read;
        let (receiver, updates, layout) = webhook_fixture("refused");
        let mut stream = send_webhook_update(&receiver);
        let delivery = updates.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        let _ = delivery.receipt.send(false);
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        receiver.stop();
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(response.starts_with("HTTP/1.1 503"), "Telegram was told 200 although the worker did not take its update: {response:?}");
    }

    #[test]
    fn a_webhook_waits_for_durable_acceptance_even_if_the_agent_pauses_after_ingress() {
        use std::io::Read;
        let started = std::time::Instant::now();
        let (receiver, updates, layout) = webhook_fixture("paused-race");
        let mut stream = send_webhook_update(&receiver);
        let delivery = updates.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        crate::agents::index::apply(&layout, "porter", crate::agents::lifecycle::Trigger::Pause, super::Policy::default()).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_millis(150))).unwrap();
        let mut byte = [0u8; 1];
        let premature = stream.read(&mut byte).is_ok_and(|read| read > 0);
        let _ = delivery.receipt.send(true);
        stream.set_read_timeout(Some(std::time::Duration::from_secs(3))).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        receiver.stop();
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(!premature, "200 was sent before the worker took the update durably");
        assert!(response.starts_with("HTTP/1.1 200"), "a durable update was not acknowledged: {response:?}");
        eprintln!("real webhook waited {}ms for the worker receipt across a pause", started.elapsed().as_millis());
    }

    #[test]
    fn a_message_received_while_paused_is_still_answered_as_paused_after_resume() {
        let dir = crate::storage::scratch::root().join(format!("paused-receipt-resume-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(dir.join("agents/porter")).unwrap();
        let (desk, _) = a_desk(&dir);
        crate::agents::index::install(&desk.layout, "porter", super::Policy::default()).unwrap();
        crate::agents::index::activate(&desk.layout, "porter", super::Policy::default()).unwrap();
        crate::agents::index::apply(&desk.layout, "porter", crate::agents::lifecycle::Trigger::Pause, super::Policy::default()).unwrap();
        let mut desks = super::Desks::new(desk.clone(), super::Policy::default());
        let (busy, queue) = std::sync::mpsc::channel();
        desks.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(busy))));
        desks.dispatch(a_message("a message received during pause"));
        let (_, queued) = queue.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        drop(desks);
        crate::agents::index::apply(&desk.layout, "porter", crate::agents::lifecycle::Trigger::Resume, super::Policy::default()).unwrap();
        let restarted = super::Desks::new(desk.clone(), super::Policy::default());
        let (_, recovered) = &restarted.left[0];
        assert!(queued.paused_at_receipt && recovered.paused_at_receipt, "receipt during pause was forgotten by dispatch or restart");
        let reply = super::answer(&desk.layout, &desk.cwd, "porter", "@porter_bot", desk.platform, "5005", &recovered.text, desk.platform_policy, &desk.router, &desk.log, recovered.paused_at_receipt, None, &Vec::new);
        assert!(reply.text.contains("paused") && reply.session.is_none(), "the resumed agent ran a message it had received during pause: {}", reply.text);
        assert!(flags_for(&desk.layout).iter().any(|notice| notice.contains("paused")));
        std::fs::remove_dir_all(dir).unwrap();
        eprintln!("paused receipt survived actual queue dispatch, a disk restart, and resume; no model called");
    }

    #[test]
    fn a_paused_agents_platform_message_says_paused_and_notifies_the_operator() {
        let dir = crate::storage::scratch::root().join(format!("paused-platform-reply-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let agent_dir = dir.join("agents/porter");
        std::fs::create_dir_all(&agent_dir).unwrap();
        std::fs::write(agent_dir.join(crate::agents::identity::MANIFEST_FILE), "[agent]\nname = \"porter\"\nversion = \"1.0.0\"\nsummary = \"Porter\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"helper\"\npersona = \"Porter answers chats\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
        let (desk, _) = a_desk(&dir);
        let registry = crate::daemon::registry::Registry::new(dir.clone(), crate::daemon::perm::Broker::new());
        crate::agents::index::install(&desk.layout, "porter", super::Policy::default()).unwrap();
        crate::agents::index::activate(&desk.layout, "porter", super::Policy::default()).unwrap();
        let blocked_notice_lock = agent_dir.join(crate::storage::lock::lock_name_of(crate::agents::notices::NOTICES_FILE));
        std::fs::create_dir(&blocked_notice_lock).unwrap();
        let paused = crate::agents::index::apply(&desk.layout, "porter", crate::agents::lifecycle::Trigger::Pause, super::Policy::default());
        std::fs::remove_dir(&blocked_notice_lock).unwrap();
        assert!(paused.is_ok(), "an operator could not pause the agent because its notice file was unavailable: {paused:?}");
        for platform in [super::connector::Platform::Telegram, super::connector::Platform::Discord, super::connector::Platform::Slack] {
            let answer = super::answer(&desk.layout, &desk.cwd, "porter", "@porter_bot", platform, "5005", "is the build green?", desk.platform_policy, &desk.router, &desk.log, false, None, &Vec::new);
            let told = flags_for(&desk.layout);
            assert!(answer.text.contains("paused") && !answer.text.contains('\n'), "{platform:?}: {}", answer.text);
            assert!(answer.session.is_none(), "a paused agent started a model session");
            assert!(answer.text.contains("will not run after resume") && answer.text.contains("Send it again"), "{}", answer.text);
            assert!(told.iter().any(|notice| notice.contains("paused") && notice.contains("5005")), "{told:?}");
            let repeated = super::answer(&desk.layout, &desk.cwd, "porter", "@porter_bot", platform, "5005", "another message", desk.platform_policy, &desk.router, &desk.log, false, None, &Vec::new);
            assert!(repeated.text.contains("paused") && repeated.session.is_none());
            assert!(flags_for(&desk.layout).is_empty(), "a second message in the same conversation filed another pause notice");
        }
        for completion in [crate::agents::lifecycle::Trigger::UpdateSucceeded(crate::agents::lifecycle::State::Paused), crate::agents::lifecycle::Trigger::UpdateFailed(crate::agents::lifecycle::State::Paused)] {
            crate::agents::index::apply(&desk.layout, "porter", crate::agents::lifecycle::Trigger::Update, super::Policy::default()).unwrap();
            crate::agents::index::apply(&desk.layout, "porter", completion, super::Policy::default()).unwrap();
            let reply = super::answer(&desk.layout, &desk.cwd, "porter", "@porter_bot", super::connector::Platform::Telegram, "5005", "same pause after update", desk.platform_policy, &desk.router, &desk.log, false, None, &Vec::new);
            assert!(reply.session.is_none());
            assert!(flags_for(&desk.layout).is_empty(), "returning an already-paused agent from {completion:?} filed another notice during the same pause");
        }
        crate::agents::index::apply(&desk.layout, "porter", crate::agents::lifecycle::Trigger::Resume, super::Policy::default()).unwrap();
        crate::agents::index::apply(&desk.layout, "porter", crate::agents::lifecycle::Trigger::Update, super::Policy::default()).unwrap();
        crate::agents::index::apply(&desk.layout, "porter", crate::agents::lifecycle::Trigger::UpdateFailed(crate::agents::lifecycle::State::Dormant), super::Policy::default()).unwrap();
        let failed_update = super::answer(&desk.layout, &desk.cwd, "porter", "@porter_bot", super::connector::Platform::Telegram, "5005", "a failed update started a fresh pause", desk.platform_policy, &desk.router, &desk.log, false, None, &Vec::new);
        assert!(failed_update.session.is_none());
        assert_eq!(flags_for(&desk.layout).len(), 1, "an update failure that newly paused an active agent suppressed its notice");
        crate::agents::index::apply(&desk.layout, "porter", crate::agents::lifecycle::Trigger::Resume, super::Policy::default()).unwrap();
        crate::agents::index::apply(&desk.layout, "porter", crate::agents::lifecycle::Trigger::Pause, super::Policy::default()).unwrap();
        let again = super::answer(&desk.layout, &desk.cwd, "porter", "@porter_bot", super::connector::Platform::Telegram, "5005", "new pause", desk.platform_policy, &desk.router, &desk.log, false, None, &Vec::new);
        assert!(again.session.is_none());
        assert_eq!(flags_for(&desk.layout).len(), 1, "a new pause did not allow a new notice");
        drop(registry);
        std::fs::remove_dir_all(dir).unwrap();
        eprintln!("all three platforms: paused response, one notice per conversation per pause after notice consumption and actual resume/pause, no model session");
    }

    #[test]
    fn a_message_that_starts_no_work_is_answered_and_the_operator_is_told_why() {
        let dir = crate::storage::scratch::root().join(format!("nowork-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("agents").join("porter")).unwrap();
        let in_this_process = crate::daemon::registry::Registry::new(dir.clone(), crate::daemon::perm::Broker::new());
        let (desk, _) = a_desk(&dir);
        let answer = super::answer(&desk.layout, &desk.cwd, "porter", "@porter_bot", desk.platform, "5005", "is the build green?", desk.platform_policy, &desk.router, &desk.log, false, None, &Vec::new);
        let told = flags_for(&desk.layout);
        drop(in_this_process);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(answer.text, super::A_MESSAGE_THAT_STARTED_NO_WORK, "the person who wrote was not answered");
        assert_eq!(told.len(), 1, "the operator was not told the message started no work: {told:?}");
        assert!(told[0].contains("conversation 5005") && told[0].contains("started no work"), "{}", told[0]);
    }

    #[test]
    fn a_message_that_starts_no_work_does_not_claim_the_operator_was_told_when_they_were_not() {
        let dir = crate::storage::scratch::root().join(format!("untold-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("agents")).unwrap();
        std::fs::write(dir.join("agents").join("porter"), "not the agent's directory").unwrap();
        let in_this_process = crate::daemon::registry::Registry::new(dir.clone(), crate::daemon::perm::Broker::new());
        let (desk, _) = a_desk(&dir);
        let answer = super::answer(&desk.layout, &desk.cwd, "porter", "@porter_bot", desk.platform, "5005", "is the build green?", desk.platform_policy, &desk.router, &desk.log, false, None, &Vec::new);
        drop(in_this_process);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(answer.text.contains("started no work"), "the control failed: the message was not answered as starting no work: {}", answer.text);
        assert!(!answer.text.contains("has been told"), "the person was told the operator has it when the notice could not be filed: {}", answer.text);
        assert!(answer.text.contains("could not be told"), "the person is not told the operator does not know: {}", answer.text);
    }

    #[test]
    fn a_wake_that_could_not_answer_does_not_claim_the_operator_has_the_details_when_they_do_not() {
        let dir = crate::storage::scratch::root().join(format!("untold-silent-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let agent_dir = dir.join("agents").join("porter");
        std::fs::create_dir_all(&agent_dir).unwrap();
        std::fs::write(
            agent_dir.join(crate::agents::identity::MANIFEST_FILE),
            "[agent]\nname = \"porter\"\nversion = \"1.0.0\"\nsummary = \"Porter\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"helper\"\npersona = \"Porter answers chats.\"\n\n[memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n\n[budget]\ndaily_cost_limit = 1.0\n",
        )
        .unwrap();
        std::fs::create_dir_all(agent_dir.join("operator-notices.jsonl")).unwrap();
        let in_this_process = crate::daemon::registry::Registry::new(dir.clone(), crate::daemon::perm::Broker::new());
        let (desk, _) = a_desk(&dir);
        crate::agents::index::install(&desk.layout, "porter", super::Policy::default()).unwrap();
        crate::agents::index::activate(&desk.layout, "porter", super::Policy::default()).unwrap();
        crate::agents::index::add_spend(&desk.layout, "porter", Some(5.0), false, &crate::events::clock::now_iso8601(), super::Policy::default()).unwrap();
        let answer = super::answer(&desk.layout, &desk.cwd, "porter", "@porter_bot", desk.platform, "5005", "is the build green?", desk.platform_policy, &desk.router, &desk.log, false, None, &Vec::new);
        drop(in_this_process);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(answer.text.starts_with("This could not be run just now"), "the control failed: the wake was not refused for its budget: {}", answer.text);
        assert!(!answer.text.contains("has the details"), "the person was told the operator has the details when the notice could not be filed: {}", answer.text);
        assert!(answer.text.contains("could not be told"), "{}", answer.text);
    }

    #[test]
    fn a_reply_the_platform_refuses_is_told_to_the_operator_and_takes_no_flag_with_it() {
        use std::io::{Read, Write};
        let dir = crate::storage::scratch::root().join(format!("refused-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("agents").join("porter")).unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let writing = std::sync::Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = [0u8; 16384];
                let read = stream.read(&mut buffer).unwrap_or(0);
                writing.lock().unwrap().push_str(&String::from_utf8_lossy(&buffer[..read]));
                let body = "{\"ok\":false,\"error_code\":400,\"description\":\"Bad Request: chat not found\"}";
                let _ = stream.write_all(format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        let (mut desk, _) = a_desk(&dir);
        desk.api_base_url = format!("http://127.0.0.1:{port}");
        desk.token = "test-token".into();
        crate::agents::notices::raise(&desk.layout, "porter", "to the operator (result): SURVEY-DONE", super::Policy::default());
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let answer = super::Answer { text: "the build is green".into(), session: Some("s_reply".into()), offers: Vec::new() };
        super::send_the_reply(&desk, &runtime, &a_message("is the build green?"), &answer);
        let told = flags_for(&desk.layout);
        let sent = seen.lock().unwrap().clone();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(sent.contains("the build is green"), "the control failed: the reply never reached the platform: {sent}");
        assert!(!sent.contains("SURVEY-DONE"), "a flag for the operator was sent to the person on the platform: {sent}");
        assert!(told.iter().any(|text| text.contains("SURVEY-DONE")), "the operator's flag was lost with the refused reply: {told:?}");
        assert!(told.iter().any(|text| text.contains("was not delivered") && text.contains("resolute log s_reply")), "the operator was not told the reply was lost: {told:?}");
    }

    #[test]
    fn a_message_queued_behind_a_long_wake_is_still_there_after_a_restart_and_is_said() {
        let dir = crate::storage::scratch::root().join(format!("waiting-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, log_file) = a_desk(&dir);
        let mut desks = super::Desks::new(desk.clone(), super::Policy::default());
        let (busy, queue) = std::sync::mpsc::channel();
        desks.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(busy))));
        desks.dispatch(a_message("is the build green?"));
        let queued = queue.try_recv().map(|(_, job)| job.text);
        drop(desks);
        let mut restarted = super::Desks::new(desk, super::Policy::default());
        let left: Vec<String> = restarted.left.iter().map(|(_, job)| job.text.clone()).collect();
        let (busy, queue) = std::sync::mpsc::channel();
        restarted.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(busy))));
        restarted.take_up_what_a_stopped_daemon_left();
        let taken_up = queue.try_recv().map(|(_, job)| job.text);
        let logged = std::fs::read_to_string(&log_file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(queued.as_deref(), Ok("is the build green?"), "the control failed: the message was not queued behind the busy conversation");
        assert_eq!(left, vec!["is the build green?".to_string()], "a message acknowledged to the platform but never started was lost by the restart");
        assert_eq!(taken_up.as_deref(), Ok("is the build green?"), "the message left by the stopped daemon was not handed to its conversation");
        assert!(logged.contains("was still waiting when the daemon stopped"), "the restart did not say which message it took up: {logged}");
    }

    #[test]
    fn a_message_left_by_a_stopped_daemon_survives_a_second_stop_before_it_starts() {
        let dir = crate::storage::scratch::root().join(format!("left-twice-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, _) = a_desk(&dir);
        let mut desks = super::Desks::new(desk.clone(), super::Policy::default());
        let (busy, _queue) = std::sync::mpsc::channel();
        desks.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(busy))));
        desks.dispatch(a_message("is the build green?"));
        drop(desks);
        let first = super::Desks::new(desk.clone(), super::Policy::default());
        let after_one = first.left.len();
        drop(first);
        let second = super::Desks::new(desk, super::Policy::default());
        let after_two = second.left.len();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(after_one, 1, "the control failed: the first restart did not find the message");
        assert_eq!(after_two, 1, "a message the first restart read and had not yet started was lost by the second stop");
    }

    #[test]
    fn a_message_whose_wake_started_is_not_answered_again_after_a_restart() {
        let dir = crate::storage::scratch::root().join(format!("started-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (desk, _) = a_desk(&dir);
        let mut desks = super::Desks::new(desk.clone(), super::Policy::default());
        let (busy, queue) = std::sync::mpsc::channel();
        desks.workers.insert("5005".into(), std::sync::Arc::new(std::sync::Mutex::new(Some(busy))));
        desks.dispatch(a_message("is the build green?"));
        let (id, _) = queue.try_recv().unwrap();
        desks.waiting.started(id, &desk.log);
        drop(desks);
        let restarted = super::Desks::new(desk, super::Policy::default());
        let left = restarted.left.len();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(left, 0, "a message whose wake had started was taken up again after the restart");
    }

    #[test]
    fn a_refused_token_backs_off_says_so_once_and_reads_down_until_it_connects() {
        let dir = crate::storage::scratch::root().join(format!("outage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        crate::agents::index::install(&layout, "porter", Policy::default()).unwrap();
        let log_file = dir.join("daemon.log");
        let log = DaemonLog::open(&log_file, false).unwrap();
        let mut outage = Outage::watching(connector::Platform::Telegram, "porter");
        let refused = "Telegram returned 401 Unauthorized: Unauthorized";
        let waits: Vec<u64> = (0..8).map(|_| outage.could_not_reach(refused, &layout, Policy::default(), &log).as_secs()).collect();
        let health_down = crate::agents::index::get(&layout, "porter").unwrap().platforms.iter().find(|(p, _)| p == "telegram").map(|(_, h)| h.clone()).unwrap_or_default();
        let logged = std::fs::read_to_string(&log_file).unwrap_or_default();
        outage.recovered(&layout, Policy::default(), &log, "connected as @porter_bot");
        let health_back = crate::agents::index::get(&layout, "porter").unwrap().platforms.iter().find(|(p, _)| p == "telegram").map(|(_, h)| h.clone()).unwrap_or_default();
        let logged_after = std::fs::read_to_string(&log_file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(waits, vec![15, 30, 60, 120, 240, 480, 900, 900], "the waits do not grow to their bound");
        assert_eq!(logged.matches("is down").count(), 1, "the same refusal was logged more than once: {logged}");
        assert!(health_down.starts_with("down:") && health_down.contains("refused the bot token") && health_down.contains("platforms.telegram.token") && health_down.contains("resolute daemon restart"), "{health_down}");
        assert_eq!(health_back, "connected as @porter_bot");
        assert!(logged_after.contains("connected again after 8 failed attempt(s)"), "{logged_after}");
    }

    #[test]
    fn a_token_is_read_as_refused_by_the_status_and_code_the_platform_gave_and_nothing_else() {
        use super::{down_because, gateway_refused, token_refused};
        use crate::agents::connector::Platform;
        assert!(token_refused(Platform::Telegram, "Telegram returned 401 Unauthorized: Unauthorized"));
        assert!(!token_refused(Platform::Telegram, "Telegram returned 403 Forbidden: bot was blocked by the user"));
        assert!(!token_refused(Platform::Telegram, "Telegram returned 502 Bad Gateway: upstream 401 at the proxy"));
        assert!(!token_refused(Platform::Telegram, "error sending request for url (https://api.telegram.org/bot[redacted]/getMe): 401 hops"));
        assert!(token_refused(Platform::Discord, "Discord returned 401 Unauthorized: 401: Unauthorized"));
        assert!(!token_refused(Platform::Discord, "Discord returned 403 Forbidden: Missing Access"));
        assert!(token_refused(Platform::Discord, &gateway_refused(4004).unwrap()));
        assert!(!token_refused(Platform::Discord, &gateway_refused(4014).unwrap()));
        assert!(gateway_refused(4014).unwrap().contains("Message Content Intent"));
        assert!(gateway_refused(1000).is_none() && gateway_refused(4000).is_none() && gateway_refused(4009).is_none());
        assert!(token_refused(Platform::Slack, "Slack refused auth.test: invalid_auth"));
        assert!(token_refused(Platform::Slack, "Slack refused auth.test: token_revoked"));
        assert!(!token_refused(Platform::Slack, "Slack refused chat.postMessage: channel_not_found"));
        assert!(!token_refused(Platform::Slack, "Slack returned 403 Forbidden for auth.test: invalid_auth from the proxy"));
        let refused = down_because(Platform::Discord, &gateway_refused(4004).unwrap());
        assert!(refused.contains("platforms.discord.token") && refused.contains("resolute daemon restart"), "{refused}");
        let app = down_because(Platform::Slack, "a Socket Mode connection could not be opened: Slack refused apps.connections.open: invalid_auth");
        assert!(app.contains("`platforms.slack.app_token`") && !app.contains("`platforms.slack.token`"), "{app}");
        let intents = down_because(Platform::Discord, &gateway_refused(4014).unwrap());
        assert!(intents.starts_with("down: Discord closed the gateway with 4014") && !intents.contains("daemon restart"), "{intents}");
    }

    #[test]
    fn a_failed_send_is_told_as_the_side_it_came_from() {
        use super::{Undelivered, whose};
        use crate::agents::connector::Platform;
        let told = |undelivered| whose(Platform::Telegram, undelivered);
        let refused = told(Undelivered::There("Telegram returned 401 Unauthorized: Unauthorized".into()));
        assert!(refused.is_the_callers_fault(), "{}", refused.told());
        let down = told(Undelivered::There("Telegram returned 502 Bad Gateway: Bad Gateway".into()));
        assert!(!down.is_the_callers_fault() && !down.told().ends_with(crate::refusal::THE_DAEMONS_FAULT), "{}", down.told());
        assert!(down.told().contains("between here and Telegram"), "{}", down.told());
        let unreachable = told(Undelivered::There("error sending request".into()));
        assert!(!unreachable.told().ends_with(crate::refusal::THE_DAEMONS_FAULT), "{}", unreachable.told());
        let ours = told(Undelivered::Here("no async runtime to send over telegram".into()));
        assert!(ours.told().ends_with(crate::refusal::THE_DAEMONS_FAULT), "{}", ours.told());
        let untokened = told(Undelivered::NoToken("no token".into()));
        assert!(untokened.is_the_callers_fault(), "{}", untokened.told());
    }

    use super::*;

    fn rig(tag: &str) -> (Layout, Arc<DaemonLog>) {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-platforms-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = Layout::at(root.clone());
        let log = Arc::new(DaemonLog::open(&root.join("daemon.log"), false).unwrap());
        (layout, log)
    }

    #[test]
    fn a_new_conversation_refusal_does_not_guess_the_cause() {
        let (layout, log) = rig("new-conversation-neutral-refusal");
        install(&layout, "scout", "");
        crate::agents::index::install(&layout, "scout", Policy::default()).unwrap();
        let file = crate::agents::index::path(&layout);
        let whole = std::fs::read_to_string(&file).unwrap();
        let hold = crate::agents::uninstall::uninstall_intent_path(&layout, "scout").unwrap();
        let mut replies = Vec::new();
        std::fs::write(&hold, "unfinished removal").unwrap();
        replies.push(a_new_conversation(&layout, "scout", connector::Platform::Telegram, "room", &log).text);
        std::fs::remove_file(&hold).unwrap();
        let locked = crate::storage::lock::exclusive(&file);
        assert!(locked.was_taken());
        crate::storage::lock::LOCK_WAIT_IN_THIS_TEST.with(|wait| wait.set(Some(std::time::Duration::from_millis(10))));
        replies.push(a_new_conversation(&layout, "scout", connector::Platform::Telegram, "room", &log).text);
        crate::storage::lock::LOCK_WAIT_IN_THIS_TEST.with(|wait| wait.set(None));
        drop(locked);
        let retained = layout.root().join("agent-spend");
        std::fs::create_dir_all(&retained).unwrap();
        let absent: String = "absent".as_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
        std::fs::write(retained.join(format!("{absent}.json")), "not a spend record").unwrap();
        replies.push(a_new_conversation(&layout, "absent", connector::Platform::Telegram, "room", &log).text);
        std::fs::write(&file, "not an agent row\n").unwrap();
        replies.push(a_new_conversation(&layout, "scout", connector::Platform::Telegram, "room", &log).text);
        std::fs::write(&file, whole).unwrap();
        for text in replies {
            assert!(text.contains("could not be changed") && text.contains("operator") && text.contains("daemon log") && crate::agents::chat_words::a_terminal_step_in(&text).is_none() && !text.contains("damaged") && !text.contains('/') && !text.contains('\\'), "{text}");
        }
        let logged = std::fs::read_to_string(log.path()).unwrap();
        assert_eq!(logged.lines().filter(|line| line.contains("asked for a new conversation") && line.contains("refused it:")).count(), 4, "{logged}");
        std::fs::remove_dir_all(layout.root()).unwrap();
        eprintln!("measured uninstall hold, lock contention, retained-spend failure and index damage with neutral copy");
    }

    #[test]
    fn every_platform_keeps_ingress_and_answers_damaged_index_messages() {
        let (layout, log) = rig("damaged-index-answers");
        crate::agents::index::install(&layout, "scout", Policy::default()).unwrap();
        crate::agents::index::activate(&layout, "scout", Policy::default()).unwrap();
        let file = crate::agents::index::path(&layout);
        let whole = std::fs::read_to_string(&file).unwrap();
        for agent in ["scout", THE_OWN_AGENT] {
            for platform in [connector::Platform::Telegram, connector::Platform::Discord, connector::Platform::Slack] {
                for damaged in ["not an agent row\n".to_string(), format!("{whole}{{"), format!("garbage\n{whole}")] {
                    std::fs::write(&file, &damaged).unwrap();
                    assert!(takes_messages(&layout, agent), "{} ingress stalled", platform.as_str());
                    if damaged.contains(&whole) {
                        assert!(crate::agents::index::get(&layout, "scout").is_ok(), "a bad line hid a good query row");
                    }
                    let before = std::fs::read_to_string(log.path()).unwrap_or_default().lines().count();
                    let response = answer(&layout, layout.root(), agent, "", platform, "room", "damaged index probe", connector::PlatformPolicy::default(), &platform::Router::new(), &log, false, None, &Vec::new);
                    assert!(response.session.is_none() && response.text.contains("operator") && response.text.contains("daemon log") && crate::agents::chat_words::a_terminal_step_in(&response.text).is_none() && !response.text.contains("index.jsonl") && !response.text.contains("line ") && !response.text.contains(&file.to_string_lossy().to_string()), "{}: {}", platform.as_str(), response.text);
                    let logged = std::fs::read_to_string(log.path()).unwrap();
                    assert_eq!(logged.lines().count(), before + 1, "one refused message needs one diagnostic");
                    let last = logged.lines().last().unwrap();
                    assert!(last.contains("index.jsonl") && last.contains("line "), "the diagnostic omitted the damaged line: {last}");
                    assert_eq!(std::fs::read_to_string(&file).unwrap(), damaged, "a refusal rewrote the damaged index");
                }
            }
        }
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(takes_messages(&layout, "scout"), "an unreadable file stopped ingress");
        let response = answer(&layout, layout.root(), "scout", "", connector::Platform::Telegram, "room", "unreadable file probe", connector::PlatformPolicy::default(), &platform::Router::new(), &log, false, None, &Vec::new);
        assert!(response.session.is_none() && response.text.contains("operator") && response.text.contains("daemon log") && crate::agents::chat_words::a_terminal_step_in(&response.text).is_none() && !response.text.contains("index.jsonl") && !response.text.contains("line "), "{}", response.text);
        let new = a_new_conversation(&layout, "scout", connector::Platform::Telegram, "room", &log);
        assert!(new.text.contains("operator") && new.text.contains("daemon log") && crate::agents::chat_words::a_terminal_step_in(&new.text).is_none() && !new.text.contains("index.jsonl") && !new.text.contains("line "), "the new-conversation refusal leaked its diagnostic: {}", new.text);
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, &whole).unwrap();
        assert!(takes_messages(&layout, "scout"));
        crate::agents::index::apply(&layout, "scout", crate::agents::lifecycle::Trigger::Pause, Policy::default()).unwrap();
        assert!(takes_messages(&layout, "scout"), "a paused agent must stay connected to answer that it is paused");
        crate::agents::index::install(&layout, "inactive", Policy::default()).unwrap();
        assert!(!takes_messages(&layout, "inactive"), "a registered agent changed ingress policy");
        let retained = layout.root().join("agent-spend");
        std::fs::create_dir_all(&retained).unwrap();
        let absent: String = "absent".as_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
        std::fs::write(retained.join(format!("{absent}.json")), "not a spend record").unwrap();
        assert!(crate::agents::index::read_every_row(&layout).is_ok(), "the control damaged the index instead of retained spend");
        assert!(crate::agents::index::state_of(&layout, "absent").is_err(), "the control did not damage retained spend");
        assert!(!takes_messages(&layout, "absent"), "a retained-spend error opened ingress with a healthy index");
        crate::agents::index::apply(&layout, "scout", crate::agents::lifecycle::Trigger::Resume, Policy::default()).unwrap();
        let removal = crate::agents::uninstall::uninstall_intent_path(&layout, "scout").unwrap();
        std::fs::write(removal, "unfinished removal").unwrap();
        assert!(!takes_messages(&layout, "scout"), "an uninstall hold changed ingress policy");
        std::fs::write(&file, "not an agent row\n").unwrap();
        assert!(crate::agents::index::read_every_row(&layout).is_err());
        assert!(!takes_messages(&layout, "scout"), "a damaged index bypassed the uninstall hold");
        std::fs::remove_dir_all(layout.root()).unwrap();
        eprintln!("measured all three platforms and both agent kinds on garbage, torn tails and mixed rows; repair restored state policy");
    }

    #[test]
    fn a_fallback_token_cannot_claim_a_bot_another_installed_agent_names() {
        let (layout, log) = rig("fallback-claimed-bot");
        install(&layout, "owner", "\n[platforms]\ntelegram='@owned_bot'\n");
        install(&layout, "fallback", "");
        let stop = AtomicBool::new(false);
        let identified = identified(connector::Platform::Telegram, "fallback", "", &layout, Policy::default(), &log, &stop, || {
            stop.store(true, Ordering::SeqCst);
            Ok("@owned_bot".into())
        });
        assert!(identified.is_none(), "the fallback bypassed an installed bot identity");
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn a_fallback_and_declared_channel_cannot_both_poll_the_same_owned_bot() {
        let (layout, log) = rig("fallback-own-bot");
        install(&layout, "owner", "\n[platforms]\ntelegram='@owned_bot'\n");
        let stop = AtomicBool::new(false);
        let found = identified(connector::Platform::Telegram, "owner", "", &layout, Policy::default(), &log, &stop, || {
            stop.store(true, Ordering::SeqCst);
            Ok("@owned_bot".into())
        });
        assert!(found.is_none(), "the same bot could be polled by its declared and fallback channels");
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    fn install(layout: &Layout, name: &str, platforms: &str) {
        let dir = crate::agents::identity::install_dir(layout, name).expect("an agent directory");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(crate::agents::identity::MANIFEST_FILE),
            format!(
                "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 summary = \"Research\"\nlicense = \"AGPL-3.0\"\n\n\
                 [identity]\nrole = \"researcher\"\npersona = \"Scout validates sources.\"\n\n\
                 [memory]\nscope = \"agent\"\n\n\
                 [schedule]\ntype = \"event-driven\"\n{platforms}"
            ),
        )
        .unwrap();
    }

    fn config(body: &str) -> crate::config::Config {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-platformscfg-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("user")).unwrap();
        std::fs::create_dir_all(dir.join("project")).unwrap();
        let body = body.replace("allowed_chat_ids =", "allowed_user_ids = [\"42\"]\nallowed_chat_ids =");
        let body = match body.contains("[agent_runtime]\n") {
            true => body.replacen("[agent_runtime]\n", "[agent_runtime]\nmulti_agent = true\n", 1),
            false => format!("[agent_runtime]\nmulti_agent = true\n{body}"),
        };
        std::fs::write(dir.join("user/config.toml"), body).unwrap();
        crate::config::load(&crate::config::load::Paths {
            system_dir: dir.join("system"),
            user_dir: dir.join("user"),
            project_dir: dir.join("project"),
        })
        .expect("test config")
    }

    #[test]
    fn an_existing_bot_without_a_person_list_remains_connected_and_names_its_reach() {
        let (layout, log) = rig("person-list-upgrade");
        install(&layout, "connected-bot", "\n[platforms]\ntelegram='@connected_bot'\n");
        let config = crate::config::from_str_for_test("[agent_runtime]\nmulti_agent = true\n[platforms]\nallowed_chat_ids=['12345']\n[platforms.telegram]\ntoken='123:configured-bot-token'\n");
        let (open, _) = channels(&layout, Some(&config), &log);
        assert_eq!(open.len(), 1);
        let written = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap();
        assert!(written.contains("connected-bot") && written.contains("Telegram") && written.contains("group conversations are blocked") && written.contains("The manual explains this under \"Allowing people\"."), "{written}");
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    fn the_own_agents_config(body: &str) -> crate::config::Config {
        crate::config::from_str_for_test(body)
    }

    #[test]
    fn with_multi_agent_off_a_token_and_an_allowlist_connect_the_own_agent_and_nothing_is_said_about_nobody_answering() {
        let (layout, log) = rig("own-agent-connects");
        install(&layout, "scout", "\n[platforms]\ntelegram = \"@scout_research_bot\"\n");
        let cfg = the_own_agents_config("[agent_runtime]\nanswers_messages = \"scout\"\n[platforms]\nallowed_user_ids = ['42']\nallowed_chat_ids = ['12345']\n[platforms.telegram]\ntoken = '123:ABC'\n[platforms.discord]\ntoken = 'discord-token'\n");
        let (telegram, mut router) = channels(&layout, Some(&cfg), &log);
        let discord = discord_channels(&layout, Some(&cfg), &mut router, &log);
        let slack = slack_channels(&layout, Some(&cfg), &mut router, &log);
        let unanswered = tokens_nobody_answers(&layout, Some(&cfg));
        let written = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(layout.root());
        assert_eq!(telegram.iter().map(|channel| (channel.agent.as_str(), channel.declared_identity.as_str())).collect::<Vec<_>>(), vec![(THE_OWN_AGENT, "")], "{written}");
        assert_eq!(discord.iter().map(|channel| channel.agent.as_str()).collect::<Vec<_>>(), vec![THE_OWN_AGENT], "{written}");
        assert!(slack.is_empty(), "a platform with no token was connected: {written}");
        assert!(unanswered.is_empty(), "{unanswered:?}");
        assert!(!written.contains("no installed agent names this bot") && !written.contains("declares Slack identity"), "{written}");
    }

    #[test]
    fn pausing_the_own_agent_by_a_name_an_installed_agent_also_has_is_refused_naming_both() {
        let (layout, _log) = rig("own-agent-name-clash");
        install(&layout, "spark", "");
        let clashing = the_own_agents_config("[operator]\nagent_name = \"Spark\"\n");
        let distinct = the_own_agents_config("[operator]\nagent_name = \"Ember\"\n");
        let refused = names_the_own_agent(Some(&clashing), &layout, "spark");
        let by_word = names_the_own_agent(Some(&clashing), &layout, THE_OWN_AGENT_BY_WORD);
        let by_name = names_the_own_agent(Some(&distinct), &layout, "ember");
        let the_agent = names_the_own_agent(Some(&distinct), &layout, "spark");
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(refused.as_ref().is_err_and(|why| why.contains("Spark") && why.contains("`spark`") && why.contains("own")), "a name both agents answer to was taken for one of them: {refused:?}");
        assert_eq!((by_word, by_name, the_agent), (Ok(true), Ok(true), Ok(false)), "the control failed: `own`, an unshared display name or an installed agent's own name was misread");
    }

    #[test]
    fn with_multi_agent_off_the_own_agent_is_named_who_answers_chat_and_takes_messages() {
        let (layout, _log) = rig("own-agent-named");
        let named = the_own_agents_config("[operator]\nagent_name = \"Spark\"\n");
        let unnamed = the_own_agents_config("");
        let multi = the_own_agents_config("[agent_runtime]\nmulti_agent = true\n");
        assert!(the_own_agent_answers(Some(&unnamed)) && the_own_agent_answers(None) && !the_own_agent_answers(Some(&multi)));
        assert_eq!(who_answers_chat(Some(&named), &layout, "telegram"), "Spark");
        assert_eq!(who_answers_chat(Some(&unnamed), &layout, "slack"), THE_OWN_AGENT_UNNAMED);
        assert_eq!(who_answers_chat(Some(&multi), &layout, "telegram"), "", "the control failed: with multi-agent on and nothing installed somebody answers");
        assert!(takes_messages(&layout, THE_OWN_AGENT), "the install's own agent does not take messages");
        assert!(!takes_messages(&layout, "scout"), "the control failed: an agent with no index row takes messages");
        assert!(crate::agents::identity::check_agent_name(THE_OWN_AGENT).is_err(), "an installed agent could take the own agent's name");
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn with_answer_chat_off_the_own_agent_stays_connected_and_tells_each_chat_that_chat_is_off() {
        let (layout, log) = rig("own-agent-off-stays-connected");
        answer_chat(&layout, false).unwrap();
        let connected_while_off = takes_messages(&layout, THE_OWN_AGENT);
        let ask = |paused_at_receipt: bool| answer(&layout, layout.root(), THE_OWN_AGENT, "", connector::Platform::Telegram, "5005", "are you there?", connector::PlatformPolicy::default(), &platform::Router::new(), &log, paused_at_receipt, None, &Vec::new);
        let sent_while_off = ask(true);
        let waiting_when_it_went_off = ask(false);
        answer_chat(&layout, true).unwrap();
        let connected_when_on = takes_messages(&layout, THE_OWN_AGENT);
        let (unread, _) = rig("own-agent-index-unread");
        std::fs::create_dir_all(crate::agents::index::path(&unread).parent().unwrap()).unwrap();
        std::fs::write(crate::agents::index::path(&unread), "not an agent row\n").unwrap();
        let connected_unread = takes_messages(&unread, THE_OWN_AGENT);
        let _ = std::fs::remove_dir_all(layout.root());
        let _ = std::fs::remove_dir_all(unread.root());
        assert!(connected_while_off, "with Answer chat off the own agent stops taking messages, so Telegram keeps them and they are answered late once chat is on");
        assert!(connected_when_on, "the control failed: with Answer chat on the own agent does not take messages");
        assert!(connected_unread, "an unreadable index must keep ingress connected so each message receives a repair answer");
        assert!(sent_while_off.session.is_none() && sent_while_off.text.contains("paused") && sent_while_off.text.contains("will not run later"), "a message sent while chat is off was not told so: {}", sent_while_off.text);
        assert!(waiting_when_it_went_off.session.is_none() && waiting_when_it_went_off.text.contains("before it was answered") && waiting_when_it_went_off.text.contains("will not run later"), "a message that was waiting when chat went off, or when the daemon stopped, was not told that chat went off before it was answered: {}", waiting_when_it_went_off.text);
    }

    #[test]
    fn a_token_no_agent_answers_is_named_in_the_log_with_its_fix() {
        let (layout, log) = rig("nobody-answers");
        install(&layout, "scout", "");
        let cfg = config("[agent_runtime]\nanswers_messages = \"house\"\n[platforms.telegram]\ntoken = \"123:ABC\"\n[platforms.discord]\ntoken = \"discord-token\"\n[platforms.slack]\ntoken = \"xoxb-token\"\napp_token = \"xapp-token\"\n");
        let (telegram, mut router) = channels(&layout, Some(&cfg), &log);
        let discord = discord_channels(&layout, Some(&cfg), &mut router, &log);
        let slack = slack_channels(&layout, Some(&cfg), &mut router, &log);
        let written = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(telegram.is_empty() && discord.is_empty() && slack.is_empty(), "the control failed: a bot nobody answers was connected");
        for platform in ["Telegram", "Discord", "Slack"] {
            assert!(
                written.contains(&format!("A {platform} token is configured, but no installed agent names this bot")) && written.contains("is `house`, which is not an installed agent") && written.contains("resolute daemon restart"),
                "a {platform} token nobody answers was dropped without a word: {written}"
            );
        }
    }

    #[test]
    fn the_page_is_given_each_token_no_agent_answers_and_not_one_an_agent_answers() {
        let (layout, _log) = rig("unanswered-for-the-page");
        install(&layout, "scout", "");
        let cfg = config("[platforms.telegram]\ntoken = \"123:ABC\"\n[platforms.discord]\ntoken = \"discord-token\"\n[agent_runtime]\nanswers_messages = \"scout\"\n");
        let answered = tokens_nobody_answers(&layout, Some(&cfg));
        let alone = config("[platforms.telegram]\ntoken = \"123:ABC\"\n");
        let unanswered = tokens_nobody_answers(&layout, Some(&alone));
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(answered.is_empty(), "the control failed: tokens the assistant answers were named as answered by nobody: {answered:?}");
        assert_eq!(unanswered.len(), 1, "{unanswered:?}");
        assert!(unanswered[0].starts_with("A Telegram token is configured, but no installed agent names this bot"), "{unanswered:?}");
    }

    #[test]
    fn a_token_that_only_sends_reminders_is_not_called_unanswered() {
        let (layout, log) = rig("reminders-only");
        install(&layout, "scout", "");
        let cfg = config("[schedule]\nreminder_delivery = \"telegram\"\nreminder_destination = \"12345\"\n[platforms.telegram]\ntoken = \"123:ABC\"\n[platforms.discord]\ntoken = \"discord-token\"\n");
        let (telegram, mut router) = channels(&layout, Some(&cfg), &log);
        let discord = discord_channels(&layout, Some(&cfg), &mut router, &log);
        let written = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(telegram.is_empty() && discord.is_empty());
        assert!(!written.contains("A Telegram token is configured"), "a token kept to send reminders was logged as a bot nobody answers: {written}");
        assert!(written.contains("A Discord token is configured, but no installed agent names this bot"), "the control failed: a token nobody answers and no reminder uses was not named: {written}");
    }

    #[test]
    fn an_agent_with_no_platform_section_is_not_polled_for() {
        let (layout, log) = rig("noplatform");
        install(&layout, "scout", "");
        let cfg = config("[platforms.telegram]\ntoken = \"123:ABC\"\n");
        assert!(channels(&layout, Some(&cfg), &log).0.is_empty());
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn a_declared_identity_with_no_token_is_reported_rather_than_silently_skipped() {
        let (layout, log) = rig("notoken");
        install(
            &layout,
            "scout",
            "\n[platforms]\ntelegram = \"@scout_research_bot\"\n",
        );
        assert!(channels(&layout, Some(&config("")), &log).0.is_empty());
        let written = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        assert!(
            written.contains("no `[platforms.telegram] token`"),
            "{written}"
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn a_configured_channel_carries_the_identity_the_manifest_declares() {
        let (layout, log) = rig("configured");
        install(
            &layout,
            "scout",
            "\n[platforms]\ntelegram = \"@scout_research_bot\"\n",
        );
        let cfg = config(
            "[platforms.telegram]\ntoken = \"123:ABC\"\napi_base_url = \"http://127.0.0.1:9\"\n",
        );
        let (open, _) = channels(&layout, Some(&cfg), &log);
        assert!(open.is_empty(), "a channel with no allowlist was connected");
        let written = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        assert!(written.contains("is not connected to Telegram") && written.contains("allowed_chat_ids"), "{written}");
        let cfg = config(
            "[platforms]\nallowed_chat_ids = [\"12345\"]\n\n[platforms.telegram]\ntoken = \"123:ABC\"\napi_base_url = \"http://127.0.0.1:9\"\n",
        );
        let (found, _) = channels(&layout, Some(&cfg), &log);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].agent, "scout");
        assert_eq!(found[0].declared_identity, "@scout_research_bot");
        assert_eq!(found[0].api_base_url, "http://127.0.0.1:9");
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn an_allowlist_reaches_the_channel_and_is_what_filters_a_chat() {
        let (layout, log) = rig("allowlist");
        install(
            &layout,
            "scout",
            "\n[platforms]\ntelegram = \"@scout_research_bot\"\n",
        );
        let cfg = config(
            "[platforms]\nallowed_chat_ids = [\"12345\"]\n\n\
             [platforms.telegram]\ntoken = \"123:ABC\"\n",
        );
        let (found, _) = channels(&layout, Some(&cfg), &log);
        assert_eq!(found[0].allowed_chat_ids, vec!["12345".to_string()]);
        assert!(connector::chat_permitted(
            &found[0].allowed_chat_ids,
            "12345"
        ));
        assert!(!connector::chat_permitted(
            &found[0].allowed_chat_ids,
            "999"
        ));
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn starting_with_nothing_configured_starts_no_threads_and_says_so() {
        let (layout, log) = rig("none");
        let connectors = start(layout.clone(), None, Policy::default(), log);
        connectors.stop();
        let written = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        assert!(
            written.contains("no platform channels configured"),
            "{written}"
        );
        let _ = std::fs::remove_dir_all(layout.root());
    }

    fn a_platform_that_records() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let writing = std::sync::Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut raw = Vec::new();
                let mut buffer = [0u8; 65536];
                loop {
                    let read = stream.read(&mut buffer).unwrap_or(0);
                    raw.extend_from_slice(&buffer[..read]);
                    let text = String::from_utf8_lossy(&raw).into_owned();
                    let whole = text.split_once("\r\n\r\n").is_some_and(|(head, rest)| {
                        let length = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        rest.len() >= length
                    });
                    if read == 0 || whole { break; }
                }
                let request = String::from_utf8_lossy(&raw).into_owned();
                let line = request.lines().next().unwrap_or_default().to_string();
                writing.lock().unwrap().push(request);
                let body = if line.contains("getUploadURLExternal") {
                    format!("{{\"ok\":true,\"upload_url\":\"http://127.0.0.1:{port}/upload/F1\",\"file_id\":\"F1\"}}")
                } else if line.contains("/getFile") {
                    "{\"ok\":true,\"result\":{\"file_path\":\"documents/file_1.txt\"}}".to_string()
                } else if line.contains("/file/bot") || line.contains("/attachments/") || line.contains("/private/") {
                    "INBOUND-BYTES".to_string()
                } else if line.contains("/channels/") {
                    "{\"id\":\"1\"}".to_string()
                } else {
                    "{\"ok\":true,\"result\":{\"message_id\":1}}".to_string()
                };
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        (format!("http://127.0.0.1:{port}"), seen)
    }

    fn a_desk_on(dir: &std::path::Path, platform: super::connector::Platform, base: &str) -> super::Desk {
        crate::sandbox::redaction::HELD_KEYS_IN_THIS_TEST.with(|held| *held.borrow_mut() = Some(Vec::new()));
        std::fs::create_dir_all(dir.join("agents").join("porter")).unwrap();
        let (mut desk, _) = a_desk(dir);
        desk.platform = platform;
        desk.api_base_url = base.to_string();
        desk.token = "test-token".into();
        desk.app_token = "xapp-test".into();
        desk.allowed_chat_ids = vec!["5005".into(), "dm:5005".into(), "T1:D5005".into(), "-1005005".into(), "G1:5005".into(), "T1:C5005".into()];
        desk.allowed_user_ids = vec!["42".into()];
        desk
    }

    fn a_message_in(platform: super::connector::Platform, private: bool, sender: &str) -> super::Job {
        let conversation = match (platform, private) {
            (super::connector::Platform::Telegram, true) => "5005",
            (super::connector::Platform::Discord, true) => "dm:5005",
            (super::connector::Platform::Slack, true) => "T1:D5005",
            (super::connector::Platform::Telegram, false) => "-1005005",
            (super::connector::Platform::Discord, false) => "G1:5005",
            (super::connector::Platform::Slack, false) => "T1:C5005",
        };
        super::Job { request_id: crate::session::live::new_id(), in_progress: false, completed_reply: None, conversation: conversation.into(), sender: Some(sender.into()), ..a_message("send me the report") }
    }

    fn an_offer(layout: &super::Layout, session: &str, name: &str, bytes: Option<&[u8]>, length: u64, caption: Option<&str>) -> String {
        let folder = layout.root().join("offered");
        std::fs::create_dir_all(&folder).unwrap();
        let source = folder.join(name);
        match bytes {
            Some(bytes) => std::fs::write(&source, bytes).unwrap(),
            None => std::fs::File::create(&source).unwrap().set_len(length).unwrap(),
        }
        let mut asked = serde_json::json!({"path": source});
        if let Some(caption) = caption { asked["caption"] = serde_json::json!(caption); }
        let outcome = crate::tools::exec::run("Offer", &asked, layout.root());
        assert!(outcome.success, "{:?}", outcome.error);
        let fields = outcome.events[0].1.clone();
        let event = crate::events::Event::new(0, crate::events::clock::iso8601(0), session, "file_offer", fields.clone());
        std::fs::create_dir_all(layout.session(session)).unwrap();
        std::fs::write(layout.session_events(session), format!("{}\n", event.to_json())).unwrap();
        fields["offer_id"].as_str().unwrap().to_string()
    }

    const PLATFORMS: [super::connector::Platform; 3] = [super::connector::Platform::Telegram, super::connector::Platform::Discord, super::connector::Platform::Slack];

    #[test]
    fn an_offer_made_in_the_turn_reaches_each_platform_as_a_file() {
        for platform in PLATFORMS {
            let dir = crate::storage::scratch::root().join(format!("offer-{}-{}-{:?}", platform.as_str(), std::process::id(), std::thread::current().id()));
            let _ = std::fs::remove_dir_all(&dir);
            let (base, seen) = a_platform_that_records();
            let desk = a_desk_on(&dir, platform, &base);
            let offer = an_offer(&desk.layout, "s_offer", "report.txt", Some(b"QUARTERLY-FIGURES"), 0, Some("the figures"));
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let answer = super::Answer { text: "here it is".into(), session: Some("s_offer".into()), offers: vec![(offer, Some("the figures".into()))] };
            super::send_the_reply(&desk, &runtime, &a_message_in(platform, true, "42"), &answer);
            let told = flags_for(&desk.layout);
            let sent = seen.lock().unwrap().join("\n----\n");
            let _ = std::fs::remove_dir_all(&dir);
            assert!(sent.contains("here it is"), "{}: the control failed: the reply never reached the platform: {sent}", platform.as_str());
            assert!(sent.contains("QUARTERLY-FIGURES") && sent.contains("report.txt"), "{}: the offered file did not reach the platform: {sent}", platform.as_str());
            assert!(sent.contains("the figures"), "{}: the caption did not reach the platform: {sent}", platform.as_str());
            assert!(told.is_empty(), "{}: a delivered file was told to the operator as lost: {told:?}", platform.as_str());
            let way = match platform {
                super::connector::Platform::Telegram => "POST /bottest-token/sendDocument",
                super::connector::Platform::Discord => "name=\"files[0]\"; filename=\"report.txt\"",
                super::connector::Platform::Slack => "POST /upload/F1",
            };
            assert!(sent.contains(way), "{}: the file was not sent the platform's way ({way}): {sent}", platform.as_str());
            if platform == super::connector::Platform::Slack {
                assert!(sent.contains("files.completeUploadExternal") && sent.contains("channel_id=5005"), "the Slack upload was not shared to the conversation: {sent}");
                let upload = sent.split("\n----\n").find(|request| request.starts_with("POST /upload/F1")).unwrap();
                assert!(!upload.contains("test-token"), "the bot token went to the upload address: {upload}");
            }
        }
    }

    #[test]
    fn an_offer_over_the_platform_limit_is_said_with_the_way_to_the_dashboard() {
        for platform in PLATFORMS {
            let dir = crate::storage::scratch::root().join(format!("offer-big-{}-{}-{:?}", platform.as_str(), std::process::id(), std::thread::current().id()));
            let _ = std::fs::remove_dir_all(&dir);
            let (base, seen) = a_platform_that_records();
            let desk = a_desk_on(&dir, platform, &base);
            let most = super::connector::most_file_bytes(platform);
            let offer = an_offer(&desk.layout, "s_big", "dataset.bin", None, most + 1, None);
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let answer = super::Answer { text: "done".into(), session: Some("s_big".into()), offers: vec![(offer, None)] };
            super::send_the_reply(&desk, &runtime, &a_message_in(platform, true, "42"), &answer);
            let sent = seen.lock().unwrap().join("\n----\n");
            let _ = std::fs::remove_dir_all(&dir);
            assert!(sent.contains("dataset.bin") && sent.contains(&format!("is {} bytes", most + 1)) && sent.contains("Download it from the dashboard") && sent.contains("s_big"), "{}: a file over the limit was not said with the way to the dashboard: {sent}", platform.as_str());
            assert!(!sent.contains("filename=") && !sent.contains("getUploadURLExternal"), "{}: a file over the platform limit was sent: {sent}", platform.as_str());
        }
    }

    #[test]
    fn an_offer_over_the_platform_limit_is_said_without_being_read_while_a_person_key_is_held() {
        let (send, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut said = Vec::new();
            for platform in PLATFORMS {
                let dir = crate::storage::scratch::root().join(format!("offer-held-{}-{}-{:?}", platform.as_str(), std::process::id(), std::thread::current().id()));
                let _ = std::fs::remove_dir_all(&dir);
                let (base, seen) = a_platform_that_records();
                let desk = a_desk_on(&dir, platform, &base);
                crate::sandbox::redaction::HELD_KEYS_IN_THIS_TEST.with(|held| *held.borrow_mut() = Some(vec![[7u8; 32]]));
                let most = super::connector::most_file_bytes(platform);
                let offer = an_offer(&desk.layout, "s_held", "dataset.bin", None, most + 1, None);
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                let answer = super::Answer { text: "done".into(), session: Some("s_held".into()), offers: vec![(offer, None)] };
                super::send_the_reply(&desk, &runtime, &a_message_in(platform, true, "42"), &answer);
                said.push((platform, most, seen.lock().unwrap().join("\n----\n")));
                let _ = std::fs::remove_dir_all(&dir);
            }
            let _ = send.send(said);
        });
        let said = heard.recv_timeout(std::time::Duration::from_secs(30)).expect("with a person key held, an offer over the platform limit was read for the key instead of refused by its size: it did not finish within 30 seconds");
        for (platform, most, sent) in said {
            assert!(sent.contains("dataset.bin") && sent.contains(&format!("is {} bytes", most + 1)) && sent.contains("Download it from the dashboard"), "{}: {sent}", platform.as_str());
        }
    }

    #[test]
    fn an_offer_in_a_group_or_to_someone_not_allowed_is_said_to_wait_on_the_dashboard() {
        for platform in PLATFORMS {
            for (private, sender) in [(false, "42"), (true, "77")] {
                let dir = crate::storage::scratch::root().join(format!("offer-group-{}-{private}-{}-{:?}", platform.as_str(), std::process::id(), std::thread::current().id()));
                let _ = std::fs::remove_dir_all(&dir);
                let (base, seen) = a_platform_that_records();
                let mut desk = a_desk_on(&dir, platform, &base);
                if private {
                    desk.allowed_chat_ids.retain(|chat| !matches!(chat.as_str(), "5005" | "dm:5005" | "T1:D5005"));
                }
                let offer = an_offer(&desk.layout, "s_group", "report.txt", Some(b"QUARTERLY-FIGURES"), 0, None);
                let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                let answer = super::Answer { text: "here it is".into(), session: Some("s_group".into()), offers: vec![(offer, None)] };
                super::send_the_reply(&desk, &runtime, &a_message_in(platform, private, sender), &answer);
                let sent = seen.lock().unwrap().join("\n----\n");
                let _ = std::fs::remove_dir_all(&dir);
                assert!(sent.contains("here it is"), "{}: the control failed: the reply did not reach the platform: {sent}", platform.as_str());
                assert!(sent.contains("report.txt") && sent.contains("is waiting on the dashboard") && sent.contains("s_group"), "{} private={private}: the file was not said to wait on the dashboard: {sent}", platform.as_str());
                assert!(!sent.contains("QUARTERLY-FIGURES") && !sent.contains("filename=") && !sent.contains("getUploadURLExternal"), "{} private={private}: the file was sent outside a private conversation with an allowed person: {sent}", platform.as_str());
            }
        }
    }

    #[test]
    fn a_file_sent_on_each_platform_is_fetched_within_the_upload_ceilings() {
        for platform in PLATFORMS {
            let dir = crate::storage::scratch::root().join(format!("fetch-{}-{}-{:?}", platform.as_str(), std::process::id(), std::thread::current().id()));
            let _ = std::fs::remove_dir_all(&dir);
            let (base, seen) = a_platform_that_records();
            let desk = a_desk_on(&dir, platform, &base);
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            let locator = match platform {
                super::connector::Platform::Telegram => "FILE-ID".to_string(),
                super::connector::Platform::Discord => format!("{base}/attachments/1/notes.txt"),
                super::connector::Platform::Slack => format!("{base}/private/F1/notes.txt"),
            };
            let most = super::connector::most_bytes_kept_from_one_file();
            let files = [
                super::connector::FileSent { name: "notes.txt".into(), bytes: Some(13), locator: locator.clone() },
                super::connector::FileSent { name: "huge.bin".into(), bytes: Some(most + 1), locator: locator.clone() },
                super::connector::FileSent { name: "elsewhere.txt".into(), bytes: None, locator: "https://files.example.net/a.txt".into() },
            ];
            let arrived = super::the_files_sent(&desk, &runtime, &super::Job { request_id: crate::session::live::new_id(), in_progress: false, completed_reply: None, files: files.to_vec(), ..a_message_in(platform, true, "42") });
            let sent = seen.lock().unwrap().clone();
            let before = sent.len();
            let refused = super::the_files_sent(&desk, &runtime, &super::Job { request_id: crate::session::live::new_id(), in_progress: false, completed_reply: None, files: files.to_vec(), ..a_message_in(platform, false, "77") });
            let after = seen.lock().unwrap().len();
            assert_eq!(refused, vec![super::connector::Arrived { name: String::new(), held: Err(super::connector::SENDER_NOT_ALLOWED.to_string()) }], "{}: a file from someone not on the allowed list was taken", platform.as_str());
            assert_eq!(after, before, "{}: a file from someone not on the allowed list was fetched", platform.as_str());
            let _ = std::fs::remove_dir_all(&dir);
            assert_eq!(arrived[0].held, Ok(b"INBOUND-BYTES".to_vec()), "{}: the control failed: a file sent on the platform was not fetched: {sent:?}", platform.as_str());
            assert!(arrived[1].held.as_ref().is_err_and(|why| why.contains(&format!("at most {most} bytes"))), "{}: a file over the upload ceiling was fetched: {:?}", platform.as_str(), arrived[1].held);
            let requests = match platform { super::connector::Platform::Telegram => 4, _ => 1 };
            if platform != super::connector::Platform::Telegram {
                assert!(arrived[2].held.as_ref().is_err_and(|why| why.contains("not one the platform serves files from")), "{}: a file address on another host was fetched: {:?}", platform.as_str(), arrived[2].held);
            }
            assert_eq!(sent.len(), requests, "{}: a request went out for a file that should not be fetched: {sent:?}", platform.as_str());
            if platform == super::connector::Platform::Slack {
                assert!(sent[0].contains("Bearer test-token"), "the Slack file was fetched without the bot token: {}", sent[0]);
            }
            if platform == super::connector::Platform::Discord {
                assert!(!sent[0].contains("test-token"), "the Discord token went with a file fetch: {}", sent[0]);
            }
        }
    }

}

#[cfg(test)]
mod stalled_rest_rows {
    #[test]
    fn a_stalled_poll_rests_longer_each_round_and_never_past_the_bound() {
        let rests: Vec<_> = (1..=12).map(super::stalled_rest).collect();
        assert_eq!(rests[0], super::BACKOFF, "the first stalled round does not rest the connector's usual backoff");
        assert!(rests.windows(2).all(|pair| pair[1] >= pair[0]), "a stalled round rested less than the one before: {rests:?}");
        assert!(rests[2] > rests[0], "the rest does not grow while the poll stays stalled: {rests:?}");
        assert!(rests.iter().all(|rest| *rest <= super::STALLED_REST_MOST), "a stalled round rested past the bound: {rests:?}");
        assert_eq!(*rests.last().unwrap(), super::STALLED_REST_MOST);
    }
}

#[cfg(test)]
mod durable_values {
    use super::*;

    fn fixture(label: &str) -> (Layout, DaemonLog) {
        let root = crate::storage::scratch::root().join(format!("telegram-{label}-{}-{}", std::process::id(), crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("agents/porter")).unwrap();
        (Layout::at(&root), DaemonLog::stderr_only())
    }
    #[test]
    fn a_telegram_connector_that_cannot_start_is_recorded_as_down_where_doctor_reads_it() {
        let (layout, log) = fixture("did-not-start");
        crate::agents::index::activate(&layout, "porter", Policy::default()).unwrap();
        telegram_did_not_start(&layout, "porter", Policy::default(), &log, "no async runtime (planted)", true);
        let recorded = crate::agents::index::get(&layout, "porter").map(|entry| entry.platforms);
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(
            recorded.as_ref().is_ok_and(|platforms| platforms.iter().any(|(platform, said)| platform == "telegram" && said.starts_with("down: no async runtime"))),
            "a connector that never started left no health for doctor or the page to name: {recorded:?}"
        );
    }

    #[test]
    fn a_connector_that_cannot_start_says_restart_only_where_nothing_tries_again() {
        let said = |tried_again: bool| {
            let (layout, log) = fixture("did-not-start-arms");
            crate::agents::index::activate(&layout, "porter", Policy::default()).unwrap();
            telegram_did_not_start(&layout, "porter", Policy::default(), &log, "no async runtime (planted)", tried_again);
            let recorded = crate::agents::index::get(&layout, "porter").ok().and_then(|entry| entry.platforms.into_iter().find(|(platform, _)| platform == "telegram").map(|(_, said)| said)).unwrap_or_default();
            let _ = std::fs::remove_dir_all(layout.root());
            recorded
        };
        let retried = said(true);
        let not_retried = said(false);
        assert!(retried.contains("starts again by itself") && !retried.contains("Then restart the daemon"), "a connector its supervisor starts again tells the operator to restart the daemon: {retried}");
        assert!(not_retried.contains("Then restart the daemon"), "the control failed: a connector nothing starts again does not say how to start it: {not_retried}");
        assert!(SLACK_EVENTS_REPAIR.contains("opens it again by itself") && !SLACK_EVENTS_REPAIR.contains("resolute daemon stop"), "{SLACK_EVENTS_REPAIR}");
    }

    #[test]
    fn a_restart_count_starts_over_after_a_healthy_run() {
        let first = std::time::Duration::from_secs(15);
        let short = std::time::Duration::from_secs(5);
        let mut ended = 0;
        let mut rests = Vec::new();
        for _ in 0..4 {
            let rest;
            (ended, rest) = the_rest_after_an_end(ended, short, A_RUN_THIS_LONG_WAS_HEALTHY, first);
            rests.push(rest.as_secs());
        }
        assert_eq!(rests, vec![15, 30, 60, 120], "the control failed: ends in a row did not grow the rest");
        let (after_healthy, rest) = the_rest_after_an_end(ended, A_RUN_THIS_LONG_WAS_HEALTHY, A_RUN_THIS_LONG_WAS_HEALTHY, first);
        assert_eq!((after_healthy, rest.as_secs()), (1, 15), "an end after a long healthy run waited as if it followed the earlier crashes");
        assert_eq!(the_rest_after_an_end(40, short, A_RUN_THIS_LONG_WAS_HEALTHY, first).1, LONGEST_BACKOFF, "the rest is not held to 15 minutes");
    }

    #[test]
    fn an_update_record_that_cannot_be_read_says_what_it_holds_and_how_to_set_it_aside() {
        let (layout, _) = fixture("unreadable-record");
        std::fs::write(layout.agents().join("porter").join(UPDATES_TAKEN_FILE), "this is not a database, and it is long enough to be read as one").unwrap();
        let path = layout.root().join("daemon.log");
        let log = DaemonLog::open(&path, false).unwrap();
        let taken = UpdatesTaken::for_the_agent(&layout, "porter", Policy::default(), &log);
        let said = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(taken.unavailable.get(), "the control failed: a record that is not a database was opened");
        assert!(
            said.contains("ids of the Telegram updates") && said.contains("Moving it aside is safe") && said.contains("reads it again by itself") && !said.contains("resolute daemon stop"),
            "the operator is asked to repair a file without being told what it holds or whether setting it aside is safe: {said}"
        );
    }

    #[test]
    fn independent_telegram_readers_claim_and_begin_each_update_once() {
        let (layout, log) = fixture("independent-reader-42");
        let mut first = UpdatesTaken::for_the_agent(&layout, "porter", Policy::default(), &log);
        let mut second = UpdatesTaken::for_the_agent(&layout, "porter", Policy::default(), &log);
        assert!(!first.already(42) && !second.already(42));
        assert!(first.take(42, &log));
        assert!(!second.take(42, &log));
        assert!(first.begin_work(42).unwrap());
        assert!(!second.begin_work(42).unwrap());
        drop(first);drop(second);
        let reopened = UpdatesTaken::for_the_agent(&layout, "porter", Policy::default(), &log);
        assert!(reopened.already(42));
        assert!(!reopened.begin_work(42).unwrap());
        std::fs::remove_dir_all(layout.root()).unwrap();
        eprintln!("independent Telegram readers both observe untaken; unique insert and work_started admit one, including reopen");
    }

    #[test]
    fn an_old_telegram_update_stays_taken_after_the_cache_fills_and_reopens() {
        let (layout, log) = fixture("retained-updates");
        let mut taken = UpdatesTaken::for_the_agent(&layout, "porter", Policy::default(), &log);
        for id in 1..=513 { taken.take(id, &log); }
        drop(taken);
        let reopened = UpdatesTaken::for_the_agent(&layout, "porter", Policy::default(), &log);
        assert!(reopened.already(1), "the oldest update was reopened after 512 newer arrivals");
        std::fs::remove_dir_all(layout.root()).unwrap();
    }
    #[test]
    fn one_failed_read_of_the_update_record_does_not_close_it_for_good() {
        use std::os::unix::fs::PermissionsExt;
        let (layout, log) = fixture("transient-updates");
        let mut taken = UpdatesTaken::for_the_agent(&layout, "porter", Policy::default(), &log);
        assert!(taken.take(1, &log), "the control failed: the first update was not taken");
        let record = layout.agents().join("porter/telegram-updates-taken.sqlite");
        let mode = std::fs::metadata(&record).unwrap().permissions().mode();
        std::fs::set_permissions(&record, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::File::open(&record).is_ok();
        let _ = taken.already(2);
        std::fs::set_permissions(&record, std::fs::Permissions::from_mode(mode)).unwrap();
        let second = taken.take(2, &log);
        let first_still = taken.already(1);
        std::fs::remove_dir_all(layout.root()).unwrap();
        if readable_anyway {
            crate::enforcement::stood_down("a Telegram update record this account may not read", Some("this account read a mode-000 file, so it bypasses file permissions"), "a run as an ordinary account");
            return;
        }
        assert!(second, "one failed read closed the update record until the daemon restarts, so every later update is refused");
        assert!(first_still, "the control: the first update is no longer known as taken");
    }

    #[test]
    fn a_backup_checkpoints_and_holds_the_telegram_record_without_stopping_its_writes() {
        let (layout, log) = fixture("held-updates");
        let mut taken = UpdatesTaken::for_the_agent(&layout, "porter", Policy::default(), &log);
        assert!(taken.take(1, &log), "the control failed: the first update was not taken");
        let record = layout.agents().join("porter").join(UPDATES_TAKEN_FILE);
        let relative = record.strip_prefix(layout.root()).unwrap().to_path_buf();
        let flushed = crate::storage::stores::checkpoint_every_database(&layout, &crate::storage::stores::Roots::under_home(&layout));
        let held = flushed.as_ref().ok().filter(|flushed| flushed.contains(&relative)).map(|_| crate::storage::stores::hold_still(&layout, std::slice::from_ref(&relative)));
        let started = std::time::Instant::now();
        let written = taken.take(2, &log);
        let took = started.elapsed();
        drop(held);
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(flushed.as_ref().is_ok_and(|flushed| flushed.contains(&relative)), "a backup copies the Telegram update record without checkpointing or holding it: {flushed:?}");
        assert!(written && took < std::time::Duration::from_secs(1), "holding the Telegram record for a backup stopped the connector writing it (written {written}, after {took:?})");
    }

    #[test]
    fn a_record_another_reader_holds_while_it_would_change_mode_still_takes_updates() {
        let (layout, log) = fixture("busy-mode-switch");
        let record = layout.agents().join("porter").join(UPDATES_TAKEN_FILE);
        rusqlite::Connection::open(&record).unwrap().execute_batch("CREATE TABLE taken (id INTEGER PRIMARY KEY); PRAGMA user_version=1;").unwrap();
        let reader = rusqlite::Connection::open(&record).unwrap();
        reader.execute_batch("BEGIN").unwrap();
        let _: i64 = reader.query_row("SELECT count(*) FROM taken", [], |row| row.get(0)).unwrap();
        let started = std::time::Instant::now();
        let mut taken = UpdatesTaken::for_the_agent(&layout, "porter", Policy::default(), &log);
        let opened_in = started.elapsed();
        reader.execute_batch("COMMIT").unwrap();
        let mode: String = reader.query_row("PRAGMA journal_mode", [], |row| row.get(0)).unwrap();
        drop(reader);
        let took = taken.take(1, &log);
        std::fs::remove_dir_all(layout.root()).unwrap();
        eprintln!("mode switch under a held SHARED lock: opened in {opened_in:?}, mode left {mode}, take(1) {took}");
        assert_eq!(mode, "delete", "the control failed: the switch to write-ahead logging went through under a reader's lock, so nothing here measures a failed switch");
        assert!(took, "a record another reader held while the connector changed its mode turned the connector off until restart");
    }

    #[test]
    fn an_unreadable_telegram_record_does_not_reopen_updates() {
        let (layout, log) = fixture("unreadable-updates");
        std::fs::write(layout.agents().join("porter/telegram-updates-taken.json"), b"not a record").unwrap();
        let reopened = UpdatesTaken::for_the_agent(&layout, "porter", Policy::default(), &log);
        assert!(reopened.already(7), "unreadable history was treated as no earlier update");
        std::fs::remove_dir_all(layout.root()).unwrap();
    }
    #[test]
    fn a_telegram_update_is_not_admitted_when_its_record_cannot_be_written() {
        use std::os::unix::fs::PermissionsExt;
        let (layout, log) = fixture("unwritten-update");
        let mut taken = UpdatesTaken::for_the_agent(&layout, "porter", Policy::default(), &log);
        let directory = layout.agents().join("porter");
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o500)).unwrap();
        let admitted = taken.take(7, &log);
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!admitted, "the connector may dispatch an update whose durable claim failed");
        std::fs::remove_dir_all(layout.root()).unwrap();
    }
}
