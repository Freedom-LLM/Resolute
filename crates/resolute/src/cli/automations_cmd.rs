use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::daemon::protocol::{ClientMessage, ServerMessage};

const STORE: &str = "automations";

pub fn ask_the_store(
    client: &Arc<crate::cli::client::Client>,
    action: &str,
    args: Map<String, Value>,
) -> Result<Value, String> {
    let message = ClientMessage::StoreCall {
        store: STORE.to_string(),
        action: action.to_string(),
        args,
    };
    client.request(&message, |frame| match frame {
        ServerMessage::Reply { data } => Some(Ok(data.clone())),
        ServerMessage::Error { message } => Some(Err(message.clone())),
        _ => None,
    })
}

pub fn by_id(id: i64) -> Map<String, Value> {
    let mut args = Map::new();
    args.insert("id".to_string(), json!(id));
    args
}

pub fn enabling(id: i64, enabled: bool) -> Map<String, Value> {
    let mut args = by_id(id);
    args.insert("enabled".to_string(), json!(enabled));
    args
}

fn field<'a>(held: &'a Value, key: &str) -> &'a str {
    held.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn is_on(held: &Value) -> bool {
    held.get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn next_fire(held: &Value) -> String {
    if !is_on(held) {
        return "nothing, while it is off".to_string();
    }
    match held
        .get("next_fires")
        .and_then(Value::as_array)
        .and_then(|fires| fires.first())
        .and_then(Value::as_i64)
    {
        Some(at) => crate::events::clock::iso8601(at),
        None => "nothing this reads as a time".to_string(),
    }
}

fn delivered_to(held: &Value) -> String {
    let delivery = field(held, "delivery");
    let destination = field(held, "destination");
    if crate::storage::automations::Delivery::parse(delivery).is_none() {
        let channel = if delivery.is_empty() { "missing delivery channel" } else { delivery };
        let destination = if destination.is_empty() { String::new() } else { format!(" at {destination}") };
        return format!("{channel}{destination} is not a delivery channel Resolute can send over; usable channels: {}",
            crate::storage::automations::Delivery::accepted());
    }
    match (delivery.is_empty(), destination.is_empty()) {
        (true, _) => "the dashboard".to_string(),
        (false, true) => delivery.to_string(),
        (false, false) => format!("{delivery} at {destination}"),
    }
}

pub fn render_the_listing(data: &Value) -> String {
    let rows = data
        .get("automations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if rows.is_empty() {
        return "No automations. The dashboard's Automations panel creates them.\n".to_string();
    }
    let mut out = format!("{} automation(s):\n\n", rows.len());
    let name_width = rows
        .iter()
        .map(|held| crate::cli::table::cell(field(held, "name") ).display_columns())
        .max()
        .unwrap_or(0);
    for held in &rows {
        let id = held.get("id").and_then(Value::as_i64).unwrap_or_default();
        let state = if is_on(held) { "on" } else { "off" };
        out.push_str(&format!(
            "  {id:<5} {:<name_width$} {state:<4} {}\n",
            crate::cli::table::cell(field(held, "name") ),
            crate::cli::table::cell(field(held, "reading") ),
            id = crate::cli::table::cell(id),
            state = crate::cli::table::cell(state)
        ));
        let description = field(held, "description");
        if !description.trim().is_empty() {
            out.push_str(&format!("        {}\n", crate::cli::table::cell(description.trim())));
        }
        out.push_str(&format!(
            "        next {}, delivered to {}\n",
            next_fire(held),
            crate::cli::table::cell(delivered_to(held))
        ));
    }
    out
}

pub fn render_one(held: &Value) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Automation {}  {}\n",
        held.get("id").and_then(Value::as_i64).unwrap_or_default(),
        crate::cli::table::cell(field(held, "name"))
    ));
    let description = field(held, "description");
    if !description.trim().is_empty() {
        out.push_str(&format!("{}\n", crate::cli::table::cell(description.trim())));
    }
    out.push('\n');
    out.push_str(&format!(
        "Enabled     {}\n",
        if is_on(held) { "yes" } else { "no" }
    ));
    out.push_str(&format!(
        "Schedule    {}  ({})\n",
        crate::cli::table::cell(field(held, "reading")),
        crate::cli::table::cell(field(held, "cron"))
    ));
    out.push_str(&format!("Next run    {}\n", next_fire(held)));
    out.push_str(&format!("Delivered   {}\n", crate::cli::table::cell(delivered_to(held))));
    let mode = field(held, "mode");
    out.push_str(&format!(
        "Mode        {}\n",
        crate::cli::table::cell(if mode.trim().is_empty() {
            held.get("inherited_mode").and_then(Value::as_str).unwrap_or("inherits default_mode when the run starts")
        } else { mode.trim() })
    ));
    out.push_str("\nInstructions\n");
    for line in crate::cli::ui::sanitize::for_display(field(held, "instructions")).lines() {
        out.push_str(&format!("  {line}\n"));
    }
    out
}

