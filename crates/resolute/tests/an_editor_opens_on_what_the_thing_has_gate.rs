#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;
use std::process::{Command, Stdio};

use resolute::storage::cronreading::{Every, compose};

const EDITOR: &str = "dashboard/src/components/AutomationEditor.tsx";
const SCHEDULE: &str = "dashboard/src/components/schedule.ts";
const DEPLOY: &str = "dashboard/src/components/DeployMenu.tsx";
const APP: &str = "dashboard/src/App.tsx";

fn repository_root() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    reads::must_read(&repository_root().join(rel))
}

fn parsed_by_the_page(crons: &[String]) -> Vec<String> {
    let dir = resolute::storage::scratch::root().join(format!(
        "editor-opens-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let driver = dir.join("drive.mjs");
    let list = crons
        .iter()
        .map(|c| format!("{:?}", c))
        .collect::<Vec<_>>()
        .join(", ");
    std::fs::write(
        &driver,
        format!(
            "import {{ register }} from 'node:module'\nregister('data:text/javascript,' + encodeURIComponent('export async function resolve(specifier, context, next) {{ try {{ return await next(specifier, context) }} catch (error) {{ if (specifier.startsWith(\".\") && !specifier.endsWith(\".ts\")) return next(specifier + \".ts\", context); throw error }} }}'))\nconst {{ scheduleFromCron }} = await import('{}')\nfor (const cron of [{list}]) console.log(JSON.stringify(scheduleFromCron(cron)))\n",
            repository_root().join(SCHEDULE).display()
        ),
    )
    .expect("a driver");
    let output = Command::new("timeout")
        .args(["--kill-after=3", "600", "node", "--experimental-strip-types", "--no-warnings"])
        .arg(&driver)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|err| {
            panic!("node is not on this host ({err}), so this gate cannot drive the page's logic and must not say it holds")
        });
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "the driver did not run: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn every_schedule_the_daemon_composes_is_read_back_by_the_editor_as_what_it_was() {
    let cases: Vec<(Every, u32, u32, u32, u32, &str)> = vec![
        (Every::Hourly, 0, 45, 1, 1, r#"{"frequency":"hourly","time":"00:45","weekday":1,"day":1}"#),
        (Every::Daily, 7, 30, 1, 1, r#"{"frequency":"daily","time":"07:30","weekday":1,"day":1}"#),
        (Every::Daily, 23, 5, 1, 1, r#"{"frequency":"daily","time":"23:05","weekday":1,"day":1}"#),
        (Every::Weekdays, 9, 0, 1, 1, r#"{"frequency":"weekdays","time":"09:00","weekday":1,"day":1}"#),
        (Every::Weekly, 18, 15, 5, 1, r#"{"frequency":"weekly","time":"18:15","weekday":5,"day":1}"#),
        (Every::Weekly, 6, 0, 0, 1, r#"{"frequency":"weekly","time":"06:00","weekday":0,"day":1}"#),
        (Every::Monthly, 12, 0, 1, 31, r#"{"frequency":"monthly","time":"12:00","weekday":1,"day":31}"#),
    ];
    let crons: Vec<String> = cases
        .iter()
        .map(|(every, hour, minute, weekday, day, _)| {
            compose(*every, *hour, *minute, *weekday, *day).expect("the daemon composes this schedule")
        })
        .collect();
    let seen = parsed_by_the_page(&crons);
    assert_eq!(seen.len(), cases.len());
    for ((case, cron), got) in cases.iter().zip(&crons).zip(&seen) {
        assert_eq!(
            got, case.5,
            "the editor read `{cron}` back as {got}, so opening this automation would show a different schedule than it has"
        );
    }
}

#[test]
fn a_schedule_the_editor_did_not_write_is_not_mistaken_for_one_it_did() {
    let foreign = [
        "*/15 * * * *".to_string(),
        "0 12 29 2 *".to_string(),
        "0 9 * * 1,3".to_string(),
        "0 9 1 * 1".to_string(),
        "60 9 * * *".to_string(),
        "not a cron".to_string(),
        "".to_string(),
    ];
    for got in parsed_by_the_page(&foreign) {
        assert_eq!(got, "null", "a schedule these controls cannot express was read as one they can: {got}");
    }
}

#[test]
fn the_editor_opens_on_the_schedule_the_automation_has_and_only_composes_when_a_control_changes() {
    let editor = read(EDITOR);
    assert!(
        editor.contains("scheduleFromCron(automation.cron)")
            && editor.contains("useState(known ?? DEFAULT_SCHEDULE)"),
        "AutomationEditor initializes the schedule controls to DEFAULT_SCHEDULE rather than to what the automation has, so opening one to rename it replaces when it runs"
    );
    assert!(
        editor.contains("if (JSON.stringify(schedule) === composedFor) return"),
        "the editor composes a cron on open even when the controls already describe the automation, which replaces its cron with a recomposed one"
    );
    assert!(
        editor.contains("JSON.stringify(known ?? DEFAULT_SCHEDULE)"),
        "an existing automation opens with nothing composed for its controls, so the first render recomposes"
    );
}

#[test]
fn the_deploy_menu_refuses_in_the_send_and_not_only_on_the_button() {
    let deploy = read(DEPLOY);
    let send = deploy
        .split("function send()")
        .nth(1)
        .and_then(|tail| tail.split("setSending(true)").next())
        .expect("send is there");
    assert!(
        send.contains("if (!drivable && !watching)") && send.contains("if (!chosen.configured)") && send.contains("to.length === 0"),
        "send() trusts the button's disabled state, so Enter in the destination field sends with no destination, to a target with no token, from a page that cannot act:\n{send}"
    );
    assert!(
        deploy.contains("disabled={sending || !(drivable || watching) || !chosen.configured || destination.trim().length === 0}"),
        "the Send button is enabled on a page that cannot act or a target with no token"
    );
}

#[test]
fn a_theme_that_could_not_be_read_is_not_written_over() {
    let app = read(APP);
    assert!(
        !app.contains(".catch(() => setThemeLoaded(true))"),
        "App.tsx marks the theme loaded when the read failed, so the next render writes the browser's default over the operator's stored theme"
    );
    let toggle = app
        .split("const toggleTheme = onceTheme(() => {")
        .nth(1)
        .and_then(|tail| tail.split("\n  })").next())
        .expect("the theme is written by the operator's toggle");
    assert!(
        toggle.contains("writeSettings({ 'display.theme': next }"),
        "the toggle changes the theme without storing it: {toggle}"
    );
    assert_eq!(
        app.matches("'display.theme': ").count() - app.matches("inEffect(held, { 'display.theme': ").count(),
        1,
        "App.tsx writes the theme from somewhere other than the operator's toggle, so a render can store a theme nobody chose"
    );
    assert!(
        app.contains("onToggleTheme={toggleTheme}"),
        "the rail's theme control does not reach the toggle that stores the choice"
    );
}
