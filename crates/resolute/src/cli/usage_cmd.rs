use crate::gateway::usage::{self, SessionUsage, Usage};
use crate::storage::Layout;

pub struct Output {
    pub lines: Vec<String>,
    pub ok: bool,
    pub failure_exit: crate::cli::Exit,
}

impl Output {
    fn ok(lines: Vec<String>) -> Output {
        Output { lines, ok: true, failure_exit: crate::cli::Exit::General }
    }

    fn failed(message: impl Into<String>) -> Output {
        Output {
            lines: vec![message.into()],
            ok: false,
            failure_exit: crate::cli::Exit::General,
        }
    }
}

pub const USAGE: &str = "usage: resolute usage [<session-id>] [--all] [--category session|mcp] [--json]\n\
     \x20      resolute usage --project [<path>] | --by-model | --balance";

pub fn for_session(layout: &Layout, cfg: Option<&crate::config::Config>, session_id: &str) -> Option<SessionUsage> {
    read_usage(layout, cfg, session_id).ok().flatten()
}

pub fn read_usage(
    layout: &Layout,
    cfg: Option<&crate::config::Config>,
    session_id: &str,
) -> Result<Option<SessionUsage>, String> {
    let meta = crate::session::Meta::read(layout, session_id);
    if !layout.session_events(session_id).is_file() {
        return Ok(None);
    }
    let reading = crate::session::reading::of_session(layout, session_id).map_err(|err| {
        format!(
            "Session {session_id}'s log {} could not be read ({err}), so its usage is not \
             counted here.",
            layout.session_events(session_id).display()
        )
    })?;

    let mut totals = SessionUsage {
        session_id: session_id.to_string(),
        model: meta
            .as_ref()
            .map(|m| m.model_id.clone())
            .unwrap_or_default(),
        adapter: String::new(),
        provider: String::new(),
        turns: 0,
        usage: Vec::new(),
        auxiliary_indices:Vec::new(),
        served_by: Vec::new(),
        not_whole: crate::session::reading::faults_notice(session_id, &reading),
    };

    (totals.adapter, totals.provider) =
        usage::who_serves(layout, cfg, meta.as_ref().map(|m| m.model_id.as_str()));
    let mut chosen = Some(totals.model.clone());
    let mut fell_back: Option<String> = None;
    for event in &reading.events {
        crate::session::chosen::follow_the_serving_model(&mut chosen, &mut fell_back, event);
        if !matches!(event.event_type.as_str(), "model_turn" | "auxiliary_spend") {
            continue;
        }
        totals.served_by.push(if event.event_type == "auxiliary_spend" {
            event.payload.get("model_id").and_then(serde_json::Value::as_str).unwrap_or_default().to_string()
        } else { fell_back.clone().or_else(|| chosen.clone()).unwrap_or_default() });
        if event.event_type == "model_turn" { totals.turns += 1; } else {totals.auxiliary_indices.push(totals.usage.len());}
        let reported = |key: &str| event.payload.get(key).and_then(serde_json::Value::as_u64);
        let prompt_tokens = event.payload.get("tokens_in").and_then(serde_json::Value::as_u64);
        let completion_tokens = event.payload.get("tokens_out").and_then(serde_json::Value::as_u64);
        totals.usage.push(Usage {
            prompt_tokens,
            completion_tokens,
            total_tokens: reported("total_tokens"),
            cost: event
                .payload
                .get("cost")
                .and_then(serde_json::Value::as_f64),
            cached_tokens: reported(usage::CACHED_TOKENS),
            cache_write_tokens: reported(usage::CACHE_WRITE_TOKENS),
            reasoning_tokens: reported(usage::REASONING_TOKENS),
        });
    }
    if let Some(now) = chosen.filter(|now| !now.is_empty() && *now != totals.model) {
        (totals.adapter, totals.provider) = usage::who_serves(layout, cfg, Some(&now));
        totals.model = now;
    }
    Ok(Some(totals))
}

const BILLING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

fn sessions_could_not_be_listed(layout: &Layout) -> Option<String> {
    crate::storage::listing::read_dir(&layout.sessions())
        .could_not_look()
        .map(|why| {
            crate::storage::listing::could_not_look_notice("The sessions on this machine", why)
        })
}

fn all_sessions(layout: &Layout) -> Vec<String> {
    let listing = crate::storage::listing::read_dir(&layout.sessions());
    let mut found: Vec<(std::time::SystemTime, String)> = listing
        .read_entries()
        .iter()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let id = e.file_name().to_string_lossy().into_owned();
            let modified = e.metadata().ok()?.modified().ok()?;
            layout
                .session_events(&id)
                .exists()
                .then_some((modified, id))
        })
        .collect();
    found.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    found.into_iter().map(|(_, id)| id).collect()
}

#[derive(Debug)]
struct Ask {
    session: Option<String>,
    all: bool,
    project: Option<Option<String>>,
    by_model: bool,
    balance: bool,
    category: Option<usage::Category>,
    json: bool,
}

fn parse(args: &[&str]) -> Result<Ask, String> {
    let mut ask = Ask {
        session: None,
        all: false,
        project: None,
        by_model: false,
        balance: false,
        category: None,
        json: false,
    };
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "--all" => ask.all = true,
            "--json" => ask.json = true,
            "--by-model" => ask.by_model = true,
            "--balance" => ask.balance = true,
            "--project" => {
                let path = rest
                    .clone()
                    .next()
                    .filter(|next| !next.starts_with('-'))
                    .map(|next| next.to_string());
                if path.is_some() {
                    rest.next();
                }
                ask.project = Some(path);
            }
            "--category" => {
                let Some(name) = rest.next() else {
                    return Err(format!(
                        "`--category` needs a name. One of: {}.",
                        usage::Category::names()
                    ));
                };
                ask.category = Some(usage::Category::parse(name).ok_or_else(|| {
                    format!(
                        "`{name}` is not a spend category. One of: {}.",
                        usage::Category::names()
                    )
                })?);
            }
            id if !id.starts_with('-') && ask.session.is_none() => {
                ask.session = Some(id.to_string());
            }
            _ => return Err(USAGE.to_string()),
        }
    }
    let scopes = [
        ("--all", ask.all),
        ("--project", ask.project.is_some()),
        ("--by-model", ask.by_model),
        ("--balance", ask.balance),
    ];
    let asked: Vec<&str> = scopes
        .iter()
        .filter(|(_, on)| *on)
        .map(|(name, _)| *name)
        .collect();
    if asked.len() > 1 {
        return Err(format!(
            "{} each ask for a different report, so only one can be answered. \
             Pick one.",
            asked.join(" and ")
        ));
    }
    if !asked.is_empty() && ask.session.is_some() {
        return Err(format!(
            "`{}` reports across sessions and a session id reports one. Ask for \
             one or the other.",
            asked[0]
        ));
    }
    if ask.all && ask.session.is_some() {
        return Err(
            "`--all` reads every session and a session id reads one. Ask for one or the other."
                .to_string(),
        );
    }
    Ok(ask)
}

pub fn run(layout: &Layout, cfg: Option<&crate::config::Config>, args: &[&str]) -> Output {
    let ask = match parse(args) {
        Ok(ask) => ask,
        Err(message) => return Output::failed(message),
    };
    if !ask.balance && ask.session.is_none()
        && let Some(said) = sessions_could_not_be_listed(layout)
    {
        return Output::failed(match ask.json {
            true => serde_json::json!({"unreadable": [said]}).to_string(),
            false => said,
        });
    }
    if ask.all {
        return everything(layout, cfg, &ask);
    }
    if ask.balance {
        return balance(layout, cfg, &ask);
    }
    if let Some(path) = &ask.project {
        return project(layout, cfg, &ask, path.as_deref());
    }
    if ask.by_model {
        return by_model(layout, cfg, &ask, None);
    }
    let chosen = match &ask.session {
        Some(id) => Some(id.clone()),
        None => all_sessions(layout).first().cloned(),
    };
    match chosen {
        Some(id) => one(layout, cfg, &id, &ask),
        None if ask.json => Output::ok(vec![serde_json::json!({"sessions": []}).to_string()]),
        None => match sessions_could_not_be_listed(layout) {
            Some(said) => Output {
                lines: vec![said],
                ok: false,
                failure_exit: crate::cli::Exit::General,
            },
            None => Output::ok(vec![
                "No sessions yet. `resolute run` starts one.".to_string(),
            ]),
        },
    }
}

