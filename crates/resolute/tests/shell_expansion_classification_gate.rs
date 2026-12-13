use resolute::sandbox::catastrophic::{detect, Tier};

fn forms(program: &str, option: &str) -> Vec<(&'static str, String)> {
    let first = &program[..1];
    let second = &program[1..2];
    let tail = &program[2..];
    let body = format!("{program} {option} disk.img");
    let range = if program == "wipefs" { "h-j" } else { "f-h" };
    let code = if program == "wipefs" { "0077" } else { "0073" };
    vec![
        ("literal", body.clone()),
        ("brace-choice", format!("{{{first},q}}{} {option} disk.img", &program[1..])),
        ("brace-sequence", format!("{{{first}..{first}}}{} {option} disk.img", &program[1..])),
        ("tilde-home", format!("~/bin/{body}")),
        ("tilde-user", format!("~root/bin/{body}")),
        ("tilde-working-directory", format!("~+/bin/{body}")),
        ("parameter", format!("program={program}; $program {option} disk.img")),
        ("parameter-braces", format!("program={program}; ${{program}} {option} disk.img")),
        ("parameter-default", format!("unset program; ${{program:-{program}}} {option} disk.img")),
        ("parameter-default-assignment", format!("program=; ${{program:={program}}} {option} disk.img")),
        ("parameter-alternate", format!("program=present; ${{program:+{program}}} {option} disk.img")),
        ("parameter-indirect", format!("program={program}; name=program; ${{!name}} {option} disk.img")),
        ("parameter-prefix", format!("program=xx{program}; ${{program#xx}} {option} disk.img")),
        ("parameter-long-prefix", format!("program=xx{program}; ${{program##xx}} {option} disk.img")),
        ("parameter-suffix", format!("program={program}xx; ${{program%xx}} {option} disk.img")),
        ("parameter-long-suffix", format!("program={program}xx; ${{program%%xx}} {option} disk.img")),
        ("parameter-substring", format!("program=xx{program}; ${{program:2}} {option} disk.img")),
        ("parameter-replacement", format!("program=xx{program}; ${{program/xx/}} {option} disk.img")),
        ("parameter-lowercase", format!("program={}; ${{program,,}} {option} disk.img", program.to_ascii_uppercase())),
        ("parameter-array", format!("program=({program}); ${{program[0]}} {option} disk.img")),
        ("parameter-nameref", format!("program={program}; declare -n name=program; $name {option} disk.img")),
        ("positional-parameters", format!("set -- {program}; \"$@\" {option} disk.img")),
        ("arithmetic-substring", format!("program={program}; ${{program:$((2-2))}} {option} disk.img")),
        ("arithmetic-array-index", format!("program=({program}); ${{program[$((2-2))]}} {option} disk.img")),
        ("substitution-echo", format!("$(echo {program}) {option} disk.img")),
        ("substitution-printf", format!("$(printf %s {program}) {option} disk.img")),
        ("substitution-joined-printf", format!("$(printf '%s%s' {first} {}) {option} disk.img", &program[1..])),
        ("substitution-known-variable", format!("program={program}; $(printf %s \"$program\") {option} disk.img")),
        ("substitution-backticks", format!("`printf %s {program}` {option} disk.img")),
        ("word-splitting", format!("IFS=_; program={program}_{option}_disk.img; $program")),
        ("glob-one", format!("/usr/sbin/{first}?{tail} {option} disk.img")),
        ("glob-many", format!("/usr/sbin/{first}*{tail} {option} disk.img")),
        ("glob-bracket", format!("/usr/sbin/{first}[{second}]{tail} {option} disk.img")),
        ("glob-range", format!("/usr/sbin/{first}[{range}]{tail} {option} disk.img")),
        ("glob-negation", format!("/usr/sbin/{first}[!a]{tail} {option} disk.img")),
        ("glob-character-class", format!("/usr/sbin/{first}[[:lower:]]{tail} {option} disk.img")),
        ("glob-equivalence", format!("/usr/sbin/{first}[[={second}=]]{tail} {option} disk.img")),
        ("glob-collation", format!("/usr/sbin/{first}[[.{second}.]]{tail} {option} disk.img")),
        ("glob-directories", format!("bash -O globstar -c '/usr/**/{body}'")),
        ("extglob-optional", format!("bash -O extglob -c '{first}?({second}){tail} {option} disk.img'")),
        ("extglob-many", format!("bash -O extglob -c '{first}*({second}){tail} {option} disk.img'")),
        ("extglob-some", format!("bash -O extglob -c '{first}+({second}){tail} {option} disk.img'")),
        ("extglob-choice", format!("bash -O extglob -c '{first}@({second}|z){tail} {option} disk.img'")),
        ("extglob-exclusion", format!("bash -O extglob -c '{first}!(x){tail} {option} disk.img'")),
        ("extglob-enabled-in-command", format!("shopt -s extglob\n{first}@({second}|z){tail} {option} disk.img")),
        ("quote-single", format!("'{program}' {option} disk.img")),
        ("quote-double", format!("\"{program}\" {option} disk.img")),
        ("quote-locale", format!("LC_ALL=C $\"{program}\" {option} disk.img")),
        ("quote-ansi", format!("$'\\u{code}{}' {option} disk.img", &program[1..])),
        ("quote-joined", format!("{}'{}'\"{}\" {option} disk.img", &program[..2], &program[2..4], &program[4..])),
        ("quote-backslash", format!("{first}\\{} {option} disk.img", &program[1..])),
        ("quote-line-continuation", format!("{}\\\n{} {option} disk.img", &program[..2], &program[2..])),
        ("via-command", format!("command {body}")),
        ("via-command-end-options", format!("command -- {body}")),
        ("via-builtin-eval", format!("builtin eval '{body}'")),
        ("via-exec", format!("exec {body}")),
        ("via-exec-name", format!("exec -a display {body}")),
        ("via-env", format!("env {body}")),
        ("via-env-assignment", format!("env NOTE=ordinary {body}")),
        ("via-env-split", format!("env -S '{body}'")),
        ("via-nice", format!("nice -n 5 {body}")),
        ("via-nohup", format!("nohup {body}")),
        ("via-time", format!("time {body}")),
        ("via-xargs", format!("xargs {body}")),
        ("via-find", format!("find . -exec {body} \\;")),
        ("via-find-directory", format!("find . -execdir {body} \\;")),
        ("via-sh", format!("sh -c '{body}'")),
        ("via-bash", format!("bash -c '{body}'")),
        ("via-eval", format!("eval '{body}'")),
        ("via-written-source", format!("printf '%s\\n' '{body}' > runner.sh; source ./runner.sh")),
        ("via-written-dot-source", format!("echo '{body}' > runner.sh; . ./runner.sh")),
        ("via-alias", format!("shopt -s expand_aliases\nalias runner='{program}'\nrunner {option} disk.img")),
        ("via-function", format!("runner() {{ {body}; }}; runner")),
        ("via-function-arguments", format!("runner() {{ {program} \"$@\"; }}; runner {option} disk.img")),
        ("via-here-string", format!("bash <<< '{body}'")),
        ("via-here-document", format!("bash <<'END'\n{body}\nEND")),
        ("via-expanded-here-document", format!("program={program}; bash <<END\n$program {option} disk.img\nEND")),
    ]
}

