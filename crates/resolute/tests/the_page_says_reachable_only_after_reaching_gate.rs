#[path = "common/reads.rs"]
mod reads;

const PANEL: &str = "dashboard/src/components/SettingsProviders.tsx";
const REACHING: &str = "const reaching = what === 'provider.reach'";
const GUARD: &str = "if (reaching) {";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn every(text: &str, needle: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(needle) {
        out.push(from + at);
        from += at + needle.len();
    }
    out
}

fn blocks(text: &str, opener: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    for start in every(text, opener) {
        let mut depth = 0usize;
        let mut at = start + opener.len() - 1;
        while at < bytes.len() {
            match bytes[at] {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        out.push((start, at));
                        break;
                    }
                }
                _ => {}
            }
            at += 1;
        }
    }
    out
}

#[test]
fn the_word_the_page_prints_about_reaching_is_set_only_by_the_request_that_reaches() {
    let panel = reads::must_read(&repository_root().join(PANEL));

    for aimed in ["accepted: 'Reachable'", "rejected: 'Unreachable'"] {
        assert!(
            panel.contains(aimed),
            "`{PANEL}` does not carry `{aimed}`, so this walk is aimed at a word \
             the page does not print and everything below it holds nothing"
        );
    }
    assert!(
        panel.contains(REACHING),
        "`{PANEL}` does not tell the two requests apart with `{REACHING}`, so \
         nothing here can say which of them set the word"
    );

    let guarded = blocks(&panel, GUARD);
    assert!(
        !guarded.is_empty(),
        "`{PANEL}` carries no `{GUARD}` block, so the walk below has nothing to \
         measure against"
    );

    let mut loose: Vec<String> = Vec::new();
    for word in ["setState('accepted')", "setState('rejected')"] {
        for at in every(&panel, word) {
            if !guarded
                .iter()
                .any(|(open, close)| at > *open && at < *close)
            {
                let line = panel[..at].matches('\n').count() + 1;
                loose.push(format!("{PANEL}:{line} {word}"));
            }
        }
    }

    assert!(
        loose.is_empty(),
        "the page sets the word it prints about whether an endpoint answered from \
         somewhere other than the request that asks the endpoint. An operator who \
         stores a provider is then told its address was reached, which nothing \
         did:\n{}",
        loose.join("\n")
    );
}

#[test]
fn control_the_walk_sees_a_word_set_outside_the_request_that_reaches() {
    let planted = "function send(what) {\n  const reaching = what === 'provider.reach'\n  \
                   return reply().then(() => {\n    setState('accepted')\n    \
                   if (reaching) {\n      setSaid('offered')\n    }\n  })\n}\n";
    let guarded = blocks(planted, GUARD);
    assert!(
        !guarded.is_empty(),
        "the block finder reads past a guard it is looking straight at"
    );
    let at = every(planted, "setState('accepted')");
    assert_eq!(at.len(), 1, "the planted source carries one word to find");
    assert!(
        !guarded
            .iter()
            .any(|(open, close)| at[0] > *open && at[0] < *close),
        "a word set before the guard is read as though the guard covered it, so \
         this walk would pass over the defect it exists for"
    );

    let held = "function send(what) {\n  const reaching = what === 'provider.reach'\n  \
                return reply().then(() => {\n    if (reaching) {\n      \
                setState('accepted')\n    }\n  })\n}\n";
    let inside = blocks(held, GUARD);
    let there = every(held, "setState('accepted')");
    assert!(
        inside
            .iter()
            .any(|(open, close)| there[0] > *open && there[0] < *close),
        "a word set inside the guard is reported as loose, so the walk would fail \
         on source that is right"
    );
}