fn one(layout: &Layout, cfg: Option<&crate::config::Config>, session_id: &str, ask: &Ask) -> Output {
    let session = match read_usage(layout, cfg, session_id) {
        Ok(Some(session)) => session,
        Ok(None) => {
            return Output {
                lines: vec![format!("No session `{session_id}`. `resolute sessions` lists them.")],
                ok: false,
                failure_exit: crate::cli::Exit::NotFound,
            };
        }
        Err(why) => return Output::failed(why),
    };
    let mcp = match mcp_spend(layout, session_id) {
        Ok(mcp) => mcp,
        Err(why) => return Output::failed(why),
    };
    if ask.json {
        return Output {
            lines: vec![session_json(&session, &mcp, ask.category).to_string()],
            ok: session.not_whole.is_none(),
            failure_exit: crate::cli::Exit::General,
        };
    }

    let mut lines = Vec::new();
    if ask.category != Some(usage::Category::Mcp) {
        lines.extend(session.render().lines().map(str::to_string));
    }
    if ask.category != Some(usage::Category::Session) {
        lines.extend(mcp_lines(&session, &mcp, ask.category.is_some()));
    }
    let Some(said) = session.not_whole.clone() else {
        return Output::ok(lines);
    };
    lines.push(String::new());
    lines.push(said);
    Output { lines, ok: false, failure_exit: crate::cli::Exit::General }
}

fn mcp_spend(layout: &Layout, session_id: &str) -> Result<usage::McpSpend, String> {
    let mut spend = usage::McpSpend::default();
    let text = match crate::storage::atomic::read_regular_text(layout.session_events(session_id)) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(spend),
        Err(err) => {
            return Err(format!(
                "Session {session_id}'s log {} could not be read ({err}), so its MCP spend is not \
                 counted here.",
                layout.session_events(session_id).display()
            ));
        }
    };
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(event) = crate::events::Event::from_json(line) else {
            continue;
        };
        let tokens = |value: Option<&serde_json::Value>| {
            let get = |key: &str| {
                value
                    .and_then(|v| v.get(key))
                    .and_then(serde_json::Value::as_u64)
            };
            (get("prompt_tokens"), get("completion_tokens"))
        };
        let str_field = |event: &crate::events::Event, key: &str| {
            event
                .payload
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        match event.event_type.as_str() {
            crate::mcp::sampling::SERVED_EVENT => {
                let (prompt_tokens, completion_tokens) = tokens(event.payload.get("usage"));
                spend.records.push(usage::McpRecord {
                    server: str_field(&event, "server"),
                    relayed_to: None,
                    prompt_tokens,
                    completion_tokens,
                    cost: event
                        .payload
                        .get("cost")
                        .and_then(serde_json::Value::as_f64),
                });
            }
            crate::mcp::broker::RELAY_SAMPLING_EVENT => {
                let (prompt_tokens, completion_tokens) = tokens(event.payload.get("usage"));
                spend.records.push(usage::McpRecord {
                    server: str_field(&event, "source_server"),
                    relayed_to: Some(str_field(&event, "target_server")),
                    prompt_tokens,
                    completion_tokens,
                    cost: None,
                });
            }
            crate::mcp::broker::RELAY_EVENT => {
                spend.relays += 1;
            }
            _ => {}
        }
    }
    Ok(spend)
}

fn mcp_lines(session: &SessionUsage, spend: &usage::McpSpend, asked_for: bool) -> Vec<String> {
    if spend.is_empty() {
        return if asked_for {
            vec![
                format!(
                    "MCP spend - session {} {}",
                    session.session_id,
                    usage::PROVIDER_LABEL
                ),
                "=".repeat(50),
                "No MCP server sampled or relayed in this session.".to_string(),
            ]
        } else {
            Vec::new()
        };
    }
    let mut lines = vec![
        String::new(),
        format!("MCP spend {}", usage::PROVIDER_LABEL),
        "-".repeat(50),
        format!(
            "Sampling requests: {} served by this session's model, {} relayed to another server",
            spend.served_here(),
            spend.relayed()
        ),
        format!("Relayed tool calls: {}", spend.relays),
        format!("Prompt tokens: {}", spend.count_summary("prompt_tokens").said()),
        format!("Completion tokens: {}", spend.count_summary("completion_tokens").said()),
        format!("Total tokens: {}", spend.count_summary("total_tokens").said()),
    ];
    if spend.by_server().len() > 1 || !spend.records.is_empty() {
        lines.push("Per server:".to_string());
        for (server, own) in spend.by_server() {
            lines.push(format!(
                "  {server}: {} request(s), {} tokens, {}",
                own.records.len(),
                own.count_summary("total_tokens").said(),
                own.money().said(&session.adapter, &session.provider)
            ));
        }
    }
    lines.push(format!(
        "Cost: {}",
        spend.money().said(&session.adapter, &session.provider)
    ));
    lines.push(format!(
        "  attributed to session {} - not to either server",
        crate::mcp::broker::cost_attribution(&session.session_id)
    ));
    lines
}

fn session_json(
    session: &SessionUsage,
    mcp: &usage::McpSpend,
    only: Option<usage::Category>,
) -> serde_json::Value {
    let mut categories = serde_json::Map::new();
    if only != Some(usage::Category::Mcp) {
        categories.insert(
            usage::Category::Session.as_str().to_string(),
            serde_json::json!({
                "turns": session.turns,
                "unreported_turns": session.unreported_turns(),
                "prompt_tokens": session.prompt_tokens(),
                "completion_tokens": session.completion_tokens(),
                usage::CACHED_TOKENS: session.cached_tokens(),
                usage::CACHE_WRITE_TOKENS: session.cache_write_tokens(),
                usage::REASONING_TOKENS: session.reasoning_tokens(),
                "total_tokens": session.total_tokens(),
                "cost": session.cost(),"cost_completeness":session.money(),"token_completeness":session.token_completeness(),
            }),
        );
    }
    if only != Some(usage::Category::Session) {
        let by_server: serde_json::Map<String, serde_json::Value> = mcp
            .by_server()
            .into_iter()
            .map(|(server, own)| {
                (
                    server,
                    serde_json::json!({
                        "requests": own.records.len(),
                        "served_here": own.served_here(),
                        "relayed": own.relayed(),
                        "prompt_tokens": own.prompt_tokens(),
                        "completion_tokens": own.completion_tokens(),
                        "total_tokens": own.total_tokens(),
                        "cost": own.cost(), "cost_completeness":own.money(), "token_completeness":own.token_completeness(),
                    }),
                )
            })
            .collect();
        categories.insert(
            usage::Category::Mcp.as_str().to_string(),
            serde_json::json!({
                "requests": mcp.records.len(),
                "served_here": mcp.served_here(),
                "relayed": mcp.relayed(),
                "relayed_tool_calls": mcp.relays,
                "prompt_tokens": mcp.prompt_tokens(),
                "completion_tokens": mcp.completion_tokens(),
                "total_tokens": mcp.total_tokens(),
                "cost": mcp.cost(),"cost_completeness":mcp.money(),"token_completeness":mcp.token_completeness(),
                "by_server": by_server,
            }),
        );
    }
    serde_json::json!({
        "session": session.session_id,
        "model": session.model,
        "cost_label": usage::PROVIDER_LABEL,
        "log_is_whole": session.not_whole.is_none(),
        "categories": categories,
    })
}

struct Read<T> {
    found: Vec<T>,
    unreadable: Vec<String>,
}

fn sessions_with_project(layout: &Layout, cfg: Option<&crate::config::Config>) -> Read<(SessionUsage, String)> {
    let mut read = Read { found: Vec::new(), unreadable: Vec::new() };
    for id in all_sessions(layout) {
        let project = crate::session::Meta::read(layout, &id)
            .map(|m| m.project_path)
            .unwrap_or_default();
        match read_usage(layout, cfg, &id) {
            Ok(Some(session)) => read.found.push((session, project)),
            Ok(None) => {}
            Err(why) => read.unreadable.push(why),
        }
    }
    read
}