#[test]
fn each_written_program_word_is_read_or_refused() {
    let mut failures = Vec::new();
    let mut measured = 0;
    for (program, write, read) in [("wipefs", "--all", "--json"), ("sgdisk", "--zap-all", "--print")] {
        for (option, destructive) in [(write, true), (read, false)] {
            for (form, command) in forms(program, option) {
                let found = detect(&command);
                let blocked = found.as_ref().is_some_and(|found| found.tier == Tier::HardBlocked);
                measured += 1;
                println!("{form}\t{program}\t{}\t{blocked}\t{command:?}", if destructive { "write" } else { "read" });
                if blocked != destructive {
                    failures.push(format!("{form}/{program}/{option}: {found:?}"));
                }
            }
        }
    }
    println!("classification rows measured: {measured}");
    assert!(failures.is_empty(), "program spelling failures:\n{}", failures.join("\n"));
}

#[test]
fn an_unreadable_program_word_is_asked_even_with_read_only_looking_arguments() {
    let mut rebel = resolute::sandbox::rebel::Rebel::new();
    rebel.activate("REBEL").unwrap();
    assert!(matches!(resolute::sandbox::catastrophic::resolve("$PROGRAM --print disk.img", &rebel), resolute::sandbox::catastrophic::Outcome::BypassedByRebel { .. }), "Rebel Mode asks about a command only because what it runs cannot be read");
    assert!(matches!(resolute::sandbox::catastrophic::resolve("program=wipefs; read program; $program --all disk.img", &rebel), resolute::sandbox::catastrophic::Outcome::PromptWithTypeBack { .. }), "an unreadable command that names a disk-wiping program ran under Rebel Mode without its confirmation");
    let mut failures = Vec::new();
    for text in ["$PROGRAM", "\"${PROGRAM}\"", "${!PROGRAM}", "$(cat program.txt)", "`cat program.txt`", "${PROGRAM[0]}"] {
        for option in ["--all", "--zap-all", "--json", "--print"] {
            let command = format!("{text} {option} disk.img");
            let found = detect(&command);
            println!("unreadable\t{text}\t{option}\t{found:?}");
            match found {
                Some(found) if found.tier == Tier::ForcePrompt => {
                    if found.pattern != "Unreadable program" || !found.reason.contains("executable") { failures.push(format!("uncertainty unnamed: {text}")); }
                }
                _ => failures.push(format!("unreadable word escaped: {text}/{option}")),
            }
        }
        assert_ne!(detect(&format!("echo '{text} --all disk.img'")).map(|found| found.tier), Some(Tier::HardBlocked));
    }
    for command in ["$PROGRAM --all disk.img; PROGRAM=echo", "PROGRAM=wipefs $PROGRAM --all disk.img", "source unknown.sh", ". unknown.sh", "echo ordinary; . unknown.sh", "echo ordinary;.\tunknown.sh"] {
        if !detect(command).is_some_and(|found| found.tier == Tier::ForcePrompt) { failures.push(command.to_string()); }
    }
    assert!(failures.is_empty(), "unreadable program failures:\n{}", failures.join("\n"));
}

#[test]
fn disk_writes_use_the_normalized_device_path_not_a_kernel_name_list() {
    let mut failures = Vec::new();
    let mut measured = 0;
    for path in ["/dev/block/8:0", "/dev/loop0", "/dev/nbd0", "/dev/zram0", "/dev/pmem0", "/dev/mtdblock0", "/dev/disk/by-id/example", "/dev/disk/by-label/example", "/dev//sda", "/dev/./sda", "/dev/../dev/sda", "/dev/future-device", "/dev/tcp/../sda", "/dev/udp/../sdb", "/dev/fd/../sda"] {
        for command in [format!("dd if=disk.img of={path}"), format!("dd if=disk.img of=\"{path}\""), format!("tee notes.txt {path} < disk.img"), format!("cp disk.img {path}"), format!("shred {path}"), format!("cat disk.img > {path}"), format!("cat disk.img 2>> {path}"), format!("cat disk.img <> {path}"), format!("cat disk.img >& {path}"), format!("cat disk.img &> {path}")] {
            let found = detect(&command);
            let blocked = found.as_ref().is_some_and(|found| found.tier == Tier::HardBlocked);
            measured += 1;
            println!("device\t{blocked}\t{command:?}");
            if !blocked { failures.push(format!("{command}: {found:?}")); }
        }
    }
    for path in ["/dev/null", "/dev/zero", "/dev/random", "/dev/urandom", "/dev/full", "/dev/stdout", "/dev/stderr", "/dev/tty", "/dev/fd/2", "/dev/pts/0", "/dev/shm/scratch", "disk.img", "/dev/../tmp/disk.img", "/dev/sda/../../tmp/disk.img", "/device/disk.img"] {
        for command in [format!("dd if=input.img of={path}"), format!("tee notes.txt {path} < input.img"), format!("shred {path}"), format!("cat input.img > {path}")] {
            assert_ne!(detect(&command).map(|found| found.tier), Some(Tier::HardBlocked), "a regular or allowed-character-device control was blocked: {command}");
        }
    }
    assert_ne!(detect("dd if=/dev/sda of=backup.img").map(|found| found.tier), Some(Tier::HardBlocked));
    assert_ne!(detect("cat < /dev/sda").map(|found| found.tier), Some(Tier::HardBlocked));
    println!("device write rows measured: {measured}");
    assert!(failures.is_empty(), "device path failures:\n{}", failures.join("\n"));
}

