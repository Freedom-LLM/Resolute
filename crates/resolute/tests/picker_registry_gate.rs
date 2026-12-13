#[path = "common/reads.rs"]
mod reads;

struct Picker {
    file: &'static str,
    options: &'static str,
    why: &'static str,
}

const fn picker(file: &'static str, options: &'static str, why: &'static str) -> Picker {
    Picker { file, options, why }
}

const ACCOUNTED_FOR: &[Picker] = &[
    picker(
        "components/SettingsModels.tsx",
        "configured",
        "the daemon answers it: the providers offered for adding a model are the `providers` reply's \
         configured providers, held by models_adds_under_any_configured_provider_the_daemon_lists, and \
         the daemon's model.add refuses a provider it does not have",
    ),
    picker(
        "components/SettingsModels.tsx",
        "models",
        "the daemon answers it: a_pick_writes_the_starting_model_and_the_mark_follows_the_daemons_reply \
         holds Default model to the `models` reply, and a starting model this machine does not have \
         is refused by the daemon in a_default_this_machine_does_not_have_is_refused_or_said",
    ),
    picker(
        "components/SettingsMcp.tsx",
        "SLOT_CHOICES",
        "the daemon answers it: every_mcp_control_sends_what_the_daemon_reads_and_shows_what_it_says \
         holds the offered places to the counts resolute::daemon::settings::validate_setting_write \
         accepts for mcp_server.slots, and each is sent as the text the daemon reads",
    ),
    picker(
        "components/SmartHomeDevices.tsx",
        "TYPES",
        "the daemon answers it: a_smart_home_device_is_set_up_from_the_devices_tab holds the \
         types the page offers to resolute::daemon::smart_devices::TYPES in order, and every type \
         the panel sends is checked against that list by the daemon",
    ),
    picker(
        "components/SmartHomeDevices.tsx",
        "SECURITY",
        "the daemon answers it: a_smart_home_device_is_set_up_from_the_devices_tab holds the \
         security levels the page offers to resolute::daemon::smart_devices::SECURITY in order",
    ),
    picker(
        "components/CardControls.tsx",
        "<inline>",
        "the daemon answers it: an owner is an agent or a person, the two kinds a project \
         record carries, and every assignment the page sends in \
         a_card_is_assigned_from_its_report_and_a_refusal_is_said_beside_the_control is \
         read by resolute::projects::action_from_args",
    ),
    picker(
        "components/CardControls.tsx",
        "live",
        "the daemon answers it: the sessions a card can be given are this project's rows \
         from the projects reply that the daemon marks live, and \
         a_card_is_assigned_from_its_report_and_a_refusal_is_said_beside_the_control holds \
         the choices to those",
    ),
    picker(
        "components/NewProject.tsx",
        "<inline>",
        "the browser alone knows it: whether the project is a new folder or a folder \
         already on the machine decides whether project.create carries name or path",
    ),
    picker(
        "components/NewProject.tsx",
        "TEMPLATES",
        "the daemon answers it: \
         a_new_project_takes_a_name_or_a_folder_and_a_template_and_opens_its_page holds the \
         form to Template::ALL in order, with none chosen, and each line to the folders \
         create_project makes",
    ),
    picker(
        "components/ProjectPage.tsx",
        "live",
        "the daemon answers it: the goals a new card can join are the board reply's own \
         goals that are not dropped, and \
         what_needs_you_answers_in_one_click_and_the_composer_sends_the_contract_messages \
         holds the choices to that reply",
    ),
    picker(
        "components/AutomationEditor.tsx",
        "MONTH_DAYS",
        "every_day_of_the_month_a_picker_offers_is_one_the_daemon_composes holds it \
         against the composer, in both directions",
    ),
    picker(
        "components/AutomationEditor.tsx",
        "WEEKDAYS",
        "the_day_a_weekly_automation_names_is_the_day_the_daemon_counts holds it \
         against the daemon's own list, in order, because the position is what is sent",
    ),
    picker(
        "components/AutomationEditor.tsx",
        "channels",
        "the daemon answers it: every_channel_the_editor_offers_is_one_the_store_\
         delivers_to holds the reply against the store and refuses a list of the \
         editor's own",
    ),
    picker(
        "components/AutomationEditor.tsx",
        "modes",
        "the daemon answers it: the_mode_an_automation_is_given_reaches_the_session_it_\
         starts holds the editor to asking, and Standard is the entry that activates \
         none",
    ),
    picker(
        "components/DayPanel.tsx",
        "REPEATS",
        "every_repeat_the_day_panel_offers_is_one_the_store_keeps_and_reads_back holds \
         it against the store by token and by wording",
    ),
    picker(
        "components/DayPanel.tsx",
        "REMINDERS",
        "presentation: a lead time offered out of an unbounded number of seconds. The \
         store takes any integer, so nothing here can be narrower than what it keeps",
    ),
    picker(
        "components/DayPanel.tsx",
        "DURATIONS",
        "presentation: a length offered out of an unbounded number of seconds, with a \
         field beside it for any other",
    ),
    picker(
        "components/DayPanel.tsx",
        "SLOTS",
        "presentation: clock times computed from a step, not a list of values anything \
         else keeps",
    ),
    picker(
        "components/ChroniclePage.tsx",
        "tools",
        "the daemon answers it: the tool names on the steps chronicle.steps returned for the loaded window, \
         which the_chronicle_page_reads_a_session_as_steps_with_a_ledger_an_overview_an_inspector_filters_paging_and_links \
         holds to the steps it was given",
    ),
    picker(
        "components/SettingsGeneral.tsx",
        "COLORS",
        "the daemon answers it: the_chat_box_keeps_a_thin_line_and_faint_glow_in_the_color_picked_in_settings \
         holds the page's colors against resolute::config::schema::COLORS, the values display.color \
         declares, in both directions",
    ),
    picker(
        "components/SettingsGeneral.tsx",
        "REMINDER_DELIVERIES",
        "every_reminder_delivery_the_settings_offer_is_one_the_daemon_accepts holds it \
         against the values the configuration schema takes, in both directions",
    ),
    picker(
        "components/Notes.tsx",
        "folders",
        "the daemon answers it: the folders the note store holds",
    ),
    picker(
        "components/SettingsTimeZone.tsx",
        "choices",
        "the browser answers it: the named zones Intl.supportedValuesOf lists, with the one \
         the daemon holds put first when the browser lacks it; the daemon takes any named zone \
         and refuses the rest (a_named_zone_is_saved_a_made_up_one_is_refused_and_saving_one_retires_the_old_offset)",
    ),
    picker(
        "components/SettingsConfigurations.tsx",
        "sizeChoices",
        "presentation: the sizes the page renders at, and the one the daemon holds \
         where that is not among them. display.chat_size is a free string, so the \
         list cannot be narrower than what the daemon keeps",
    ),
    picker(
        "components/SettingsConfigurations.tsx",
        "fontChoices",
        "the browser answers it: which of the families this page names the machine \
         in front of the operator can render, which only the browser can know, and \
         the one the daemon holds where that is not among them. display.chat_font \
         is a free string",
    ),
];

