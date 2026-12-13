use resolute::sandbox::classifier::{
    OPERANDS_NAME_NO_PATH, TARGET_IS_A_NAMED_OPERAND, TARGET_IS_THE_LAST_OPERAND,
    TARGETS_ARE_EVERY_OPERAND, WRITE_BINARIES, literal_write_targets,
};

fn targets(command: &str) -> Vec<String> {
    literal_write_targets(command)
}

#[test]
fn a_command_that_names_the_file_it_changes_has_that_file_read_out_of_it() {
    for (command, want) in [
        ("rm /etc/hosts", vec!["/etc/hosts"]),
        ("rm -rf ./build ./dist", vec!["./build", "./dist"]),
        ("mkdir -p ./a/b", vec!["./a/b"]),
        ("touch ./a", vec!["./a"]),
        ("truncate -s 0 ./a", vec!["./a"]),
        ("chmod 644 /etc/hosts", vec!["/etc/hosts"]),
        ("chown me ./a", vec!["./a"]),
        ("find ./a -delete", vec!["./a"]),
        ("ls ./a && rm ./b", vec!["./b"]),
    ] {
        assert_eq!(
            targets(command),
            want,
            "`{command}` names a file it changes and the check does not read it, so \
             the screen an operator decides from tells them the command names none"
        );
    }
}

#[test]
fn a_file_a_command_only_reads_is_not_read_out_as_one_it_changes() {
    for (command, want) in [
        ("cp /etc/hosts ./local", vec!["./local"]),
        ("mv ./a/b ./c/d", vec!["./c/d"]),
        ("ln -s /etc/hosts ./link", vec!["./link"]),
        ("dd if=/etc/hosts of=./out", vec!["./out"]),
        ("cp --target-directory=./sub /etc/hosts", vec!["./sub"]),
        ("cp -t ./sub /etc/hosts", vec!["./sub"]),
        ("cp --target-directory ./sub /etc/hosts", vec!["./sub"]),
        ("mv -t ./sub ./a", vec!["./sub"]),
    ] {
        assert_eq!(
            targets(command),
            want,
            "`{command}` had the file it reads read out as one it changes, so a \
             command that only copies out of a directory is refused for writing to it"
        );
    }
}

#[test]
fn a_write_binary_with_its_own_target_position_names_the_file_it_writes() {
    for (command, want) in [
        ("sed -i s/a/b/ ./notes.txt", vec!["./notes.txt"]),
        ("tar -cf ./new.tar ./notes.txt", vec!["./new.tar"]),
        ("tar -xf ./old.tar -C ./out", vec!["./out"]),
        ("install ./from ./to", vec!["./to"]),
        ("sort ./in -o ./sorted", vec!["./sorted"]),
    ] {
        assert_eq!(
            targets(command),
            want,
            "`{command}` writes a file in a position of its own - a script edited in \
             place, an archive after -f, an extraction under -C, a destination \
             operand, an output behind -o - and the prompt must name it, or the \
             operator is asked to allow a write the screen does not describe",
        );
    }
    for command in ["sed s/a/b/ ./notes.txt", "tar -tf ./old.tar", "sort ./in"] {
        assert!(
            targets(command).is_empty(),
            "`{command}` only reads, so nothing of its own is a write target: {:?}",
            targets(command)
        );
    }
}

#[test]
fn nothing_that_is_not_a_path_is_read_out_as_one() {
    for command in [
        "kill 1234",
        "npm install lodash",
        "pip install requests",
        "systemctl restart nginx",
        "apt-get install curl",
        "truncate -s 0",
    ] {
        assert!(
            targets(command).is_empty(),
            "`{command}` had something read out of it as a path: {:?}",
            targets(command)
        );
    }
}

#[test]
fn a_redirection_is_still_read_out_of_the_command() {
    assert_eq!(targets("echo hi > ./out"), vec!["./out"]);
    assert_eq!(targets("echo hi | tee ./out"), vec!["./out"]);
    assert!(
        targets("echo hi > $HOME/out").is_empty(),
        "a target hidden behind a variable was read out as a literal one"
    );
}

#[test]
fn every_write_binary_is_in_exactly_one_group() {
    for binary in WRITE_BINARIES {
        let groups = [
            TARGETS_ARE_EVERY_OPERAND,
            TARGET_IS_THE_LAST_OPERAND,
            TARGET_IS_A_NAMED_OPERAND,
            OPERANDS_NAME_NO_PATH,
        ]
        .iter()
        .filter(|group| group.contains(binary))
        .count();
        assert_eq!(
            groups, 1,
            "`{binary}` is a binary this crate treats as a write and {groups} of the \
             four groups say where its operands are, so what the operator is told \
             about it is decided by which branch happens to run first"
        );
    }
    for group in [
        TARGETS_ARE_EVERY_OPERAND,
        TARGET_IS_THE_LAST_OPERAND,
        TARGET_IS_A_NAMED_OPERAND,
        OPERANDS_NAME_NO_PATH,
    ] {
        for binary in group {
            assert!(
                WRITE_BINARIES.contains(binary),
                "`{binary}` is grouped by where its operands are and nothing calls \
                 it a write, so the grouping answers for a command that never \
                 reaches it"
            );
        }
    }
}

#[test]
fn control_a_group_that_lost_an_entry_is_seen() {
    let counted: usize = [
        TARGETS_ARE_EVERY_OPERAND,
        TARGET_IS_THE_LAST_OPERAND,
        TARGET_IS_A_NAMED_OPERAND,
        OPERANDS_NAME_NO_PATH,
    ]
    .iter()
    .map(|group| group.len())
    .sum();
    assert_eq!(
        counted,
        WRITE_BINARIES.len(),
        "the four groups and the list of write binaries are different lengths, so \
         one of them carries a name the other does not"
    );
}
