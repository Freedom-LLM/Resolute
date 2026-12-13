#[path = "common/reads.rs"]
mod reads;

const HOOK: &str = "dashboard/src/submitOnce.ts";
const COMPONENTS: &str = "dashboard/src/components";

const NOT_A_SUBMIT: &[(&str, &str)] = &[
    (
        "NoteBrowser.tsx",
        "the button opens an empty editor and writes nothing, so there is nothing in \
         flight for a second press to repeat",
    ),
    (
        "SmartHomeDevices.tsx:Set up new device",
        "the button opens the empty device form and writes nothing; the form's own Save \
         takes the latch",
    ),
    (
        "DayPanel.tsx:Add event",
        "the button opens a blank form and writes nothing, so there is nothing in \
         flight for a second press to repeat",
    ),
];

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn windows_around(text: &str, needle: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(needle) {
        let at = from + at;
        let start = at.saturating_sub(300);
        let end = (at + 400).min(text.len());
        let mut left = start;
        while !text.is_char_boundary(left) {
            left += 1;
        }
        let mut right = end;
        while !text.is_char_boundary(right) {
            right -= 1;
        }
        out.push(text[left..right].to_string());
        from = at + needle.len();
    }
    out
}

fn handler_in(window: &str) -> Option<String> {
    let at = window.find("onClick={")?;
    let rest = &window[at + "onClick={".len()..];
    Some(rest.chars().take(24).collect())
}

fn leading_name(handler: &str) -> String {
    handler
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}

fn takes_the_latch(source: &str, handler: &str) -> bool {
    let name = leading_name(handler);
    if name.is_empty() {
        return false;
    }
    let held = format!("const {name} = ");
    let Some(at) = source.find(&held) else {
        return false;
    };
    let line: String = source[at + held.len()..]
        .chars()
        .take_while(|c| *c != '\n')
        .collect();
    if line.starts_with("useSubmitOnce()") {
        return true;
    }
    let outer = leading_name(&line);
    !outer.is_empty()
        && line.starts_with(&format!("{outer}("))
        && source.contains(&format!("const {outer} = useSubmitOnce()"))
}

fn block_after(tail: &str) -> &str {
    let mut depth = 0i32;
    for (at, ch) in tail.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth < 0 {
                    return &tail[..at];
                }
            }
            _ => {}
        }
    }
    tail
}

#[test]
fn the_latch_is_not_something_a_second_press_can_outrun() {
    let hook = reads::must_read(&repository_root().join(HOOK));
    assert!(
        hook.contains("useRef(false)"),
        "the latch is held in state rather than in a ref. Two presses in one tick are \
         both dispatched before the component renders again, so a latch that only \
         takes effect on the next render lets the second one through"
    );
    assert!(
        !hook.contains("useState"),
        "the latch is held in state, which the second press of a double press does \
         not see"
    );
    assert!(
        hook.contains("inFlight.current = true") && hook.contains("inFlight.current = false"),
        "the latch is never taken or never released"
    );
    assert!(
        hook.contains(").then(release, release)"),
        "the latch is released only when the work succeeds, so a submission that \
         fails leaves the control dead for the rest of the session"
    );
    assert!(
        hook.contains("window.setTimeout(release, 0)"),
        "a handler that finishes without a promise releases the latch inside the same \
         tick, so the second press of a double press still runs"
    );
}

#[test]
fn every_control_that_submits_takes_the_latch() {
    let dir = repository_root().join(COMPONENTS);
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).expect("the components are readable") {
        let path = entry
            .expect("a component directory entry is readable")
            .path();
        if path.extension().and_then(|held| held.to_str()) != Some("tsx") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|held| held.to_str())
            .unwrap_or_default()
            .to_string();
        let source = reads::must_read(&path);

        for needle in ["btn btn--save", "aria-label=\"Send\""] {
            for window in windows_around(&source, needle) {
                let Some(handler) = handler_in(&window) else {
                    continue;
                };
                if NOT_A_SUBMIT.iter().any(|(where_it_is, _)| {
                    *where_it_is == name || where_it_is.starts_with(&format!("{name}:"))
                }) && !takes_the_latch(&source, &handler)
                {
                    continue;
                }
                checked += 1;
                assert!(
                    takes_the_latch(&source, &handler),
                    "a control in `{name}` submits without taking the latch, so two \
                     presses in one tick send twice: onClick={{{handler}"
                );
            }
        }
    }
    assert!(
        checked >= 9,
        "the walk found only {checked} controls that submit, which is too few to be \
         reading the components at all"
    );
}

#[test]
fn control_a_row_that_excuses_nothing_is_seen() {
    for (where_it_is, why) in NOT_A_SUBMIT {
        let file = where_it_is.split(':').next().unwrap_or(where_it_is);
        assert!(
            repository_root().join(COMPONENTS).join(file).is_file(),
            "`{where_it_is}` is excused from taking the latch and there is no such \
             component, so the excuse outlived the thing it excused: {why}"
        );
        assert!(
            !why.is_empty(),
            "`{where_it_is}` is excused with no reason written beside it"
        );
    }
}

const BOTH_WAYS: &[(&str, &str)] = &[
    ("Canvas.tsx", "sendOnce"),
    ("Notes.tsx", "folderOnce"),
    ("DeployMenu.tsx", "sendOnce"),
];

#[test]
fn a_key_and_a_control_that_do_one_thing_take_one_latch() {
    let dir = repository_root().join(COMPONENTS);
    for (file, held) in BOTH_WAYS {
        let source = reads::must_read(&dir.join(file));
        assert!(
            takes_the_latch(&source, held),
            "`{held}` in `{file}` is not a latched handler, so this walk is aimed at \
             something that was never guarded"
        );
        assert!(
            source.contains(&format!("onClick={{{held}}}")),
            "the control in `{file}` does not press `{held}`, so the key below and \
             the control above it take different latches and one press each sends"
        );
        let pressed = source
            .split("event.key === 'Enter'")
            .skip(1)
            .any(|tail| block_after(tail).contains(&format!("{held}()")));
        assert!(
            pressed,
            "the key handler in `{file}` does not press `{held}`, so pressing the key \
             and the control together sends twice"
        );
    }
}
