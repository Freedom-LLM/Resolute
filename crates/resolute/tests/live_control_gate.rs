#[path = "common/reads.rs"]
mod reads;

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
        "the walk found {} front-end source file(s), so a control that reaches \
         nothing would go unread",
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
        if path.extension().is_some_and(|found| found == "tsx") {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            out.push((rel, reads::must_read(&path)));
        }
    }
}

fn buttons(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = source;
    while let Some(at) = rest.find("<button") {
        let tail = &rest[at..];
        let end = opening_ends(tail);
        out.push(tail[..end].to_string());
        rest = &tail[end..];
    }
    out
}

fn opening_ends(tail: &str) -> usize {
    let mut depth = 0usize;
    for (at, ch) in tail.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            '>' if depth == 0 => return at + 1,
            _ => {}
        }
    }
    tail.len()
}

#[test]
fn every_button_an_operator_can_press_has_something_behind_it() {
    let mut inert: Vec<String> = Vec::new();
    let mut counted = 0;
    for (rel, source) in front_end() {
        for opening in buttons(&source) {
            counted += 1;
            if opening.contains("onClick=") || opening.contains("type=\"submit\"") {
                continue;
            }
            inert.push(format!("{rel}: {}", opening.replace('\n', " ")));
        }
    }

    assert!(
        counted > 25,
        "the walk read {counted} button(s), which cannot be right"
    );
    assert!(
        inert.is_empty(),
        "these are buttons an operator can press and nothing is behind them, so \
         pressing one does nothing and says nothing:\n  {}",
        inert.join("\n  ")
    );
}

#[test]
fn the_walk_sees_a_button_with_nothing_behind_it() {
    let planted = "<button type=\"button\" className=\"roundBtn\" aria-label=\"Probe\">";
    let wrapped = "<button type=\"button\" title={said.length > 0 ? said : undefined} \
                   onClick={() => act()}>";
    assert!(
        buttons(wrapped)[0].contains("onClick="),
        "an attribute holding a comparison ends the read early, so a wired control is \
         reported as one that reaches nothing: {}",
        buttons(wrapped)[0]
    );
    let found = buttons(planted);
    assert_eq!(found.len(), 1, "the walk did not find the button at all");
    assert!(
        !found[0].contains("onClick="),
        "the walk reads a button with no handler as one that has one, so the check \
         above passes for everything"
    );

    let wired = "<button type=\"button\" onClick={() => act()}>";
    assert!(
        buttons(wired)[0].contains("onClick="),
        "the walk reads a wired button as an inert one, so the check above would \
         refuse every control in the tree"
    );
}

fn stylesheet() -> String {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .join("dashboard/src/styles.css");
    reads::must_read(&root)
}

fn rule(sheet: &str, selector: &str) -> String {
    let (_, tail) = sheet
        .split_once(&format!("\n{selector} {{"))
        .unwrap_or_else(|| panic!("the stylesheet declares no `{selector}`"));
    tail.split_once('}')
        .map(|(body, _)| body.to_string())
        .unwrap_or_else(|| panic!("`{selector}` is opened and never closed"))
}

#[test]
fn a_dialog_that_asks_before_acting_covers_the_page_rather_than_the_control() {
    let sheet = stylesheet();
    let confirm = rule(&sheet, ".confirm");
    assert!(
        confirm.contains("position: fixed"),
        "the dialog is placed against its nearest positioned ancestor, and every \
         control that opens one sits inside a small positioned box, so the dialog is \
         drawn a few pixels wide inside that box and an operator cannot read or reach \
         it: {confirm}"
    );
    assert!(
        confirm.contains("inset: 0"),
        "the dialog does not cover the page, so what is behind it stays clickable \
         while it is open: {confirm}"
    );

    let mut opens: Vec<String> = Vec::new();
    for (rel, source) in front_end() {
        if source.contains("className=\"confirm\"") {
            opens.push(rel);
        }
    }
    assert!(
        opens.len() >= 2,
        "the walk found {} component(s) opening a dialog, so the rule above is held \
         against almost nothing",
        opens.len()
    );
}
