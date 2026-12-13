use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let dir = resolute::storage::scratch::root().join(format!(
        "beneath-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

struct Ground {
    project: PathBuf,
    elsewhere: PathBuf,
}

fn ground(tag: &str) -> Ground {
    let dir = scratch(tag);
    let project = dir.join("project");
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&project).expect("a project");
    std::fs::create_dir_all(&elsewhere).expect("somewhere else");
    std::fs::write(elsewhere.join("theirs.txt"), b"the operator's own\n").expect("their file");
    Ground { project, elsewhere }
}

fn wrote(ground: &Ground, name: &str, body: &str) -> Result<(), std::io::Error> {
    resolute::tools::beneath::write(
        &ground.project,
        &ground.project.join(name),
        body.as_bytes(),
    )
}

#[test]
fn a_link_standing_where_the_file_goes_is_not_followed_out_of_the_project() {
    let ground = ground("leaf");
    std::os::unix::fs::symlink(ground.elsewhere.join("theirs.txt"), ground.project.join("a.txt"))
        .expect("a link");

    let refusal = wrote(&ground, "a.txt", "mine").expect_err("a link was followed");
    assert_eq!(
        std::fs::read_to_string(ground.elsewhere.join("theirs.txt")).unwrap(),
        "the operator's own\n",
        "the write went through a link and landed outside the project"
    );
    assert!(
        refusal.to_string().contains("link"),
        "the refusal does not say a link is why: {refusal}"
    );
}

#[test]
fn a_link_standing_in_for_a_directory_is_not_followed_out_of_the_project() {
    let ground = ground("dir");
    std::os::unix::fs::symlink(&ground.elsewhere, ground.project.join("out")).expect("a link");

    let refusal = wrote(&ground, "out/theirs.txt", "mine").expect_err("a link was followed");
    assert_eq!(
        std::fs::read_to_string(ground.elsewhere.join("theirs.txt")).unwrap(),
        "the operator's own\n",
        "the write went through a directory link and landed outside the project"
    );
    assert!(
        refusal.to_string().contains("link"),
        "the refusal does not say a link is why: {refusal}"
    );
}

#[test]
fn a_file_inside_the_project_is_still_written_through_the_directories_it_needs() {
    let ground = ground("plain");
    wrote(&ground, "src/deep/a.txt", "mine").expect("a plain write inside the project");
    assert_eq!(
        std::fs::read_to_string(ground.project.join("src/deep/a.txt")).unwrap(),
        "mine"
    );
    wrote(&ground, "src/deep/a.txt", "again").expect("a second write to the same file");
    assert_eq!(
        std::fs::read_to_string(ground.project.join("src/deep/a.txt")).unwrap(),
        "again",
        "a rewrite left the first body behind"
    );
}

#[test]
fn a_link_put_there_between_the_check_and_the_write_still_does_not_carry_it_out() {
    let ground = ground("race");
    let target = ground.project.join("rt.txt");
    let theirs = ground.elsewhere.join("theirs.txt");
    let swapping = target.clone();
    let pointed_at = theirs.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let held = stop.clone();
    let swaps = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let swapped = swaps.clone();

    let swapper = std::thread::spawn(move || {
        while !held.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = std::fs::remove_file(&swapping);
            if std::os::unix::fs::symlink(&pointed_at, &swapping).is_ok() {
                swapped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let _ = std::fs::remove_file(&swapping);
            let _ = std::fs::write(&swapping, b"ordinary");
        }
    });

    let mut written = 0;
    let mut refused_at_a_link = 0;
    for attempt in 0..20_000 {
        match resolute::tools::beneath::write(&ground.project, &target, b"mine") {
            Ok(()) => written += 1,
            Err(err) if err.to_string().contains("is a link") => refused_at_a_link += 1,
            Err(_) => {}
        }
        assert_eq!(
            std::fs::read_to_string(&theirs).unwrap(),
            "the operator's own\n",
            "a write landed outside the project through a link swapped in underneath it"
        );
        if attempt >= 400 && written > 0 && refused_at_a_link > 0 {
            break;
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    swapper.join().expect("the swapper panicked");
    let swaps = swaps.load(std::sync::atomic::Ordering::Relaxed);
    assert!(swaps > 0, "the swapper never put a link in place, so no write raced one");
    assert!(
        refused_at_a_link > 0,
        "no write met the link the swapper put in place {swaps} times, so the race was never run"
    );
    assert!(
        written > 0,
        "no write inside the project succeeded while the race ran ({refused_at_a_link} refused at a link), so the gate cannot tell a write that follows no link from a write that never writes"
    );
}

#[test]
fn a_project_reached_through_a_link_is_still_written_in() {
    let ground = ground("linkedroot");
    let through = ground.project.parent().expect("a parent").join("by-link");
    std::os::unix::fs::symlink(&ground.project, &through).expect("a link to the project");

    resolute::tools::beneath::write(&through, &through.join("src/a.txt"), b"mine")
        .expect("a project reached through a link refuses its own writes");
    assert_eq!(
        std::fs::read_to_string(ground.project.join("src/a.txt")).unwrap(),
        "mine"
    );

    resolute::tools::beneath::write(&through, &ground.project.join("src/b.txt"), b"mine")
        .expect("a path under the real project refuses when the root came through a link");
    assert_eq!(
        std::fs::read_to_string(ground.project.join("src/b.txt")).unwrap(),
        "mine"
    );
}

#[test]
fn a_refusal_says_where_the_link_was() {
    let ground = ground("saidwhere");
    std::os::unix::fs::symlink(ground.elsewhere.join("theirs.txt"), ground.project.join("a.txt"))
        .expect("a link");
    let at_the_file = wrote(&ground, "a.txt", "mine").expect_err("a link was followed");
    assert!(
        at_the_file.to_string().contains("a.txt is a link."),
        "a link standing where the file goes is described as one on the way: {at_the_file}"
    );

    std::os::unix::fs::symlink(&ground.elsewhere, ground.project.join("out")).expect("a link");
    let on_the_way = wrote(&ground, "out/theirs.txt", "mine").expect_err("a link was followed");
    assert!(
        on_the_way.to_string().contains("has a link on the way to it"),
        "a link standing in for a directory is not described as one on the way: {on_the_way}"
    );
}