fn with_what_was_not_read(mut out: Output, unreadable: &[String]) -> Output {
    if unreadable.is_empty() {
        return out;
    }
    out.lines.push(String::new());
    out.lines.extend(unreadable.iter().cloned());
    out.ok = false;
    out
}

fn failed_if_any_was_not_read(mut out: Output, unreadable: &[String]) -> Output {
    out.ok &= unreadable.is_empty();
    out
}

fn the_directory_meant(path: &str) -> String {
    let given = std::path::Path::new(path);
    let absolute = match given.is_absolute() {
        true => given.to_path_buf(),
        false => std::env::current_dir()
            .map(|dir| dir.join(given))
            .unwrap_or_else(|_| given.to_path_buf()),
    };
    if let Ok(real) = std::fs::canonicalize(&absolute) {
        return real.display().to_string();
    }
    let mut lexical = std::path::PathBuf::new();
    for part in absolute.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                lexical.pop();
            }
            other => lexical.push(other),
        }
    }
    lexical.display().to_string()
}

fn project(layout: &Layout, cfg: Option<&crate::config::Config>, ask: &Ask, path: Option<&str>) -> Output {
    let scope = match path {
        Some(path) => path.to_string(),
        None => match std::env::current_dir() {
            Ok(dir) => dir.display().to_string(),
            Err(err) => {
                return Output::failed(format!(
                    "The current directory could not be read ({err}), so there is no \
                     project to report on. Name one: `resolute usage --project <path>`."
                ));
            }
        },
    };
    let given = scope;
    let scope = the_directory_meant(&given);
    let read = sessions_with_project(layout, cfg);
    let unreadable = read.unreadable;
    let mine: Vec<SessionUsage> = read
        .found
        .into_iter()
        .filter(|(_, project)| the_directory_meant(project) == scope)
        .map(|(session, _)| session)
        .collect();

    if ask.json {
        return failed_if_any_was_not_read(Output::ok(vec![
            serde_json::json!({
                "project": scope,
                "unreadable": unreadable,
                "sessions": mine.len(),
                "cost": total_cost(&mine),"cost_missing":total_money(&mine).missing,
                "by_model": model_rows(&by_serving_model(layout, cfg, &mine))
                    .into_iter()
                    .map(|row| serde_json::json!({
                        "model": row.model,
                        "sessions": row.sessions,
                        "cost": row.cost,"cost_missing":row.cost_missing,
                        "adapter": row.adapter,
                    }))
                    .collect::<Vec<_>>(),
            })
            .to_string(),
        ]), &unreadable);
    }
    if mine.is_empty() {
        return with_what_was_not_read(Output::ok(vec![format!(
            "No sessions have been run in `{scope}`{}. `resolute usage --all` lists \
             every session this installation holds.",
            match given == scope {
                true => String::new(),
                false => format!(" (`{given}` resolves to it)"),
            }
        )]), &unreadable);
    }

    let heading = format!("Project: {scope} - Usage {}", usage::PROVIDER_LABEL);
    let mut lines = vec![
        heading.clone(),
        "=".repeat(heading.chars().count().min(78)),
        format!("Sessions: {}", mine.len()),
        format!("Total cost: {}", total_cost_line(&mine)),
        String::new(),
    ];
    lines.extend(breakdown_lines(&by_serving_model(layout, cfg, &mine)));
    with_what_was_not_read(Output::ok(lines), &unreadable)
}

fn by_model(layout: &Layout, cfg: Option<&crate::config::Config>, ask: &Ask, scope: Option<&str>) -> Output {
    let read = sessions_with_project(layout, cfg);
    let unreadable = read.unreadable;
    let sessions: Vec<SessionUsage> = read
        .found
        .into_iter()
        .filter(|(_, project)| {
            scope.is_none_or(|scope| the_directory_meant(project) == the_directory_meant(scope))
        })
        .map(|(session, _)| session)
        .collect();
    if ask.json {
        return failed_if_any_was_not_read(Output::ok(vec![
            serde_json::json!({
                "unreadable": unreadable,
                "by_model": model_rows(&by_serving_model(layout, cfg, &sessions))
                    .into_iter()
                    .map(|row| serde_json::json!({
                        "model": row.model,
                        "sessions": row.sessions,
                        "cost": row.cost,"cost_missing":row.cost_missing,
                        "adapter": row.adapter,
                    }))
                    .collect::<Vec<_>>(),
            })
            .to_string(),
        ]), &unreadable);
    }
    if sessions.is_empty() {
        if let Some(said) = sessions_could_not_be_listed(layout) {
            return Output {
                lines: vec![said],
                ok: false,
                failure_exit: crate::cli::Exit::General,
            };
        }
        return with_what_was_not_read(Output::ok(vec![
            "No sessions yet. `resolute run` starts one.".to_string(),
        ]), &unreadable);
    }
    let mut lines = vec![
        format!("Usage by model {}", usage::PROVIDER_LABEL),
        "=".repeat(50),
    ];
    lines.extend(breakdown_lines(&by_serving_model(layout, cfg, &sessions)));
    with_what_was_not_read(Output::ok(lines), &unreadable)
}

struct ModelRow {
    model: String,
    sessions: usize,
    cost: Option<f64>,
    cost_missing: usize,
    adapter: String,
    provider: String,
}

fn by_serving_model(layout: &Layout, cfg: Option<&crate::config::Config>, sessions: &[SessionUsage]) -> Vec<SessionUsage> {
    let mut parts = Vec::new();
    for session in sessions {
        if session.served_by.len() != session.usage.len() || session.served_by.iter().all(|model| *model == session.model) {
            parts.push(session.clone());
            continue;
        }
        let mut models: Vec<&String> = Vec::new();
        for model in &session.served_by {
            if !models.contains(&model) {
                models.push(model);
            }
        }
        for model in models {
            let usage: Vec<Usage> = session
                .usage
                .iter()
                .zip(&session.served_by)
                .filter(|(_, by)| *by == model)
                .map(|(usage, _)| *usage)
                .collect();
            let (adapter, provider) = if *model == session.model {
                (session.adapter.clone(), session.provider.clone())
            } else {
                usage::who_serves(layout, cfg, Some(model))
            };
            let selected: Vec<usize> = session.served_by.iter().enumerate().filter(|(_,by)| *by == model).map(|(index,_)|index).collect();
            let auxiliary_indices:Vec<usize> = selected.iter().enumerate().filter(|(_,old)| session.auxiliary_indices.contains(old)).map(|(new,_)|new).collect();
            parts.push(SessionUsage {
                model: model.clone(),
                adapter,
                provider,
                turns: (usage.len()-auxiliary_indices.len()) as u32,
                auxiliary_indices,
                served_by: vec![model.clone(); usage.len()],
                usage,
                ..session.clone()
            });
        }
    }
    parts
}

fn model_rows(sessions: &[SessionUsage]) -> Vec<ModelRow> {
    let mut by_id: std::collections::BTreeMap<String, Vec<&SessionUsage>> =
        std::collections::BTreeMap::new();
    for session in sessions {
        by_id
            .entry(session.model.clone())
            .or_default()
            .push(session);
    }
    by_id
        .into_iter()
        .map(|(model, group)| ModelRow {
            model,
            sessions: group.len(),
            cost: usage::Money::merge(group.iter().map(|s|s.money())).value(),
            cost_missing: group.iter().map(|s|s.money().missing).sum(),
            adapter: group.first().map(|s| s.adapter.clone()).unwrap_or_default(),
            provider: group.first().map(|s| s.provider.clone()).unwrap_or_default(),
        })
        .collect()
}

fn total_money(sessions:&[SessionUsage])->usage::Money {usage::Money::merge(sessions.iter().map(|s|s.money()))}
fn total_cost(sessions:&[SessionUsage])->Option<f64>{total_money(sessions).value()}