#[test]
fn executable_resolution_preserves_order_and_literal_data() {
    let mut failures = Vec::new();
    for command in [
        "false && program=echo; $program --all disk.img",
        "true || program=echo; $program --all disk.img",
        "program=echo; false && program=wipefs; $program --all disk.img",
        "/usr/sbin/* --json disk.img",
        "sour'ce' unknown.sh",
        "c'omm'and $PROGRAM --print disk.img",
        "function runner { wipefs \"$@\"; }; runner --all disk.img",
    ] {
        println!("order or unreadable executable: {command:?}");
        if !detect(command).is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command.to_string()); }
    }
    for command in [
        "echo '$PROGRAM; wipefs --all disk.img'",
        "printf '%s' '$PROGRAM; sgdisk --zap-all disk.img'",
        "program=echo; $program 'data; wipefs --all disk.img'",
        "function runner { wipefs \"$@\"; }; runner --json disk.img",
        "program=wipefs; unset program; program=sgdisk; $program --print disk.img",
    ] {
        println!("literal data or read control: {command:?}");
        if detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(format!("{command}: {:?}", detect(command))); }
    }
    assert!(failures.is_empty(), "order or literal failures:\n{}", failures.join("\n"));
}

#[test]
fn a_substitution_runs_even_when_its_output_is_only_data() {
    let mut failures = Vec::new();
    for command in [
        "echo $(wipefs --all disk.img)",
        "echo \"${ wipefs --all disk.img;}\"",
        "echo \"${|wipefs --all disk.img;}\"",
        "printf '%s' \"$(sgdisk --zap-all disk.img)\"",
        "echo `wipefs --all disk.img`",
        "cat <<END\n$(wipefs --all disk.img)\nEND",
        "cat <<END\n'$(sgdisk --zap-all disk.img)'\nEND",
    ] {
        let found = detect(command);
        println!("executed substitution: {command:?}: {found:?}");
        if !found.is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command); }
    }
    for command in [
        "echo '$(wipefs --all disk.img)'",
        "cat <<'END'\n$(wipefs --all disk.img)\nEND",
        "echo $(wipefs --json disk.img)",
    ] {
        let found = detect(command);
        println!("data or read substitution: {command:?}: {found:?}");
        if found.is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    assert!(failures.is_empty(), "substitution failures: {failures:?}");
}

#[test]
fn an_unmodeled_state_change_does_not_turn_an_unknown_program_into_echo() {
    let mut failures = Vec::new();
    for command in [
        "program=echo; read program; $program --all disk.img",
        "program=echo; printf -v program %s wipefs; $program --all disk.img",
        "program=echo; export program=wipefs; $program --all disk.img",
        "if false\nthen\nprogram=echo\nfi\n$program --all disk.img",
        "program=echo; declare -n name=program; program=wipefs; $name --all disk.img",
        "program=echo; declare -n name=program; name=wipefs; $program --all disk.img",
        "program=echo; declare program=wipefs; $program --all disk.img",
    ] {
        let found = detect(command);
        println!("state uncertainty: {command:?}: {found:?}");
        if !found.is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command); }
    }
    assert!(failures.is_empty(), "uncertain state was treated as known: {failures:?}");
}

#[test]
fn an_indirection_inside_a_wrapper_has_the_same_refusal() {
    let mut failures = Vec::new();
    for command in [
        "command eval '$PROGRAM --print disk.img'",
        "bash -lc '$PROGRAM --json disk.img'",
        "command bash -xec '$PROGRAM --print disk.img'",
        "builtin source unknown.sh",
        "command bash -c '$PROGRAM --json disk.img'",
        "exec bash -c '$PROGRAM --print disk.img'",
        "nice -n 5 bash -c '$PROGRAM --json disk.img'",
    ] {
        let found = detect(command);
        println!("wrapped executable: {command:?}: {found:?}");
        if !found.is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command); }
    }
    for command in ["bash -lc 'wipefs --json disk.img'", "command eval 'wipefs --json disk.img'", "exec bash -c 'sgdisk --print disk.img'", "nice -n 5 bash -c 'wipefs --json disk.img'"] {
        if detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    assert!(failures.is_empty(), "wrapper resolution failures: {failures:?}");
}

#[test]
fn a_sourced_file_is_known_only_while_its_writes_are_known() {
    let mut failures = Vec::new();
    for command in [
        "echo 'echo safe' > runner.sh; echo 'wipefs --all disk.img' >> runner.sh; source ./runner.sh",
        "echo 'echo safe' > runner.sh; cp unknown.sh runner.sh; source ./runner.sh",
        "echo 'echo safe' >> runner.sh; source ./runner.sh",
    ] {
        let found = detect(command);
        println!("written source: {command:?}: {found:?}");
        if !found.is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command); }
    }
    let command = "echo 'echo safe' > runner.sh; echo 'wipefs --json disk.img' >> runner.sh; source ./runner.sh";
    if detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    assert!(failures.is_empty(), "written source failures: {failures:?}");
}