pub fn render_runs(data: &Value) -> String {
    let rows = data
        .get("runs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if rows.is_empty() {
        return "No runs recorded.\n".to_string();
    }
    let more = data.get("more").and_then(Value::as_bool).unwrap_or(false);
    let mut out = match more {
        true => format!(
            "The {} most recent run(s); there are older ones. `--limit <n>` shows more:\n\n",
            rows.len()
        ),
        false => format!("{} run(s), most recent first:\n\n", rows.len()),
    };
    for run in &rows {
        let started = run
            .get("started_at")
            .and_then(Value::as_i64)
            .map(crate::events::clock::iso8601)
            .unwrap_or_else(|| "unknown".to_string());
        out.push_str(&format!(
            "  {:<5} {:<22} {:<10} {}\n",
            crate::cli::table::cell(
                run
                    .get("automation_id")
                    .and_then(Value::as_i64)
                    .unwrap_or_default() 
            ),
            crate::cli::table::cell(&(started)),
            crate::cli::table::cell(field(run, "state") ),
            crate::cli::table::cell(field(run, "detail") )
        ));
        let path = field(run, "result_path");
        if !path.is_empty() {
            out.push_str(&format!("        written to {}\n", crate::cli::table::cell(path)));
        }
    }
    out
}

pub fn render_removed(data: &Value) -> String {
    let removed = match data.get("deleted").and_then(Value::as_i64) {
        Some(id) => match (data.get("result_files_removed").and_then(Value::as_u64), data.get("results_directory").and_then(Value::as_str)) {
            (Some(count), Some(directory)) => format!("Automation {id} removed. Removed {count} result file(s) from {directory}. Nothing is scheduled for it now.\n"),
            _ => format!("Automation {id} removed. The daemon did not report how many result files it removed or their directory.\n"),
        },
        None => return "The daemon answered without saying what it removed.\n".to_string(),
    };
    let ended: Vec<&str> = data.get("sessions_ended").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    match ended.as_slice() {
        [] => removed,
        sessions => format!("{removed}Its run was still going, so session {} was ended first; that session's log and the daemon log say it ended because the automation was removed.\n", sessions.join(", ")),
    }
}