fn one_backend<'a>(sessions: impl Iterator<Item = &'a SessionUsage>) -> (&'a str, &'a str) {
    let served: std::collections::BTreeSet<(&str, &str)> = sessions
        .map(|s| (s.adapter.as_str(), s.provider.as_str()))
        .collect();
    if served.len() == 1 {
        served.iter().next().copied().unwrap_or_default()
    } else {
        ("", "")
    }
}

fn total_cost_line(sessions: &[SessionUsage]) -> String {
    let (adapter, provider) = one_backend(sessions.iter());
    total_money(sessions).said(adapter, provider)
}

fn breakdown_lines(sessions: &[SessionUsage]) -> Vec<String> {
    let mut lines = vec!["Per-model breakdown:".to_string()];
    for row in model_rows(sessions) {
        let name = if row.model.is_empty() {
            "(model not recorded)".to_string()
        } else {
            row.model.clone()
        };
        lines.push(format!(
            "  {:<24} {} ({} session(s))",
            crate::cli::table::cell(format!("{name}:")),
            crate::cli::table::cell(usage::Money {known:row.cost.unwrap_or(0.0),reported:usize::from(row.cost.is_some()),missing:row.cost_missing}.said(&row.adapter,&row.provider) ),
            crate::cli::table::cell(row.sessions )
        ));
    }
    lines
}

fn balance(layout: &Layout, cfg: Option<&crate::config::Config>, ask: &Ask) -> Output {
    let model_id = all_sessions(layout)
        .first()
        .and_then(|id| crate::session::Meta::read(layout, id))
        .map(|meta| meta.model_id);
    let (adapter, config_key) = usage::who_serves(layout, cfg, model_id.as_deref());
    let capabilities = usage::capabilities(&config_key);

    if !capabilities.supports_account_balance {
        if ask.json {
            return Output::ok(vec![
                serde_json::json!({
                    "adapter": adapter,
                    "supports_account_balance": false,
                    "balance": serde_json::Value::Null,
                })
                .to_string(),
            ]);
        }
        return Output::ok(vec![
            format!(
                "{}{}.",
                usage::NO_ACCOUNT_BALANCE,
                if config_key.is_empty() {
                    String::new()
                } else {
                    format!(" (`{config_key}`)")
                }
            ),
            "Per-session cost is still reported: `resolute usage` shows the last \
             session and `resolute usage --all` shows every one."
                .to_string(),
        ]);
    }

    let (installed, _) = crate::gateway::store::scan(&layout.models());
    let serving = usage::the_model_that_serves(&installed, cfg, model_id.as_deref());
    let figures = match query(cfg, serving.as_deref(), &adapter, &config_key) {
        Ok(figures) => figures,
        Err(message) => return Output::failed(message),
    };

    if ask.json {
        return Output::ok(vec![
            serde_json::json!({
                "adapter": adapter,
                "supports_account_balance": true,
                "balance": balance_json(&figures),
            })
            .to_string(),
        ]);
    }
    Output::ok(render_balance(&figures, &adapter, &config_key))
}

fn query(
    cfg: Option<&crate::config::Config>,
    serving: Option<&str>,
    adapter: &str,
    config_key: &str,
) -> Result<crate::gateway::billing::Balance, String> {
    let endpoints = usage::billing_endpoints(config_key);
    if endpoints.is_empty() {
        return Err(format!(
            "`{adapter}` declares an account balance and names no billing endpoint, \
             so there is nothing to query. This is a fault in the build, not in your \
             configuration - please report it."
        ));
    }
    if config_key.is_empty() {
        return Err(
            "The model that served the last session is not installed, so which \
             provider to bill against is not known. `resolute models list` shows \
             what is installed."
                .to_string(),
        );
    }
    let read = |key: &str| {
        cfg.and_then(|cfg| cfg.get(key))
            .and_then(|e| e.node.as_str())
            .map(str::to_string)
            .filter(|value| !value.is_empty())
    };
    let serves_the_model = read("model.backend").as_deref() == Some(config_key);
    let its_own_address = |url: &str| {
        crate::cli::providers::find(config_key).is_some_and(|native| native.base_url.trim_end_matches('/') == url.trim().trim_end_matches('/'))
    };
    let reached = crate::cli::providers::how_this_model_is_reached(cfg, serving, config_key);
    let table = match reached.served_by_the_model_table {
        true => "model".to_string(),
        false => format!("providers.{config_key}"),
    };
    let (base_url, api_key) = match (read(&format!("providers.{config_key}.base_url")), read("model.base_url")) {
        _ if reached.served_by_the_model_table => (reached.base_url, reached.api_key),
        (None, Some(elsewhere)) if serves_the_model && !its_own_address(&elsewhere) => (Some(elsewhere), read("model.api_key")),
        _ => (reached.base_url, reached.api_key),
    };
    let Some(base_url) = base_url else {
        return Err(format!(
            "`[{table}]` has no `base_url`, so the billing endpoint \
             has no address. Set it with \
             `resolute config set {table}.base_url <url>`."
        ));
    };
    let Some(api_key) = api_key else {
        return Err(format!(
            "`[{table}]` has no `api_key`. The billing endpoint \
             reports the account behind a key, so there is nothing to ask it with. {} {}",
            crate::daemon::settings::A_CREDENTIAL_IS_KEPT_IN_THE_SECRETS_FILE,
            crate::daemon::settings::where_a_credential_goes(&format!("{table}.api_key"))
        ));
    };
    crate::gateway::billing::fetch(&base_url, &api_key, endpoints, BILLING_TIMEOUT).map_err(
        |observed| {
            let said = match &observed {
                crate::gateway::billing::BalanceError::NotSent(why) => format!("No balance was asked for `[providers.{config_key}]`. {}{}", why.chars().next().map(|first| first.to_uppercase().to_string()).unwrap_or_default(), why.chars().skip(1).collect::<String>()),
                crate::gateway::billing::BalanceError::Failed(why) => format!("The billing endpoint for `[providers.{config_key}]` did not answer: {why}."),
            };
            format!(
                "{said} No balance is shown and nothing is estimated in its \
                 place - your provider's dashboard has the figure, and per-session \
                 cost is reported by `resolute usage --all`."
            )
        },
    )
}

fn balance_json(figures: &crate::gateway::billing::Balance) -> serde_json::Value {
    serde_json::json!({
        "total_credits": figures.total_credits,
        "total_usage": figures.total_usage,
        "key_usage": figures.key_usage,
        "key_limit": figures.key_limit,
        "limit_remaining": figures.limit_remaining,
        "key_label": figures.key_label,
        "is_free_tier": figures.is_free_tier,
        "updated_at": figures.updated_at,
        "not_answered": figures.not_answered,
    })
}

fn render_balance(
    figures: &crate::gateway::billing::Balance,
    adapter: &str,
    config_key: &str,
) -> Vec<String> {
    let provider = if config_key.is_empty() {
        adapter.to_string()
    } else {
        config_key.to_string()
    };
    let mut lines = vec![
        format!("Account Balance {}", usage::PROVIDER_LABEL),
        "=".repeat(41),
    ];
    let money = |amount: f64| usage::render_cost(Some(amount), adapter, config_key);

    if figures.is_empty() {
        lines.push(format!(
            "`{provider}`'s billing endpoint answered and reported no figures. \
             Nothing is shown in their place."
        ));
        return lines;
    }

    if let Some(remaining) = figures.limit_remaining {
        lines.push(format!(
            "{provider} key limit remaining: {}",
            money(remaining)
        ));
    }
    if let Some(credits) = figures.total_credits {
        lines.push(format!("{provider} credits purchased: {}", money(credits)));
    }
    if let Some(spent) = figures.total_usage {
        lines.push(format!("{provider} spent (account): {}", money(spent)));
    }
    if let Some(spent) = figures.key_usage {
        lines.push(format!("{provider} spent (this key): {}", money(spent)));
    }
    if let Some(limit) = figures.key_limit {
        lines.push(format!("{provider} limit on this key: {}", money(limit)));
    }
    if let Some(label) = &figures.key_label {
        lines.push(format!("Key: {label}"));
    }
    if figures.is_free_tier == Some(true) {
        lines.push("This key is on the provider's free tier.".to_string());
    }
    lines.push(match &figures.updated_at {
        Some(stamp) => format!("Last updated: {stamp}"),
        None => format!(
            "Last updated: {} (when this query ran; the provider sends no stamp)",
            crate::events::clock::now_iso8601()
        ),
    });
    if figures.limit_remaining.is_none() && figures.total_credits.is_some() {
        lines.push(
            "This provider reports credits purchased and spend, not a remaining \
             balance. Both are shown as they were sent and neither is subtracted \
             from the other."
                .to_string(),
        );
    }
    for reason in &figures.not_answered {
        lines.push(format!("Not answered: {reason}"));
    }
    lines
}