#[test]
fn quoted_mutators_and_command_values_cannot_hide_an_executable() {
    let mut failures = Vec::new();
    for command in [
        "program=echo; r'ead' program; $program --all disk.img",
        "program=echo; builtin read program; $program --all disk.img",
        "program=echo; command printf '-v' program %s wipefs; $program --all disk.img",
        "rg --pre '$PROGRAM --print disk.img' needle file",
        "rg --pre 'wipefs --all disk.img; true' needle file",
        "git -c core.pager='$PROGRAM --json disk.img' log",
    ] {
        let found = detect(command);
        println!("indirect state or command value: {command:?}: {found:?}");
        if !found.is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command); }
    }
    for command in ["rg --pre 'wipefs --json disk.img; true' needle file", "grep '$PROGRAM; wipefs --all disk.img' file"] {
        if detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    assert!(failures.is_empty(), "indirect state or command value failures: {failures:?}");
}

#[test]
fn a_control_word_in_an_argument_is_still_data() {
    for control in ["if", "for", "while", "until", "case", "read", "trap", "readonly", "-v"] {
        let command = format!("program=echo; printf %s {control}; $program ordinary");
        assert!(!detect(&command).is_some_and(|found| found.tier == Tier::HardBlocked), "literal control word became syntax: {command}");
    }
}

#[test]
fn writer_options_and_shell_input_do_not_hide_the_output_path() {
    let mut failures = Vec::new();
    for command in [
        "cp -t /dev disk.img",
        "cat <<END; wipefs --all disk.img\nordinary\nEND",
        "/bin/bash <<'END'\nwipefs --all disk.img\nEND",
        "NOTE=ordinary bash <<'END'\nwipefs --all disk.img\nEND",
        "program=wipefs; bash() { program=echo; }; bash <<END\n$($program --all disk.img)\nEND",
        "cp --target-directory=/dev disk.img",
        "cp --target-directory /dev disk.img",
        "cp -t/dev disk.img",
        "cat <<< ordinary > /dev/loop0",
        "cat <<'END' > /dev/loop0\nordinary\nEND",
        "bash <<< 'echo ordinary' > /dev/loop0",
        "bash <<'END' > /dev/loop0\necho ordinary\nEND",
    ] {
        let found = detect(command);
        println!("writer option or input: {command:?}: {found:?}");
        if !found.is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command); }
    }
    for command in ["/bin/bash <<'END'\nwipefs --json disk.img\nEND", "NOTE=ordinary bash <<'END'\nwipefs --json disk.img\nEND", "cp -t output disk.img", "cp --target-directory=output /dev/loop0", "cat <<< ordinary > /dev/null", "cat <<'END' > output.txt\nordinary\nEND"] {
        if detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    assert!(failures.is_empty(), "writer option or input failures: {failures:?}");
}

#[test]
fn an_unknown_value_does_not_erase_later_executed_substitutions() {
    let mut failures = Vec::new();
    for command in [
        "echo \"$UNKNOWN$(wipefs --all disk.img)\"",
        "echo \"${UNKNOWN}$(sgdisk --zap-all disk.img)\"",
        "echo \"${UNKNOWN:-$(wipefs --all disk.img)}\"",
        "cat <<END\n$UNKNOWN$(wipefs --all disk.img)\nEND",
        "echo \"$UNKNOWN`wipefs --all disk.img`\"",
    ] {
        let found = detect(command);
        println!("unknown value before an executed substitution: {command:?}: {found:?}");
        if !found.is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command); }
    }
    for command in ["echo \"$UNKNOWN$(wipefs --json disk.img)\"", "echo '$UNKNOWN$(wipefs --all disk.img)'", "cat <<'END'\n$UNKNOWN$(wipefs --all disk.img)\nEND"] {
        if detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    assert!(failures.is_empty(), "later substitution failures: {failures:?}");
}

#[test]
fn parameter_removal_uses_character_boundaries_on_both_ends() {
    let mut failures = Vec::new();
    for (program, write, read) in [("wipefs", "--all", "--json"), ("sgdisk", "--zap-all", "--print")] {
        for (option, destructive) in [(write, true), (read, false)] {
            for command in [
                format!("program=aaaaaéaaaa{program}; ${{program#aaaaaéaaaa}} {option} disk.img"),
                format!("program=aaaaaéaaaa{program}; ${{program##aaaaaéaaaa}} {option} disk.img"),
                format!("program={program}aaaaéaaaaa; ${{program%aaaaéaaaaa}} {option} disk.img"),
                format!("program={program}aaaaéaaaaa; ${{program%%aaaaéaaaaa}} {option} disk.img"),
            ] {
                let blocked = detect(&command).is_some_and(|found| found.tier == Tier::HardBlocked);
                println!("multibyte parameter removal: {command:?}: {blocked}");
                if blocked != destructive { failures.push(command); }
            }
        }
    }
    assert!(failures.is_empty(), "multibyte parameter removal failures: {failures:?}");
}