pub fn runs_args(args: &[&str]) -> Result<Map<String, Value>, String> {
    let mut held = Map::new();
    let mut walk = args.iter();
    while let Some(arg) = walk.next() {
        match *arg {
            "--limit" => {
                let raw = walk
                    .next()
                    .ok_or_else(|| "`--limit` takes a number of runs.".to_string())?;
                let limit: i64 = raw
                    .parse()
                    .map_err(|_| format!("`{raw}` is not a number of runs."))?;
                if limit <= 0 {
                    return Err(format!(
                        "`--limit {limit}` asks for no runs at all. Ask for one or more."
                    ));
                }
                held.insert("limit".to_string(), json!(limit));
            }
            other => {
                let id: i64 = other.parse().map_err(|_| {
                    format!(
                        "`{other}` is not an automation number. `resolute automations` \
                         lists them with their numbers."
                    )
                })?;
                held.insert("id".to_string(), json!(id));
            }
        }
    }
    Ok(held)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one() -> Value {
        json!({
            "id": 3,
            "name": "Morning ledger",
            "description": "Reads the ledger each morning.",
            "enabled": true,
            "cron": "30 7 * * *",
            "reading": "every day at 07:30",
            "next_fires": [1_789_000_000i64],
            "instructions": "Read the ledger and report what changed.",
            "delivery": "telegram",
            "destination": "12345",
            "mode": "deep-reasoning",
        })
    }

    #[test]
    fn a_listing_names_what_runs_when_it_runs_and_where_the_answer_goes() {
        let rendered = render_the_listing(&json!({"automations": [one()]}));
        assert!(rendered.contains("Morning ledger"), "{rendered}");
        assert!(rendered.contains("every day at 07:30"), "{rendered}");
        assert!(
            rendered.contains("telegram at 12345"),
            "the listing does not say where a run's answer is delivered, so an \
             operator cannot see that work on their machine reports to a chat: \
             {rendered}"
        );
        assert!(
            rendered.contains(&crate::events::clock::iso8601(1_789_000_000)),
            "the listing does not say when it next runs: {rendered}"
        );
    }

    #[test]
    fn an_automation_that_is_off_says_so_rather_than_reading_the_same_as_one_that_is_on() {
        let mut held = one();
        held["enabled"] = json!(false);
        let rendered = render_the_listing(&json!({"automations": [held.clone()]}));
        assert!(
            rendered.contains(" off "),
            "an automation that will not run reads the same as one that will: \
             {rendered}"
        );
        assert!(
            !rendered.contains(&crate::events::clock::iso8601(1_789_000_000)),
            "an automation that is off is given a time it will next run, which is \
             a time nothing happens at: {rendered}"
        );
        let one_of_them = render_one(&held);
        assert!(
            !one_of_them.contains(&crate::events::clock::iso8601(1_789_000_000)),
            "the same time is printed on the automation's own screen: {one_of_them}"
        );
        assert!(
            one_of_them.contains("while it is off"),
            "nothing says why there is no next run: {one_of_them}"
        );
    }

    #[test]
    fn an_empty_store_says_where_automations_come_from() {
        let rendered = render_the_listing(&json!({"automations": []}));
        assert!(
            rendered.contains("Automations panel"),
            "an operator with none is not told where they are made: {rendered}"
        );
    }

    #[test]
    fn one_automation_carries_the_instructions_it_will_run() {
        let rendered = render_one(&one());
        assert!(
            rendered.contains("Read the ledger and report what changed."),
            "the instructions an unattended run will follow are not printed, \
             which is the one thing an operator needs to read: {rendered}"
        );
        assert!(rendered.contains("30 7 * * *"), "{rendered}");
        assert!(rendered.contains("deep-reasoning"), "{rendered}");
    }

    #[test]
    fn a_page_of_runs_is_not_read_as_every_run() {
        let run = json!({"automation_id": 3, "started_at": 1_789_000_000i64, "state": "finished", "detail": "", "result_path": ""});
        let paged = render_runs(&json!({"more": true, "runs": [run.clone(), run.clone()]}));
        let whole = render_runs(&json!({"more": false, "runs": [run.clone(), run]}));
        assert!(
            paged.contains("most recent") && paged.contains("older") && !paged.starts_with("2 run(s)"),
            "a page of runs read as every run there is: {paged}"
        );
        assert!(whole.starts_with("2 run(s)"), "the control: a whole listing counts its runs: {whole}");
    }

    #[test]
    fn a_run_names_where_its_answer_was_written() {
        let rendered = render_runs(&json!({"runs": [{
            "automation_id": 3,
            "started_at": 1_789_000_000i64,
            "state": "finished",
            "detail": "",
            "result_path": "/home/user/.resolute/automations/results/3.md",
        }]}));
        assert!(
            rendered.contains("/home/user/.resolute/automations/results/3.md"),
            "a run does not say where its answer was written: {rendered}"
        );
    }

    #[test]
    fn a_delivery_with_no_destination_is_not_printed_as_one_with_an_empty_name() {
        let mut held = one();
        held["destination"] = json!("");
        let rendered = render_one(&held);
        assert!(
            rendered.contains("Delivered   telegram\n"),
            "a channel with no destination prints a trailing marker: {rendered}"
        );
    }
}