fn everything(layout: &Layout, cfg: Option<&crate::config::Config>, ask: &Ask) -> Output {
    let ids = all_sessions(layout);
    let mut sessions: Vec<(SessionUsage, usage::McpSpend)> = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    for id in &ids {
        match read_usage(layout, cfg, id) {
            Ok(Some(session)) => match mcp_spend(layout, id) {
                Ok(mcp) => sessions.push((session, mcp)),
                Err(why) => unreadable.push(why),
            },
            Ok(None) => {}
            Err(why) => unreadable.push(why),
        }
    }
    if ask.json {
        return failed_if_any_was_not_read(Output::ok(vec![
            serde_json::json!({
                "unreadable": unreadable,
                "sessions": sessions
                    .iter()
                    .map(|(session, mcp)| session_json(session, mcp, ask.category))
                    .collect::<Vec<_>>(),
            })
            .to_string(),
        ]), &unreadable);
    }
    if sessions.is_empty() {
        if let Some(said) = sessions_could_not_be_listed(layout) {
            return Output {
                lines: vec![said],
                ok: false,
                failure_exit: crate::cli::Exit::General,
            };
        }
        return with_what_was_not_read(Output::ok(vec![
            "No sessions yet. `resolute run` starts one.".to_string(),
        ]), &unreadable);
    }

    let mut lines = vec![
        format!(
            "Usage across {} session(s) {}",
            sessions.len(),
            usage::PROVIDER_LABEL
        ),
        "=".repeat(50),
    ];
    let named = sessions
        .iter()
        .map(|(session, _)| crate::cli::table::cell(&(session.session_id)).display_columns())
        .chain(std::iter::once("SESSION".len()))
        .max()
        .unwrap_or("SESSION".len());
    if ask.category == Some(usage::Category::Mcp) {
        lines.push(format!(
            "{:<named$} {:>8} {:>12} {:>12} {:>10}  {}", "SESSION", "REQUESTS", "IN", "OUT", "TOTAL", "MODEL"));
        for (session, mcp) in &sessions {
            lines.push(format!(
                "{:<named$} {:>8} {:>12} {:>12} {:>10}  {}",
                crate::cli::table::cell(&session.session_id),
                mcp.records.len(),
                crate::cli::table::cell(mcp.count_summary("prompt_tokens").said()),
                crate::cli::table::cell(mcp.count_summary("completion_tokens").said()),
                crate::cli::table::cell(mcp.count_summary("total_tokens").said()),
                crate::cli::table::cell(&session.model)
            ));
        }
    } else if ask.category != Some(usage::Category::Session) {
        lines.push(format!(
            "{:<named$} {:>7} {:>12} {:>12} {:>10}  {}", "SESSION", "TURNS", "IN", "OUT", "MCP", "MODEL"));
        for (session, mcp) in &sessions {
            lines.push(format!(
                "{:<named$} {:>7} {:>12} {:>12} {:>10}  {}",
                crate::cli::table::cell(&(session.session_id)),
                crate::cli::table::cell(session.turns ),
                crate::cli::table::cell(session.count_summary("prompt_tokens").said() ),
                crate::cli::table::cell(session.count_summary("completion_tokens").said() ),
                crate::cli::table::cell(mcp.count_summary("total_tokens").said() ),
                crate::cli::table::cell(&(session.model))
            ));
        }
    } else {
        lines.push(format!(
            "{:<named$} {:>7} {:>12} {:>12}  {}", "SESSION", "TURNS", "IN", "OUT", "MODEL"));
        for (session, _) in &sessions {
            lines.push(format!(
                "{:<named$} {:>7} {:>12} {:>12}  {}",
                crate::cli::table::cell(&(session.session_id)),
                crate::cli::table::cell(session.turns ),
                crate::cli::table::cell(session.count_summary("prompt_tokens").said() ),
                crate::cli::table::cell(session.count_summary("completion_tokens").said() ),
                crate::cli::table::cell(&(session.model))
            ));
        }
    }

    let turns: u32 = sessions.iter().map(|(s, _)| s.turns).sum();
    let prompt = usage::Count::merge(sessions.iter().map(|(s,_)| s.count_summary("prompt_tokens")));
    let completion = usage::Count::merge(sessions.iter().map(|(s,_)| s.count_summary("completion_tokens")));
    lines.push(String::new());
    if ask.category != Some(usage::Category::Mcp) {
        lines.push(format!("Total turns: {turns}"));
        lines.push(format!("Prompt tokens: {}", prompt.said()));
        lines.push(format!("Completion tokens: {}", completion.said()));
        let reported_total = usage::Count::merge(sessions.iter().map(|(s,_)| s.count_summary("total_tokens")));
        lines.push(format!("Total tokens: {}", reported_total.said()));
    }
    if ask.category != Some(usage::Category::Session) {
        let mcp_prompt = usage::Count::merge(sessions.iter().map(|(_,m)|m.count_summary("prompt_tokens")));
        let mcp_completion = usage::Count::merge(sessions.iter().map(|(_,m)|m.count_summary("completion_tokens")));
        let requests: usize = sessions.iter().map(|(_, m)| m.records.len()).sum();
        lines.push(format!(
            "MCP requests: {requests}, {} prompt / {} completion tokens",
            mcp_prompt.said(),
            mcp_completion.said()
        ));
    }

    let (adapter, provider) = one_backend(sessions.iter().map(|(s, _)| s));
    let costs = usage::Money::merge(sessions.iter().map(|(session,mcp)|match ask.category {Some(usage::Category::Mcp)=>mcp.money(),_=>session.money()}));
    lines.push(format!("Cost: {}",costs.said(adapter,provider)));

    let not_whole: Vec<&String> = sessions
        .iter()
        .filter_map(|(s, _)| s.not_whole.as_ref())
        .chain(unreadable.iter())
        .collect();
    if not_whole.is_empty() {
        return Output::ok(lines);
    }
    lines.push(String::new());
    for said in not_whole {
        lines.push(said.clone());
    }
    Output {
        lines,
        ok: false,
        failure_exit: crate::cli::Exit::General,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_cross_session_total_keeps_known_money_and_token_coverage() {
        let paid = usage_of("paid", "custom", &[Some(2.0)]);
        let mut unknown = usage_of("unpriced", "custom", &[None]);
        unknown.usage[0].prompt_tokens = None;
        unknown.usage[0].total_tokens = None;
        let sessions = [paid,unknown];
        assert_eq!(total_cost(&sessions),Some(2.0));
        assert_eq!(total_money(&sessions).missing,1);
        assert!(total_cost_line(&sessions).contains("1 calls unpriced"));
        let tokens = usage::Count::merge(sessions.iter().map(|session|session.count_summary("prompt_tokens")));
        assert_eq!(tokens.known,10);
        assert_eq!(tokens.missing,1);
        assert!(tokens.said().contains("unknown"));
    }

    #[test]
    fn a_reader_and_its_json_keep_known_parts_beside_auxiliary_and_unknown_calls() {
        let (root, layout) = rig("partial-usage");
        session(&layout, "s_one", &[(10, 2)]);
        let path = layout.session_events("s_one");
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        for (seq, kind, payload) in [(50, "auxiliary_spend", serde_json::json!({"tokens_in":5,"tokens_out":1,"total_tokens":6,"cost":0.2})), (51,"model_turn",serde_json::json!({}))] {
            writeln!(file,"{}",serde_json::json!({"seq":seq,"ts":"","session":"s_one","type":kind,"payload":payload})).unwrap();
        }
        let spent = read_usage(&layout, None, "s_one").unwrap().unwrap();
        assert_eq!(spent.turns, 2);
        assert_eq!(spent.unreported_turns(), 1);
        assert_eq!(spent.prompt_tokens(), Some(15));
        let value = session_json(&spent, &usage::McpSpend::default(), None);
        assert_eq!(value["categories"]["session"]["prompt_tokens"],15);
        assert_eq!(spent.count_summary("prompt_tokens").missing,1);
        assert_eq!(value["categories"]["session"]["token_completeness"]["prompt_tokens"]["missing"],1);
        assert!(spent.render().contains("unknown"));
        std::fs::remove_dir_all(root).unwrap();
    }


    use super::*;

    fn a_host_that_records_keys() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>, std::sync::Arc<std::sync::atomic::AtomicBool>) {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/api/v1", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (keys, stopping) = (std::sync::Arc::clone(&heard), std::sync::Arc::clone(&stop));
        std::thread::spawn(move || {
            while !stopping.load(std::sync::atomic::Ordering::SeqCst) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    continue;
                };
                let _ = socket.set_nonblocking(false);
                let _ = socket.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut reader = std::io::BufReader::new(socket.try_clone().unwrap());
                let mut line = String::new();
                let _ = reader.read_line(&mut line);
                let mut key = String::from("no key");
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" { break; }
                    if header.to_ascii_lowercase().starts_with("authorization:") {
                        key = header.trim_end().rsplit(' ').next().unwrap_or_default().to_string();
                    }
                }
                keys.lock().unwrap().push(key);
                let body = r#"{"data":{"total_credits":10,"total_usage":1}}"#;
                let _ = write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        (address, heard, stop)
    }

    #[test]
    fn a_balance_on_a_setup_only_install_asks_the_providers_own_address_with_the_stored_key() {
        let (native, heard, stop) = a_host_that_records_keys();
        let _standing = crate::cli::providers::stand_in_for("openrouter", native);
        let home = crate::storage::scratch::root().join(format!("balance-setup-only-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&home).unwrap();
        let layout = Layout::at(&home);
        std::fs::write(layout.config(), "[model]\nbackend = \"openrouter\"\nid = \"openai/gpt-chosen\"\napi_key = \"secrets:openrouter.api_key\"\n").unwrap();
        std::fs::write(layout.secrets(), "[openrouter]\napi_key = \"the-key-setup-stored\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        for path in [layout.config(), layout.secrets()] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let cfg = crate::config::load_for_the_daemon(&home).unwrap_or_else(|why| panic!("the setup-shaped home does not load: {why}"));
        let asked = query(Some(&cfg), None, "openai_compat", "openrouter");
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let heard = heard.lock().unwrap().clone();
        let _ = std::fs::remove_dir_all(&home);
        assert!(asked.is_ok(), "a setup-only OpenRouter install could not read its balance: {asked:?}");
        assert!(
            !heard.is_empty() && heard.iter().all(|key| key == "the-key-setup-stored"),
            "the balance did not ask the provider's own address with the key setup stored: {heard:?}"
        );
    }

    #[test]
    fn a_balance_never_sent_to_another_accounts_port_says_it_was_not_asked() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // SAFETY: geteuid reads the calling account identity without accessing memory.
        let real = unsafe { libc::geteuid() };
        if real == 0 {
            crate::enforcement::stood_down("a balance refused for another account's port", Some("this run is root, which every rule trusts, so no listener here belongs to another person; the operator runs it as an ordinary account"), "cargo test --lib cli::usage_cmd:: as an ordinary account");
            return;
        }
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = stop.clone();
        listener.set_nonblocking(true).unwrap();
        let closer = std::thread::spawn(move || while !stopping.load(std::sync::atomic::Ordering::SeqCst) {
            if let Ok((socket, _)) = listener.accept() { drop(socket); }
            std::thread::sleep(std::time::Duration::from_millis(5));
        });
        let cfg = crate::config::from_str_for_test(&format!("[providers.openrouter]\nbase_url = \"http://127.0.0.1:{port}/api/v1\"\napi_key = \"fixture-key\"\n"));
        let held = crate::gateway::local_listener::as_if_run_by_with_every_account_a_person(real.wrapping_add(1), || query(Some(&cfg), None, "openai_compat", "openrouter"));
        let own = query(Some(&cfg), None, "openai_compat", "openrouter");
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        closer.join().unwrap();
        let held = held.err().unwrap_or_default();
        let own = own.err().unwrap_or_default();
        assert!(own.contains("did not answer"), "the control failed: a billing endpoint that closed the connection is not said to have not answered: {own}");
        assert!(held.starts_with("No balance was asked for `[providers.openrouter]`. The billing endpoint http://127.0.0.1") && held.matches("billing endpoint").count() == 1 && !held.contains("did not answer"), "a balance refused before it was sent, because another account holds the port, says the endpoint did not answer: {held}");
    }

    #[test]
    fn where_a_provider_key_goes_is_said_one_way_by_the_balance_and_by_a_reference_refused() {
        let cfg = crate::config::from_str_for_test("[providers.openrouter]\nbase_url = \"http://127.0.0.1:9/v1\"\n");
        let balance = query(Some(&cfg), None, "openai_compat", "openrouter").expect_err("a provider table without a key was asked");
        let reference = crate::daemon::settings_input::operator_value_refusal("providers.openrouter.api_key", "secrets:openrouter.api_key", true)
            .expect_err("a reference typed as a provider key was taken")
            .message()
            .to_string();
        for said in [&balance, &reference] {
            assert!(said.contains(crate::daemon::settings::A_CREDENTIAL_IS_KEPT_IN_THE_SECRETS_FILE), "this answer does not say where a key's value is kept: {said}");
            assert!(said.contains(crate::daemon::settings::where_a_credential_goes("providers.openrouter.api_key")), "this answer does not say where to set a provider key: {said}");
        }
        assert!(reference.contains("requires a literal value here"), "{reference}");
        assert!(!reference.contains("configure reference syntax directly in config.toml"), "a provider key's refusal still sends the operator to write a reference: {reference}");
    }

    #[test]
    fn a_balance_never_asks_one_host_with_a_key_set_up_for_another() {
        let (proxy, heard, stop) = a_host_that_records_keys();
        let cfg = crate::config::from_str_for_test(&format!(
            "[model]\nbackend = \"openrouter\"\nid = \"openai/gpt-chosen\"\napi_key = \"k-for-openrouter-itself\"\n\
             [providers.openrouter]\nbase_url = \"{proxy}\"\n"
        ));
        let asked = query(Some(&cfg), None, "openai_compat", "openrouter");
        let (elsewhere, heard_there, stop_there) = a_host_that_records_keys();
        let cfg = crate::config::from_str_for_test(&format!(
            "[model]\nbackend = \"openrouter\"\nid = \"openai/gpt-chosen\"\nbase_url = \"{elsewhere}\"\n\
             [providers.openrouter]\napi_key = \"k-for-the-providers-table\"\n"
        ));
        let asked_there = query(Some(&cfg), None, "openai_compat", "openrouter");
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        stop_there.store(true, std::sync::atomic::Ordering::SeqCst);
        let heard = heard.lock().unwrap().clone();
        let heard_there = heard_there.lock().unwrap().clone();
        assert!(
            !heard.iter().any(|key| key == "k-for-openrouter-itself"),
            "the balance asked the address written under [providers.openrouter] with the key [model] holds: {heard:?} ({asked:?})"
        );
        assert!(
            !heard_there.iter().any(|key| key == "k-for-the-providers-table"),
            "the balance asked [model]'s address with the key [providers.openrouter] holds: {heard_there:?} ({asked_there:?})"
        );
        assert!(asked.is_err() && asked_there.is_err(), "a balance was read with a key its address was not given: {asked:?} {asked_there:?}");
    }

    #[test]
    fn a_missing_key_names_a_route_that_takes_a_key() {
        let cfg = crate::config::from_str_for_test(
            "[providers.openrouter]\nbase_url = \"https://openrouter.example/api/v1\"\n",
        );
        let said = query(Some(&cfg), None, "openai_compat", "openrouter")
            .expect_err("a provider with no key was queried");
        assert!(said.contains("/model-config"), "{said}");
        assert!(
            !said.contains("config set providers.openrouter.api_key"),
            "the refusal names a command the product refuses for a credential: {said}"
        );
    }
    use serde_json::json;

    fn rig(tag: &str) -> (std::path::PathBuf, Layout) {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-usage-{}-{:?}-{tag}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        (root.clone(), Layout::at(root))
    }

    fn session(layout: &Layout, id: &str, turns: &[(u64, u64)]) {
        let dir = layout.session(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            layout.session_meta(id),
            json!({
                "session_id": id, "state": "completed", "project_path": "/p",
                "model_id": "test/model", "last_seq": 0
            })
            .to_string(),
        )
        .unwrap();
        let mut log = String::new();
        for (seq, (tin, tout)) in turns.iter().enumerate() {
            log.push_str(
                &json!({
                    "seq": seq, "ts": &crate::events::clock::iso8601(1_596_585_600), "session": id,
                    "type": "model_turn",
                    "payload": {
                        "turn": seq, "finish_reason": "stop",
                        "tokens_in": tin, "tokens_out": tout,
                        "total_tokens": tin + tout,
                        "latency_ms": 10, "storage": "inline"
                    }
                })
                .to_string(),
            );
            log.push('\n');
        }
        std::fs::write(layout.session_events(id), log).unwrap();
    }

    #[test]
    fn a_session_log_that_cannot_be_read_is_named_and_not_left_out_of_the_totals() {
        use std::os::unix::fs::PermissionsExt;
        let (root, layout) = rig("unreadable-log");
        session(&layout, "s_one", &[(100, 20)]);
        session(&layout, "s_two", &[(300, 40)]);
        let all = run(&layout, None, &["--all"]);
        assert!(all.ok, "the control failed: {:?}", all.lines);
        let log = layout.session_events("s_two");
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o000)).unwrap();
        let one = run(&layout, None, &["s_two"]);
        let all = run(&layout, None, &["--all"]);
        let json = run(&layout, None, &["--all", "--json"]);
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let said = one.lines.join("\n");
        assert!(!one.ok && said.contains("could not be read") && !said.contains("No session"), "{said}");
        let shown = all.lines.join("\n");
        assert!(!all.ok && shown.contains("s_two") && shown.contains("could not be read"), "a session whose log could not be read was left out of the totals without a word: {shown}");
        let parsed: serde_json::Value = serde_json::from_str(&json.lines.join("")).expect("the JSON stays one document");
        assert!(!json.ok && parsed["unreadable"].as_array().is_some_and(|held| held.len() == 1), "{parsed}");
    }

    #[test]
    fn tokens_are_summed_from_the_log_itself() {
        let (root, layout) = rig("sum");
        session(&layout, "s_one", &[(100, 20), (250, 40)]);

        let usage = read_usage(&layout, None, "s_one").expect("the log reads").expect("the session");
        assert_eq!(usage.turns, 2);
        assert_eq!(usage.prompt_tokens(), Some(350));
        assert_eq!(usage.completion_tokens(), Some(60));
        assert_eq!(usage.total_tokens(), Some(410));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_relayed_call_and_the_samples_it_drew_are_counted_once() {
        let (root, layout) = rig("mcprelayonce");
        session(&layout, "s_one", &[(100, 20)]);
        let mut log = std::fs::read_to_string(layout.session_events("s_one")).unwrap();
        let events = [
            (5, crate::mcp::broker::RELAY_SAMPLING_EVENT, json!({"source_server": "a", "target_server": "b", "usage": {"prompt_tokens": 7, "completion_tokens": 3}})),
            (6, crate::mcp::broker::RELAY_EVENT, json!({"source_server": "a", "target_server": "b", "tool": "t", "sampling_usage": {"prompt_tokens": 7, "completion_tokens": 3, "requests": 1}})),
        ];
        for (seq, kind, payload) in events {
            log.push_str(&json!({"seq": seq, "ts": &crate::events::clock::iso8601(1_596_585_600), "session": "s_one", "type": kind, "payload": payload}).to_string());
            log.push('\n');
        }
        std::fs::write(layout.session_events("s_one"), log).unwrap();
        let spend = mcp_spend(&layout, "s_one").unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(spend.relays, 1);
        assert_eq!(spend.prompt_tokens(), Some(7), "a relayed call's sampling was counted from its summary and from each sample");
    }

    #[test]
    fn an_mcp_spend_whose_log_cannot_be_read_is_not_read_as_zero() {
        use std::os::unix::fs::PermissionsExt;
        let (root, layout) = rig("mcpunreadable");
        session(&layout, "s_one", &[(100, 20)]);
        let log = layout.session_events("s_one");
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o000)).unwrap();
        let said = format!("{:?}", mcp_spend(&layout, "s_one"));
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert!(said.contains("could not be read"), "an MCP spend whose log could not be read was counted as zero: {said}");
    }

    #[test]
    fn a_sampling_request_that_reported_no_usage_is_not_read_as_zero_tokens() {
        let (root, layout) = rig("mcpnousage");
        session(&layout, "s_one", &[(100, 20)]);
        let mut log = std::fs::read_to_string(layout.session_events("s_one")).unwrap();
        for (seq, usage) in [(5, Some(json!({"prompt_tokens": 7, "completion_tokens": 3}))), (6, None)] {
            let mut payload = json!({"server": "sampler"});
            if let Some(usage) = usage {
                payload["usage"] = usage;
            }
            log.push_str(
                &json!({
                    "seq": seq, "ts": &crate::events::clock::iso8601(1_596_585_600), "session": "s_one",
                    "type": crate::mcp::sampling::SERVED_EVENT, "payload": payload
                })
                .to_string(),
            );
            log.push('\n');
        }
        std::fs::write(layout.session_events("s_one"), log).unwrap();
        let spend = mcp_spend(&layout, "s_one").unwrap();
        assert_eq!(spend.records.len(), 2);
        assert_eq!(spend.prompt_tokens(), Some(7));
        assert_eq!(spend.count_summary("prompt_tokens").missing, 1, "a request that reported nothing must remain unknown");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_total_the_provider_did_not_send_is_not_added_up_here() {
        let (root, layout) = rig("nototal");
        session(&layout, "s_one", &[(100, 20)]);
        let log = std::fs::read_to_string(layout.session_events("s_one")).unwrap();
        std::fs::write(layout.session_events("s_one"), log.replace("\"total_tokens\":120,", "")).unwrap();
        let usage = read_usage(&layout, None, "s_one").expect("the log reads").expect("the session");
        assert_eq!(usage.prompt_tokens(), Some(100));
        assert_eq!(usage.total_tokens(), None, "a total nobody reported was computed");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unpriced_call_shows_the_policy_tally_and_names_the_missing_price() {
        let (root, layout) = rig("nocost");
        session(&layout, "s_one", &[(100, 20)]);

        let rendered = read_usage(&layout, None, "s_one").unwrap().unwrap().render();
        assert!(!rendered.contains("$0.00"), "an unreported cost is shown as free: {rendered}");
        assert!(rendered.contains("1 calls unpriced"), "{rendered}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn every_rendering_carries_the_required_label() {
        let (root, layout) = rig("label");
        session(&layout, "s_one", &[(1, 1)]);
        assert!(
            read_usage(&layout, None, "s_one")
                .unwrap()
                .unwrap()
                .render()
                .contains(usage::PROVIDER_LABEL)
        );
        let listing = everything(&layout, None, &parse(&["--all"]).unwrap());
        assert!(
            listing
                .lines
                .iter()
                .any(|l| l.contains(usage::PROVIDER_LABEL)),
            "{:?}",
            listing.lines
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_argument_reports_the_most_recent_session() {
        let (root, layout) = rig("latest");
        session(&layout, "s_old", &[(1, 1)]);
        std::thread::sleep(std::time::Duration::from_millis(20));
        session(&layout, "s_new", &[(999, 111)]);

        let out = run(&layout, None, &[]);
        assert!(out.ok);
        assert!(
            out.lines.iter().any(|l| l.contains("s_new")),
            "{:?}",
            out.lines
        );
        assert!(
            out.lines.iter().any(|l| l.contains("999")),
            "{:?}",
            out.lines
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn all_lists_every_session_and_totals_what_it_can() {
        let (root, layout) = rig("all");
        session(&layout, "s_one", &[(100, 10)]);
        session(&layout, "s_two", &[(200, 20)]);

        let out = run(&layout, None, &["--all"]);
        assert!(out.ok);
        let text = out.lines.join("\n");
        assert!(text.contains("s_one") && text.contains("s_two"), "{text}");
        assert!(text.contains("Prompt tokens: 300"), "{text}");
        assert!(text.contains("Completion tokens: 30"), "{text}");
        assert!(text.contains("2 calls unpriced") && !text.contains("$0.00"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unknown_session_is_named_rather_than_reported_as_empty() {
        let (root, layout) = rig("unknown");
        let out = run(&layout, None, &["s_nope"]);
        assert!(!out.ok);
        assert!(out.lines[0].contains("s_nope"), "{:?}", out.lines);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cost_the_provider_did_report_is_summed_and_labeled() {
        let (root, layout) = rig("withcost");
        let dir = layout.session("s_paid");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            layout.session_meta("s_paid"),
            json!({"session_id":"s_paid","state":"completed","project_path":"/p",
                   "model_id":"test/model","last_seq":0})
            .to_string(),
        )
        .unwrap();
        let mut log = String::new();
        for (seq, cost) in [(0, 0.25), (1, 0.53)] {
            log.push_str(
                &json!({
                    "seq": seq, "ts": &crate::events::clock::iso8601(1_596_585_600), "session": "s_paid",
                    "type": "model_turn",
                    "payload": {"turn": seq, "finish_reason": "stop", "tokens_in": 10,
                                "tokens_out": 5, "latency_ms": 1, "storage": "inline",
                                "cost": cost}
                })
                .to_string(),
            );
            log.push('\n');
        }
        std::fs::write(layout.session_events("s_paid"), log).unwrap();

        let usage = read_usage(&layout, None, "s_paid").unwrap().unwrap();
        assert_eq!(usage.cost(), Some(0.78));
        let _ = std::fs::remove_dir_all(&root);
    }

    fn costed_session(layout: &Layout, id: &str, model: &str, cost: f64, modified: u64) {
        let dir = layout.session(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            layout.session_meta(id),
            json!({"session_id": id, "state": "completed", "project_path": "/p", "model_id": model, "last_seq": 0, "log_version": 1, "min_reader": 1}).to_string(),
        )
        .unwrap();
        let turn = json!({"seq": 0, "ts": &crate::events::clock::iso8601(1_596_585_600), "session": id, "type": "model_turn",
            "payload": {"turn": 0, "finish_reason": "stop", "tokens_in": 10, "tokens_out": 5, "total_tokens": 15,
                        "latency_ms": 1, "storage": "inline", "cost": cost}});
        std::fs::write(layout.session_events(id), format!("{turn}\n")).unwrap();
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(modified);
        std::fs::File::open(&dir).unwrap().set_modified(at).unwrap();
    }

    #[test]
    fn the_total_over_mixed_backends_keeps_the_paid_cost() {
        let (root, layout) = rig("mixed-backends");
        let cfg = crate::config::from_str_for_test(
            "[model]\nbackend = \"ollama\"\nid = \"local-model\"\nbase_url = \"http://127.0.0.1:11434\"\n",
        );
        costed_session(&layout, "s_paid", "paid-model", 2.0, 1_000);
        costed_session(&layout, "s_local", "local-model", 0.0, 2_000);
        let listing = everything(&layout, Some(&cfg), &parse(&["--all"]).unwrap());
        let _ = std::fs::remove_dir_all(&root);
        let cost = listing.lines.iter().find(|line| line.starts_with("Cost: ")).cloned().unwrap_or_default();
        assert!(cost.contains("$2") && !cost.contains("no API cost"), "{:?}", listing.lines);
    }

    fn usage_of(model: &str, adapter: &str, costs: &[Option<f64>]) -> SessionUsage {
        SessionUsage {
            session_id: format!("s_{model}"),
            model: model.to_string(),
            adapter: adapter.to_string(),
            provider: String::new(),
            turns: costs.len() as u32,
            auxiliary_indices: Vec::new(),
            served_by: Vec::new(),
            usage: costs
                .iter()
                .map(|cost| usage::Usage {
                    prompt_tokens: Some(10),
                    completion_tokens: Some(5),
                    total_tokens: Some(15),
                    cost: *cost,
                    cached_tokens: None,
                    cache_write_tokens: None,
                    reasoning_tokens: None,
                })
                .collect(),
            not_whole: None,
        }
    }

    #[test]
    fn the_breakdown_groups_by_model_id_and_counts_the_sessions() {
        let sessions = vec![
            usage_of("claude-sonnet-4", "anthropic", &[Some(1.0), Some(3.18)]),
            usage_of("claude-sonnet-4", "anthropic", &[Some(0.0)]),
            usage_of("gpt-4o", "openai_compat", &[Some(2.24)]),
        ];
        let rows = model_rows(&sessions);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].model, "claude-sonnet-4");
        assert_eq!(rows[0].sessions, 2);
        assert_eq!(rows[0].cost, Some(4.18));
        assert_eq!(rows[1].cost, Some(2.24));
    }

    #[test]
    fn a_model_with_an_unpriced_call_keeps_its_known_total_and_missing_count() {
        let sessions = vec![usage_of("mystery", "custom", &[Some(1.0), None])];
        assert_eq!(model_rows(&sessions)[0].cost, Some(1.0));
        assert_eq!(model_rows(&sessions)[0].cost_missing, 1);
        let lines = breakdown_lines(&sessions);
        assert!(
            lines[1].contains("1 calls unpriced"),
            "a partial sum was shown as a total: {lines:?}"
        );
        assert!(lines[1].contains("$1.00"), "{lines:?}");
    }

    #[test]
    fn a_self_hosted_model_gets_its_own_sentence_not_a_zero() {
        let sessions = vec![usage_of("llama-3.1-8b", "llama_cpp", &[None])];
        let lines = breakdown_lines(&sessions);
        assert!(lines[1].contains("Self-hosted"), "{lines:?}");
        assert!(
            !lines[1].contains("$0.00"),
            "a zero reads as free: {lines:?}"
        );
    }

    #[test]
    fn a_project_mixing_backends_does_not_claim_the_whole_of_it_is_self_hosted() {
        let mixed = vec![
            usage_of("llama-3.1-8b", "llama_cpp", &[None]),
            usage_of("gpt-4o", "openai_compat", &[Some(2.0)]),
        ];
        assert!(!total_cost_line(&mixed).contains("Self-hosted"));
        let all_local = vec![usage_of("llama-3.1-8b", "llama_cpp", &[None])];
        assert!(total_cost_line(&all_local).contains("Self-hosted"));
    }

    #[test]
    fn two_scopes_at_once_are_refused_by_name() {
        let err = parse(&["--all", "--by-model"]).expect_err("two scopes");
        assert!(err.contains("--all") && err.contains("--by-model"), "{err}");
        let err = parse(&["--project", "/p", "s_1"]).expect_err("a scope and an id");
        assert!(err.contains("--project"), "{err}");
        assert!(parse(&["--by-model"]).is_ok());
        let ask = parse(&["--project", "/some/where"]).expect("a path is optional, not refused");
        assert_eq!(ask.project, Some(Some("/some/where".to_string())));
        assert_eq!(parse(&["--project"]).unwrap().project, Some(None));
    }

    #[test]
    fn the_usage_wall_names_all_three_flags() {
        for flag in ["--project", "--by-model", "--balance"] {
            assert!(USAGE.contains(flag), "the wall does not name {flag}");
        }
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn spend_logs_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let layout = Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &layout.session_events("sample"), || mcp_spend(&layout, "sample").map(|_| ()))
        });
    }
}