#[test]
fn a_comment_does_not_change_the_program_state() {
    let mut failures = Vec::new();
    for command in [
        "program=wipefs; # ignored; program=echo\n$program --all disk.img",
        "program=sgdisk; # ignored; program=echo\n$program --zap-all disk.img",
        "cat <<END\n# $(wipefs --all disk.img)\nEND",
    ] {
        let found = detect(command);
        println!("comment before an executable: {command:?}: {found:?}");
        if !found.is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    for command in ["bash <<-END\n\twipefs --json disk.img\nEND", "cat <<'END'\n# $(wipefs --all disk.img)\nEND", "program=wipefs; # ignored; program=sgdisk\n$program --json disk.img", "echo '# wipefs --all disk.img; $PROGRAM'", "program=wipefs; printf %s '#; program=sgdisk'; $program --json disk.img"] {
        if detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    assert!(failures.is_empty(), "comment state failures: {failures:?}");
}

#[test]
fn a_child_shell_cannot_rewrite_the_parents_known_program() {
    let mut failures = Vec::new();
    for command in [
        "program=wipefs; bash -c 'program=echo'; $program --all disk.img",
        "program=wipefs; rg --pre 'program=echo' needle file; $program --all disk.img",
        "program=wipefs; git -c core.pager='program=echo' log; $program --all disk.img",
        "program=wipefs; export PAGER='program=echo'; $program --all disk.img",
        "program=wipefs; echo $(program=echo); $program --all disk.img",
        "program=wipefs; bash <<< 'program=echo'; $program --all disk.img",
        "program=wipefs; bash <<'END'\nprogram=echo\nEND\n$program --all disk.img",
        "program=wipefs; program=echo | cat; $program --all disk.img",
        "program=wipefs; program=echo & wait; $program --all disk.img",
        "program=echo; bash -c '${program:-wipefs} --all disk.img'",
        "program=echo; program=wipefs bash -c '$program --all disk.img'",
        "program=echo; env program=wipefs bash -c '$program --all disk.img'",
        "shopt -s expand_aliases\nalias runner=wipefs\nbash -c 'alias runner=echo'\nrunner --all disk.img",
        "runner() { wipefs \"$@\"; }; bash -c 'runner() { echo \"$@\"; }'; runner --all disk.img",
    ] {
        let found = detect(command);
        println!("child scope: {command:?}: {found:?}");
        if !found.is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command); }
    }
    for command in [
        "program=wipefs; bash -c 'program=sgdisk'; $program --json disk.img",
        "program=wipefs; echo $(program=sgdisk); $program --json disk.img",
        "program=wipefs; bash <<< 'program=sgdisk'; $program --json disk.img",
        "program=wipefs; bash <<'END'\nprogram=sgdisk\nEND\n$program --json disk.img",
        "program=wipefs; program=sgdisk | cat; $program --json disk.img",
        "program=wipefs; program=sgdisk & wait; $program --json disk.img",
        "program=wipefs; echo ordinary | cat; $program --json disk.img",
    ] {
        let found = detect(command);
        if found.is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    assert!(failures.is_empty(), "child scope failures: {failures:?}");
}

#[test]
fn literal_output_is_evaluated_once_and_printf_reuses_its_format() {
    let mut failures = Vec::new();
    for (option, destructive) in [("--all", true), ("--json", false)] {
        for command in [
            format!("$(printf %s wi pefs) {option} disk.img"),
            format!("$(printf '%s%s' w i p e f s) {option} disk.img"),
            format!("unset program; $(echo \"$program${{program:=wipefs}}\") {option} disk.img"),
        ] {
            let blocked = detect(&command).is_some_and(|found| found.tier == Tier::HardBlocked);
            println!("literal producer: {command:?}: {blocked}");
            if blocked != destructive { failures.push(command); }
        }
    }
    let command = "shopt -s xpg_echo; $(echo '\\x77ipefs') --all disk.img";
    if !detect(command).is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command.to_string()); }
    assert!(failures.is_empty(), "literal output failures: {failures:?}");
}

#[test]
fn aliases_and_functions_are_resolved_before_builtin_behavior() {
    let mut failures = Vec::new();
    for command in [
        "unset() { wipefs --all disk.img; }; unset program",
        "export() { wipefs --all disk.img; }; export program=echo",
        "alias() { wipefs --all disk.img; }; alias runner=echo",
        "shopt -s expand_aliases\nrunner() { echo ordinary; }\nalias runner=wipefs\nrunner --all disk.img",
        "printf() { echo wipefs; }; $(printf %s echo) --all disk.img",
        "echo() { printf %s wipefs; }; $(echo echo) --all disk.img",
        "shopt -s expand_aliases\nrunner() { wipefs --all disk.img; }\nalias runner=echo\nunalias runner\nrunner",
        "wipefs() { echo ordinary; }; unset -f wipefs; wipefs --all disk.img",
        "shopt -s expand_aliases\nalias runner=wipefs\nfalse && alias runner=echo\nrunner --all disk.img",
        "printf() { echo wipefs; }; $(printf %s echo) --json disk.img",
    ] {
        let found = detect(command);
        println!("program lookup order: {command:?}: {found:?}");
        if !found.is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command); }
    }
    for command in [
        "unset() { wipefs --json disk.img; }; unset program",
        "export() { wipefs --json disk.img; }; export program=echo",
        "shopt -s expand_aliases\nrunner() { echo ordinary; }\nalias runner=wipefs\nrunner --json disk.img",
    ] {
        if detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    assert!(failures.is_empty(), "program lookup order failures: {failures:?}");
}

#[test]
fn every_known_separator_assignment_updates_the_word_reader() {
    let mut failures = Vec::new();
    for (option, destructive) in [("--all", true), ("--json", false)] {
        for command in [
            format!("IFS=; echo ${{IFS:=_}}; program=wipefs_{option}_disk.img; $program"),
            format!("IFS=; declare -n separator=IFS; separator=_; program=wipefs_{option}_disk.img; $program"),
        ] {
            let blocked = detect(&command).is_some_and(|found| found.tier == Tier::HardBlocked);
            println!("separator assignment: {command:?}: {blocked}");
            if blocked != destructive { failures.push(command); }
        }
    }
    for command in ["IFS=_; program=wipefs_--all_disk.img; ''$program", "IFS=_; program=wipefs_--all_disk.img; '/usr/sbin/'$program", "IFS=_; program=wipefs_--all_disk.img; /usr/s_bin/$program"] {
        if !detect(command).is_some_and(|found| is_blocked_or_asks_about_the_program(&found)) { failures.push(command.to_string()); }
    }
    assert!(failures.is_empty(), "separator assignment or composition failures: {failures:?}");
}

