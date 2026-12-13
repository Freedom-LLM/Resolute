#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;

fn repository_root() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    reads::must_read(&repository_root().join(format!("dashboard/src/{rel}")))
}

fn body_of(source: &str, signature: &str) -> String {
    let at = source
        .find(signature)
        .unwrap_or_else(|| panic!("`{signature}` is nowhere in this file"));
    let tail = &source[at..];
    let open = tail.find('{').expect("a body opens");
    let mut depth = 0usize;
    for (offset, c) in tail[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return tail[open..open + offset + 1].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{signature}` never closes")
}

#[test]
fn every_worker_handed_to_submit_once_returns_the_request_it_started() {
    let cases = [
        ("components/Canvas.tsx", "function send()", "return call("),
        ("components/DeployMenu.tsx", "function send()", "return reply("),
        ("components/SettingsPanel.tsx", "function commit()", "return Promise.allSettled("),
        ("App.tsx", "function startWith(task: string, files: File[] = [])", "return start("),
    ];
    for (file, signature, expected) in cases {
        let body = body_of(&read(file), signature);
        assert!(
            body.contains(expected),
            "{file} `{signature}` starts a request and does not return it, so the once-only \
             guard releases on the next tick and a second press during the request sends \
             again:\n{body}"
        );
    }
}

#[test]
fn control_the_worker_walk_sees_a_request_that_is_not_returned() {
    let returned = "function send() {\n    setSending(true)\n    return reply({ type: 'deploy' })\n  }";
    assert!(
        body_of(returned, "function send()").contains("return reply("),
        "the walk does not see a request that IS returned, so it would report every worker"
    );
    let dropped = "function send() {\n    setSending(true)\n    reply({ type: 'deploy' }).then(() => {})\n  }\n\
                   function later() {\n    return reply({ type: 'other' })\n  }";
    assert!(
        !body_of(dropped, "function send()").contains("return reply("),
        "the walk read past the end of `send` into the next function and took its return \
         for this one"
    );
}

#[test]
fn a_loader_that_can_be_asked_twice_applies_only_the_latest_answer() {
    let cases = [
        ("components/Rail.tsx", "const relist = useCallback(", "listing.current", "if (mine !== listing.current) return"),
        ("components/Schedule.tsx", "const reload = useCallback(", "showing.current", "if (mine !== showing.current) return"),
        ("components/Automations.tsx", "const reload = useCallback(", "listing.current", "if (mine !== listing.current) return"),
        ("components/Notes.tsx", "function open(note: NoteFile)", "opening.current", "if (mine !== opening.current) return"),
        ("components/Library.tsx", "const reload = useCallback(", "listing.current", "if (mine !== listing.current) return"),
    ];
    for (file, signature, token, guard) in cases {
        let body = body_of(&read(file), signature);
        assert!(
            body.contains(token) && body.contains(guard),
            "{file} `{signature}` applies whichever answer lands last, so an older reply \
             can overwrite a newer one when it is asked twice in flight:\n{body}"
        );
        let asked = body
            .find("store(")
            .or_else(|| body.find("reply("))
            .expect("the loader asks the daemon");
        let guarded = body.find(guard).expect("the guard is there");
        assert!(
            guarded > asked,
            "{file}: the guard sits before the request, so it guards nothing"
        );
    }
}

#[test]
fn the_component_walk_covers_every_component_that_asks_the_daemon_without_a_guard() {
    let dir = repository_root().join("dashboard/src/components");
    let mut unguarded = Vec::new();
    let mut asking = 0;
    for entry in reads::absent_or_list(&dir) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".tsx") {
            continue;
        }
        let text = reads::must_read(&entry.path());
        let asks = text.matches("await store(").count() + text.matches("await reply(").count();
        let guards = text.matches("dropped").count() + text.matches(".current) return").count();
        if asks > 0 {
            asking += 1;
        }
        if asks > 0 && guards == 0 {
            unguarded.push(name);
        }
    }
    assert!(
        asking > 0,
        "no component awaits `store(` or `reply(`, so the page asks the daemon some other \
         way and this walk looks at nothing"
    );
    unguarded.sort();
    assert!(
        unguarded.is_empty(),
        "these components await the daemon and apply the answer with no guard against \
         having moved on: {unguarded:?}"
    );
}

fn page_case(name: &str) {
    let root = repository_root();
    let out = std::process::Command::new("timeout")
        .args(["--kill-after=2", "600", "node", "dashboard/tests/observed-state.cjs", name])
        .current_dir(&root)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the page harness starts");
    assert!(out.status.success(), "{name}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    println!("{}", String::from_utf8_lossy(&out.stdout));
}

#[test]
fn a_chronicle_read_for_a_session_the_page_has_left_is_not_applied() {
    page_case("chroniclelate");
}
