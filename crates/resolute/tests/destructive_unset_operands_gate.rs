use resolute::sandbox::catastrophic::{detect, Tier, UNREAD_DESTRUCTIVE};

#[test]
fn never_set_values_cannot_pick_destructive_targets_but_ordinary_home_writes_stay_ordinary() {
    for command in [
        "rm $X /", "rm -rf \"$X\"", "shred $X", "wipefs $X", "mkfs.ext4 $X",
        "chmod -R 777 $X", "chown -R root $X", "truncate -s 0 $X", "tee $X",
        "userdel $X", "cp source $X", "mv source $X", "ln source $X", "install source $X",
        "cp -t $X source", "dd if=source of=$X", "dd if=$X of=destination.txt", "dcfldd of=$X", "ddrescue source $X",
        "find $X -delete", "sed -i 's/a/b/' $X", "rm ${X}/notes", "rm ${!X}",
    ] {
        let found = detect(command);
        eprintln!("{command:?} => {found:?}");
        assert!(found.is_some_and(|found| found.pattern == UNREAD_DESTRUCTIVE || found.tier == Tier::HardBlocked), "{command}");
    }
    for command in [
        "echo x > \"$HOME/notes.txt\"", "printf x > \"$HOME/notes.txt\"",
        "cp $X destination.txt", "echo $X", "git status",
        "X=notes.txt; rm $X", "unset X; rm $X notes.txt",
    ] {
        let found = detect(command);
        eprintln!("control {command:?} => {found:?}");
        assert_ne!(found.map(|found| found.pattern), Some(UNREAD_DESTRUCTIVE), "{command}");
    }
}
