use resolute::skills::pins;

#[test]
fn pins_written_at_the_same_time_by_many_threads_are_all_kept() {
    let root = resolute::storage::scratch::root().join(format!(
        "skill-pins-race-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    const WRITERS: usize = 8;
    const EACH: usize = 25;
    let start = std::sync::Arc::new(std::sync::Barrier::new(WRITERS));
    let mut threads = Vec::new();
    for w in 0..WRITERS {
        let root = root.clone();
        let start = std::sync::Arc::clone(&start);
        threads.push(std::thread::spawn(move || {
            start.wait();
            for i in 0..EACH {
                pins::pin_version(&root, &format!("skill-{w}-{i}"), "1.0.0").unwrap();
            }
        }));
    }
    for thread in threads {
        thread.join().unwrap();
    }

    let kept = pins::pins_in(&root);
    assert_eq!(
        kept.len(),
        WRITERS * EACH,
        "{} of {} pins written at once survived, so a writer's change was taken back",
        kept.len(),
        WRITERS * EACH
    );
    let _ = std::fs::remove_dir_all(&root);
}
