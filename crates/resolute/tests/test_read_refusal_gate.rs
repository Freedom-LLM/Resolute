use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

#[path = "common/enforcement.rs"]
mod enforcement;
#[path = "common/reads.rs"]
mod reads;

fn scratch(tag: &str) -> PathBuf {
    let root = resolute::storage::scratch::root().join(format!(
        "resolute-readgate-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn refusal(body: impl FnOnce()) -> String {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
    let panic = outcome.expect_err(
        "a read that failed was answered with a value, so an assertion computed \
         from it says nothing about what the file holds",
    );
    match panic.downcast_ref::<String>() {
        Some(said) => said.clone(),
        None => match panic.downcast_ref::<&str>() {
            Some(said) => said.to_string(),
            None => panic!("the refusal carries no message this test can read"),
        },
    }
}

#[test]
fn a_file_that_is_not_there_reads_as_empty_and_one_that_will_not_read_is_refused() {
    let root = scratch("file");

    assert!(
        reads::absent_or_read(&root.join("never-written")).is_empty(),
        "a file that was never written is not the same as one that will not read"
    );

    let written = root.join("written");
    std::fs::write(&written, "a line").unwrap();
    assert_eq!(reads::absent_or_read(&written), "a line");

    let a_directory = root.join("a-directory");
    std::fs::create_dir_all(&a_directory).unwrap();
    let said = refusal(|| {
        reads::absent_or_read(&a_directory);
    });
    assert!(
        said.contains("cannot be read"),
        "the refusal does not say the file could not be read: {said}"
    );
    assert!(
        said.contains("a-directory"),
        "the refusal does not name what it could not read: {said}"
    );
}

#[test]
fn a_file_that_must_be_there_is_refused_when_it_is_not() {
    let root = scratch("must");
    let said = refusal(|| {
        reads::must_read(&root.join("never-written"));
    });
    assert!(
        said.contains("never-written"),
        "the refusal does not name the file it expected: {said}"
    );
}

#[test]
fn a_directory_that_is_not_there_lists_as_empty_and_one_that_will_not_list_is_refused() {
    let root = scratch("dir");

    assert!(
        reads::absent_or_list(&root.join("never-made")).is_empty(),
        "a directory that was never made is not the same as one that will not list"
    );

    let holding = root.join("holding");
    std::fs::create_dir_all(&holding).unwrap();
    std::fs::write(holding.join("one"), "").unwrap();
    assert_eq!(reads::absent_or_list(&holding).len(), 1);

    let a_file = root.join("a-file");
    std::fs::write(&a_file, "").unwrap();
    let said = refusal(|| {
        reads::absent_or_list(&a_file);
    });
    assert!(
        said.contains("cannot be listed"),
        "the refusal does not say the directory could not be listed: {said}"
    );

    let forbidden = root.join("forbidden");
    std::fs::create_dir_all(&forbidden).unwrap();
    std::fs::set_permissions(&forbidden, std::fs::Permissions::from_mode(0o000)).unwrap();
    let denied = std::fs::read_dir(&forbidden).is_err();
    let said = denied.then(|| {
        refusal(|| {
            reads::absent_or_list(&forbidden);
        })
    });
    let _ = std::fs::set_permissions(&forbidden, std::fs::Permissions::from_mode(0o755));
    match said {
        Some(said) => assert!(
            said.contains("forbidden"),
            "the refusal does not name the directory it could not list: {said}"
        ),
        None => enforcement::stood_down(
            "the refusal of a directory this account cannot list",
            Some("this account lists a mode-000 directory, as root does"),
            "this gate as an account other than root",
        ),
    }
}

#[test]
fn a_read_for_panic_text_carries_the_reason_rather_than_hiding_it() {
    let root = scratch("message");
    let a_directory = root.join("a-directory");
    std::fs::create_dir_all(&a_directory).unwrap();
    let said = reads::read_for_a_message(&a_directory);
    assert!(
        said.contains("cannot be read"),
        "a read taken for panic text hid the reason it failed: {said}"
    );
}