fn front_end() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .join("dashboard/src");
    let mut out = Vec::new();
    gather(&root, &root, &mut out);
    assert!(
        out.len() > 20,
        "the walk read {} front-end source file(s), so a picker would go unread",
        out.len()
    );
    out
}

fn gather(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, String)>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            gather(&path, root, out);
            continue;
        }
        if path.extension().is_some_and(|held| held == "tsx") {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, reads::must_read(&path)));
        }
    }
}

fn pickers_in(rel: &str, source: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if rel == "components/PageActions.tsx" {
        assert!(source.contains("return <select {...props}"), "the shared picker no longer forwards its options");
        return out;
    }
    for (opener, closer) in [("<select", "</select>"), ("<PageActionSelect", "</PageActionSelect>"), ("role=\"radiogroup\"", "</select>")] {
        let mut rest = source;
        while let Some(at) = rest.find(opener) {
            let tail = &rest[at..];
            let body = match tail.find(closer) {
                Some(end) => &tail[..end],
                None => &tail[..900.min(tail.len())],
            };
            out.push((rel.to_string(), mapped(body)));
            rest = &tail[opener.len()..];
        }
    }
    out
}

fn mapped(body: &str) -> String {
    let Some(at) = body.find(".map") else {
        return "<inline>".to_string();
    };
    let before = &body[..at];
    let start = before
        .rfind(|held: char| !held.is_ascii_alphanumeric() && held != '_')
        .map(|found| found + 1)
        .unwrap_or(0);
    let named = &before[start..];
    if named.is_empty() {
        return "<inline>".to_string();
    }
    named.to_string()
}

#[test]
fn every_picker_an_operator_chooses_from_is_accounted_for() {
    let mut unaccounted: Vec<String> = Vec::new();
    let mut seen: Vec<(String, String)> = Vec::new();
    for (rel, source) in front_end() {
        for (file, options) in pickers_in(&rel, &source) {
            seen.push((file.clone(), options.clone()));
            let known = ACCOUNTED_FOR
                .iter()
                .any(|held| held.file == file && held.options == options);
            if !known {
                unaccounted.push(format!("{file}: {options}"));
            }
        }
    }
    assert!(
        seen.len() >= ACCOUNTED_FOR.len(),
        "the walk found {} picker(s) and {} are accounted for, so it is reading less \
         than the table describes",
        seen.len(),
        ACCOUNTED_FOR.len()
    );
    assert!(
        unaccounted.is_empty(),
        "these are lists an operator chooses from and nothing says where they come \
         from. A list of values the daemon owns has to be held against the daemon by a \
         named gate; a list the browser alone can know has to say so. Add a row:\n  {}",
        unaccounted.join("\n  ")
    );
}