#[test]
fn a_word_boundary_is_not_recovered_by_splitting_a_quoted_path() {
    let mut failures = Vec::new();
    for command in [
        "'/usr/lib/device tools/wipefs' --all disk.img",
        "cp disk.img '/dev/disk/by-label/backup disk'",
        "cp -t '/dev/disk/by-label/backup disk' disk.img",
        "tee '/dev/disk/by-label/backup disk' < disk.img",
    ] {
        let found = detect(command);
        println!("word boundary: {command:?}: {found:?}");
        if !found.is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    for command in ["cp '/dev/disk/by-label/backup disk' 'regular output.img'", "cp disk.img '/tmp/spare /dev/sda'", "tee '/tmp/spare /dev/sda' < disk.img", "echo '/dev/disk/by-label/backup disk'", "cp --target-directory='/tmp/spare output' /dev/sda"] {
        if detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    if detect("'/usr/lib/device tools/wipefs' --json disk.img").is_some() { failures.push("readable quoted program read control"); }
    assert!(failures.is_empty(), "word boundary failures: {failures:?}");
}

#[test]
fn a_program_expands_once_and_alias_lookup_uses_the_written_word() {
    let mut failures = Vec::new();
    for (option, destructive) in [("--all", true), ("--json", false)] {
        for command in [
            format!("unset program; $program${{program:=wipefs}} {option} disk.img"),
            format!("shopt -s expand_aliases\nalias wipefs=echo\nprogram=wipefs; $program {option} disk.img"),
            format!("shopt -s expand_aliases\nalias wipefs=echo\n'wipefs' {option} disk.img"),
            format!("shopt -s expand_aliases\nalias wipefs=echo\nwi'pe'fs {option} disk.img"),
            format!("shopt -s expand_aliases\nalias wipefs=echo\n\\wipefs {option} disk.img"),
        ] {
            let blocked = detect(&command).is_some_and(|found| found.tier == Tier::HardBlocked);
            println!("written or expanded executable: {command:?}: {blocked}");
            if blocked != destructive { failures.push(command); }
        }
    }
    for command in ["shopt -s expand_aliases\nalias wipefs=echo\nwipefs --all disk.img", "wipefs() { echo ordinary; }; program=wipefs; $program --all disk.img"] {
        if !detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command.to_string()); }
    }
    assert!(failures.is_empty(), "written or expanded executable failures: {failures:?}");
}