#[test]
fn no_row_outlives_the_picker_it_accounts_for() {
    let mut seen: Vec<(String, String)> = Vec::new();
    for (rel, source) in front_end() {
        seen.extend(pickers_in(&rel, &source));
    }
    let mut stale: Vec<String> = Vec::new();
    for held in ACCOUNTED_FOR {
        let still = seen
            .iter()
            .any(|(file, options)| file == held.file && options == held.options);
        if !still {
            stale.push(format!("{}: {} — {}", held.file, held.options, held.why));
        }
    }
    assert!(
        stale.is_empty(),
        "these rows account for pickers that are not there, so the table describes a \
         page nobody renders:\n  {}",
        stale.join("\n  ")
    );
}

#[test]
fn control_the_walk_reads_a_picker_and_the_list_behind_it() {
    let one = "<select id=\"x\">{PROBE.map((o) => (<option/>))}</select>";
    assert_eq!(
        pickers_in("probe.tsx", one),
        vec![("probe.tsx".to_string(), "PROBE".to_string())]
    );

    let inline = "<select id=\"x\"><option value=\"a\">A</option></select>";
    assert_eq!(
        pickers_in("probe.tsx", inline),
        vec![("probe.tsx".to_string(), "<inline>".to_string())],
        "a picker whose options are written out one by one reads as no picker at all, \
         so a list nobody holds against anything would be added without a row"
    );

    let two = "<select>{A.map(x)}</select><select>{B.map(x)}</select>";
    assert_eq!(pickers_in("probe.tsx", two).len(), 2);

    let radio = "<div role=\"radiogroup\">{CHOICES.map((o) => (<input type=\"radio\"/>))}</div>";
    assert_eq!(
        pickers_in("probe.tsx", radio),
        vec![("probe.tsx".to_string(), "CHOICES".to_string())]
    );

    assert!(
        pickers_in("probe.tsx", "<div>no picker here</div>").is_empty(),
        "the walk reports a picker where there is none, so what it reports cannot be \
         acted on"
    );
}

mod the_calendar_shows_what_it_offers {
    fn schedule_source() -> String {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("the crate lives at <repo>/crates/resolute")
            .join("dashboard/src/components/Schedule.tsx");
        std::fs::read_to_string(&root)
            .unwrap_or_else(|err| panic!("{} is readable: {err}", root.display()))
    }

    #[test]
    fn the_calendar_reads_occurrences_rather_than_the_raw_rows() {
        let source = schedule_source();
        assert!(
            source.contains("'between'"),
            "the calendar asks the store for its rows rather than for the occurrences \
             in the window it is showing, so an event that repeats is drawn on the one \
             day it starts and the repeat the panel offers shows nowhere"
        );
        assert!(
            source.contains("occurrences"),
            "the calendar asks for occurrences and reads a field that is not them"
        );
        assert!(
            !source.contains("store('schedule', 'list')"),
            "the calendar reads the un-expanded list somewhere as well, so which rows an \
             operator sees depends on which call answered last"
        );
    }

    #[test]
    fn saving_one_date_of_a_series_does_not_move_the_series() {
        let source = schedule_source();
        assert!(
            source.contains("value.isRepeat ? await anchorOf(value)"),
            "an occurrence is saved with the date it was drawn on, and the store \
             overwrites the series start, so editing one date of a repeating event \
             moves every earlier date out of existence"
        );
        assert!(
            source.contains("'get'"),
            "the series start is not read back before a save, so there is nothing to \
             keep it at"
        );
    }

    #[test]
    fn every_repeat_the_panel_offers_is_one_the_store_expands() {
        let panel = {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(|p| p.parent())
                .expect("the crate lives at <repo>/crates/resolute")
                .join("dashboard/src/components/DayPanel.tsx");
            std::fs::read_to_string(&root)
                .unwrap_or_else(|err| panic!("{} is readable: {err}", root.display()))
        };
        let offered: Vec<&str> = ["never", "daily", "weekly", "monthly", "yearly"]
            .into_iter()
            .filter(|held| panel.contains(&format!("'{held}'")))
            .collect();
        assert!(
            offered.len() > 3,
            "only {} repeat(s) were read out of the panel, so this holds nothing: \
             {offered:?}",
            offered.len()
        );
        for held in offered {
            assert!(
                resolute::storage::schedule::Repeat::parse(held).is_some(),
                "the panel offers `{held}` and the store cannot parse it, so an event \
                 saved with it is stored as something else or refused"
            );
        }
    }
}