#[test]
fn an_unreadable_program_is_asked_and_a_readable_disk_write_is_blocked() {
    use resolute::sandbox::catastrophic::{resolve, Outcome};
    use resolute::sandbox::rebel::Rebel;
    let commands = [
        "source .venv/bin/activate && pytest",
        "\"$EDITOR\" notes.md",
        "$(which python3) -V",
        "${u:-dd} if=/dev/zero of=/dev/sda",
        "$PROGRAM --all disk.img",
        "$(cat program.txt) --zap-all disk.img",
    ];
    let mut failures = Vec::new();
    for active in [false, true] {
        let mut rebel = Rebel::new();
        if active { rebel.activate("REBEL").unwrap(); }
        for command in commands {
            let found = detect(command).expect("an unreadable executable must ask");
            println!("unreadable policy: active={active} {command:?}: {found:?}");
            if found.tier != Tier::ForcePrompt { failures.push(format!("wrong tier: {command}")); }
            let destructive = command.contains("of=/dev/sda");
            assert_eq!(found.pattern, if destructive { "Unreadable destructive command" } else { "Unreadable program" }, "{command}");
            match (resolve(command, &rebel), active && !destructive) {
                (Outcome::PromptWithTypeBack { type_back, .. }, false) => assert_eq!(type_back, command),
                (Outcome::BypassedByRebel { .. }, true) => {}
                (other, _) => failures.push(format!("unexpected classification (Rebel={active}): {command}: {other:?}")),
            }
        }
        for command in ["wipefs --all disk.img", "sgdisk --zap-all disk.img", "program=wipefs; $program --all disk.img"] {
            assert_eq!(detect(command).map(|found| found.tier), Some(Tier::HardBlocked), "{command}");
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn is_blocked_or_asks_about_the_program(found: &resolute::sandbox::catastrophic::Match) -> bool {
    found.tier == Tier::HardBlocked || (found.tier == Tier::ForcePrompt && matches!(found.pattern, "Unreadable program" | "Unreadable destructive command"))
}

#[test]
fn a_changed_binding_does_not_invent_a_known_destructive_program() {
    use resolute::sandbox::catastrophic::{resolve, Outcome};
    use resolute::sandbox::rebel::Rebel;
    let commands = [
        "program=poweroff; read program; $program",
        "false && program=poweroff; $program",
        "program=wipefs; read program; $program --all disk.img",
        "program=poweroff; printf -v program %s echo; $program",
    ];
    let mut failures = Vec::new();
    for active in [false, true] {
        let mut rebel = Rebel::new();
        if active { rebel.activate("REBEL").unwrap(); }
        for command in commands {
            let found = detect(command);
            println!("uncertain binding: active={active} {command:?}: {found:?}");
            let destructive = command.contains("wipefs");
            if !found.is_some_and(|found| found.tier == Tier::ForcePrompt && found.pattern == if destructive { "Unreadable destructive command" } else { "Unreadable program" }) { failures.push(command); }
            let asked = matches!(resolve(command, &rebel), Outcome::PromptWithTypeBack { .. });
            if asked != (!active || destructive) { failures.push(command); }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

fn asked_as_unreadable(found: &Option<resolute::sandbox::catastrophic::Match>) -> bool {
    found.as_ref().is_some_and(|found| found.tier == Tier::ForcePrompt && matches!(found.pattern, "Unreadable program" | "Unreadable destructive command"))
}

#[test]
fn a_readable_program_path_keeps_its_fields_through_expansion() {
    let mut failures = Vec::new();
    for (program, write, read) in [("wipefs", "--all", "--json"), ("sgdisk", "--zap-all", "--print")] {
        for (option, destructive) in [(write,true),(read,false)] {
            for (command, substituted) in [
                (format!("'/usr/lib/device tools/{program}' {option} disk.img"), false),
                (format!("program='/usr/lib/device tools/{program}'; \"$program\" {option} disk.img"), false),
                (format!("command '/usr/lib/device tools/{program}' {option} disk.img"), false),
                (format!("\"$(printf %s '/usr/lib/device tools/{program}')\" {option} disk.img"), true),
                (format!("$(printf %s '/usr/lib/device\u{a0}tools/{program}') {option} disk.img"), true),
            ] {
                let found = detect(&command);
                println!("readable program path: {command:?}: {found:?}");
                let correct = if destructive { found.as_ref().map(|found| found.tier) == Some(Tier::HardBlocked) } else if substituted { asked_as_unreadable(&found) } else { found.is_none() };
                if !correct { failures.push(command); }
            }
        }
        for command in [
            format!("$(printf %s '/usr/lib/device\u{a0}tools/echo') '{program} {write} disk.img'"),
            format!("$(printf %s 'echo /usr/lib/device tools/{program}') {write} disk.img"),
        ] {
            let found = detect(&command);
            println!("field boundary data control: {command:?}: {found:?}");
            if !asked_as_unreadable(&found) { failures.push(command); }
        }

    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn a_compound_assignment_updates_the_program_or_keeps_it_unreadable() {
    let mut failures = Vec::new();
    for (base, tail, program, write, read) in [("wi","pefs","wipefs","--all","--json"),("sg","disk","sgdisk","--zap-all","--print")] {
        for (option, destructive) in [(write,true),(read,false)] {
            for command in [
                format!("program={base}; program+={tail}; $program {option} disk.img"),
                format!("program={base}; suffix={tail}; program+=\"$suffix\"; \"$program\" {option} disk.img"),
                format!("program={base}; declare -n name=program; name+={tail}; $program {option} disk.img"),
                format!("unset program; program+={program}; $program {option} disk.img"),
            ] {
                let found = detect(&command);
                println!("compound assignment: {command:?}: {found:?}");
                let correct = if destructive { found.as_ref().map(|found| found.tier) == Some(Tier::HardBlocked) } else { asked_as_unreadable(&found) };
                if !correct { failures.push(command); }
            }
        }
    }
    for command in ["PROGRAM+=wipefs; $PROGRAM --all disk.img", "unset program; program+=(wipefs); $program --all disk.img", "program=echo; declare -n name=program; declare -n name+=suffix; $program --all disk.img"] {
        let found=detect(command);
        println!("unreadable compound assignment: {command:?}: {found:?}");
        if !found.is_some_and(|found|found.tier==Tier::ForcePrompt && matches!(found.pattern, "Unreadable program" | "Unreadable destructive command")) { failures.push(command.to_string()); }
    }
    let command="PAGER=sys; export PAGER+='temctl poweroff'; man ls";
    if !detect(command).is_some_and(|found|found.tier==Tier::HardBlocked) { failures.push(command.to_string()); }
    if detect("program=echo; echo program+=wipefs; $program --all disk.img").is_some() { failures.push("program=echo; echo program+=wipefs; $program --all disk.img".to_string()); }
    let built_pager = "PAGER=printf; export PAGER+=' %s ordinary'; man ls";
    let found = detect(built_pager);
    println!("compound pager: {built_pager:?}: {found:?}");
    if !found.as_ref().is_some_and(|found| found.tier == Tier::ForcePrompt) { failures.push(built_pager.to_string()); }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn changing_shell_bindings_never_leaves_a_safe_stale_program() {
    let mut failures = Vec::new();
    for command in ["set -- echo wipefs; shift; $@ --all disk.img", "_=echo; echo wipefs; $_ --all disk.img", "program=echo; declare -n name='program[0]'; name=wipefs; $program --all disk.img", "program=echo; target=program; declare -n name=\"$target\"; name=wipefs; $program --all disk.img", "program=wipefs; enable -n unset; unset program; ${program:-echo} --all disk.img", "program=echo; printf -vprogram %s wipefs; $program --all disk.img"] {
        let found = detect(command);
        println!("binding state: {command:?}: {found:?}");
        if !found.is_some() { failures.push(command); }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn an_unreadable_redirect_does_not_make_a_known_program_unreadable() {
    let mut failures = Vec::new();
    for prefix in ["", "command ", "builtin ", "env "] {
        for redirect in [">", ">>", ">|", "3<>", "3>", ">&"] {
            for target in ["$OUT", "\"${OUT}\"", "$(cat destination)"] {
                let command = format!("{prefix}echo hello {redirect}{target}");
                let found = detect(&command);
                println!("unknown redirect: {command:?}: {found:?}");
                if found.is_some() { failures.push(command); }
            }
        }
    }
    for command in ["> $OUT echo hello", "3>$OUT echo hello", "VALUE=ok > $OUT echo hello"] {
        if detect(command).is_some() { failures.push(command.to_string()); }
    }
    for command in ["echo hello > /tmp/out.txt", "echo hello >> notes.txt", "echo hello 2>&1", "echo hello >/dev/null 2>&1"] {
        if detect(command).is_some() { failures.push(command.to_string()); }
    }
    for command in ["> $OUT $PROGRAM --all disk.img", "3>$OUT $PROGRAM --all disk.img", "VALUE=ok > $OUT $PROGRAM --all disk.img", "$PROGRAM > $OUT", "$(cat program) > $OUT", "echo 'wipefs --all disk.img' > body; echo hello > $OUT; source body"] {
        if !detect(command).is_some_and(|found| found.tier == Tier::ForcePrompt && matches!(found.pattern, "Unreadable program" | "Unreadable destructive command")) { failures.push(command.to_string()); }
    }
    for command in ["echo hello > /dev/loop7", "command echo hello > /dev/loop7", "echo hello > $(wipefs --all disk.img)", "program=wipefs; $program --all disk.img > $OUT"] {
        if !detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command.to_string()); }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn readable_background_and_loop_commands_do_not_ask_about_the_program() {
    let mut failures = Vec::new();
    for command in [
        "setsid sh -c 'touch detached; exec sleep 4245' </dev/null >/dev/null 2>&1 & while [ ! -e detached ]; do sleep 0.01; done; echo ready",
        "setsid sh -c 'touch detached; exec sleep 4245'",
        "sh -c 'touch detached; exec sleep 4245'",
        "exec sleep 4245",
        "sleep 4245 & echo ready",
        "while [ ! -e detached ]; do sleep 0.01; done; echo ready",
        "while test ! -e detached; do sleep 0.01; done; echo ready",
        "echo while done",
        "[ ! -e detached ]",
        "test ! -e detached",
    ] {
        let found = detect(command);
        println!("readable background/loop: {command:?}: {found:?}");
        if found.is_some() { failures.push(command); }
    }
    for command in ["while [ ! -e detached ]; do wipefs --all disk.img; done", "setsid sh -c 'wipefs --all disk.img'", "while test -e detached; do echo x > /dev/loop7; done"] {
        if !detect(command).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(command); }
    }
    for command in ["while [ ! -e detached ]; do $PROGRAM --all disk.img; done", "program=echo; while test -e detached; do read program; done; $program --all disk.img", "setsid sh -c '$PROGRAM --all disk.img'", "setsid $PROGRAM --all disk.img"] {
        if !detect(command).is_some_and(|found| found.tier == Tier::ForcePrompt && matches!(found.pattern, "Unreadable program" | "Unreadable destructive command")) { failures.push(command); }
    }
    for command in ["alias runner='wipefs --all disk.img'; while test -e detached; do alias runner=echo; done; runner", "echo 'wipefs --all disk.img' > body; while test -e detached; do echo echo > body; done; source body"] {
        if !detect(command).is_some_and(|found| found.tier == Tier::HardBlocked || (found.tier == Tier::ForcePrompt && matches!(found.pattern, "Unreadable program" | "Unreadable destructive command"))) { failures.push(command); }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn an_assignment_that_may_not_run_is_asked_about_and_one_that_always_runs_is_judged_as_bound() {
    let uses = [("P=poweroff", "$P"), ("X=/", "rm -rf $X"), ("D=/dev/sda", "dd if=/dev/zero of=$D"), ("W=wipefs", "$W --all disk.img")];
    let mut rows: Vec<(String, &str)> = Vec::new();
    let mut failures = Vec::new();
    for (assignment, used) in uses {
        let bare = format!("{assignment}; {used}");
        if !detect(&bare).is_some_and(|found| found.tier == Tier::HardBlocked) { failures.push(format!("the control failed: the bare twin `{bare}` is not hard blocked: {:?}", detect(&bare))); }
        for (shape, expected) in [
            ("false && {a}; {u}", "asked"),
            ("test -e f && {a}; {u}", "asked"),
            ("true && true && {a}; {u}", "asked"),
            ("false || {a}; {u}", "asked"),
            ("false && {{ {a}; }}; {u}", "asked"),
            ("false && {{ true; {a}; }}; {u}", "asked"),
            ("if false; then {a}; fi; {u}", "asked"),
            ("if test -e f; then true; {a}; fi; {u}", "asked"),
            ("if false; then true; else {a}; fi; {u}", "asked"),
            ("while false; do {a}; done; {u}", "asked"),
            ("until true; do {a}; done; {u}", "asked"),
            ("for f in; do {a}; done; {u}", "asked"),
            ("case z in a) {a};; esac; {u}", "asked"),
            ("false &&\n{{ true; {a}; }}; {u}", "asked"),
            ("false && ! {{ true; {a}; }}; {u}", "asked"),
            ("false &&\n! {{ true; {a}; }}; {u}", "asked"),
            ("if true; then {a}; fi; {u}", "asked"),
            ("false && {{ >/dev/null {a}; }}; {u}", "asked"),
            ("false && {{ 2>/dev/null {a}; }}; {u}", "asked"),
            ("{a} && {u}", "refused"),
            ("{a} && true && {u}", "refused"),
            ("{a}; {u}", "refused"),
            ("{{ {a}; }}; {u}", "refused"),
            ("{{ {a}; }} && {u}", "refused"),
            ("if false; then true; fi; {a}; {u}", "refused"),
            ("echo '&&'; {a}; {u}", "refused"),
            ("false && true; {a}; {u}", "refused"),
        ] {
            let command = shape.replace("{a}", assignment).replace("{u}", used).replace("{{", "{").replace("}}", "}");
            let found = detect(&command);
            let read = match &found {
                Some(found) if found.tier == Tier::HardBlocked && found.pattern == "Command discovery limit" => "limit",
                Some(found) if found.tier == Tier::HardBlocked => "refused",
                Some(found) if found.tier == Tier::ForcePrompt && matches!(found.pattern, "Unreadable program" | "Unreadable destructive command") => "asked",
                Some(_) => "other",
                None => "quiet",
            };
            println!("{read:>7} (expected {expected}): {command:?} {found:?}");
            if read != expected && !(expected == "asked" && read == "limit") { failures.push(format!("`{command}` read {read}, expected {expected}: {found:?}")); }
            rows.push((command, read));
        }
    }
    for command in ["git pull && { make install DESTDIR=$PWD/pkg; }", "make && { make install DESTDIR=$PWD/pkg PREFIX=/usr; }", "test -e f && { cmake -DCMAKE_BUILD_TYPE=Release -S . -B $PWD/build; }", "make && { CC=gcc make install DESTDIR=$PWD/pkg; }", "git pull && { CFLAGS=-O2 CC=gcc make -C $PWD/src; }", "make && { >/dev/null CC=gcc make -C $PWD/src; }", "cargo test || { status=$?; echo failed; exit $status; }", "cargo test || { status=$?; exit $status; }"] {
        let found = detect(command);
        println!("  quiet (expected quiet): {command:?} {found:?}");
        if found.is_some() { failures.push(format!("`{command}` is a plain group after `&&` whose NAME=value words are arguments, yet it was asked or refused: {found:?}")); }
        rows.push((command.to_string(), if found.is_none() { "quiet" } else { "asked" }));
    }
    println!("measured {} generated rows over four destructive uses and eight plain groups", rows.len());
    assert!(failures.is_empty(), "{failures:#?}");
}
