use resolute::sandbox::redaction::Redactor;
use resolute::security::egress::Allowlist;
use resolute::security::injection::{BashRefusal, check_bash_in};

fn policies() -> [Allowlist; 3] {
    [Allowlist::parse(&["example.com:443".into()]).unwrap(), Allowlist::from_unreadable_configuration(), Allowlist::from_handover("unconfigured").unwrap()]
}

#[test]
fn valued_parallel_options_leave_missing_programs_for_review() {
    let mut wrong = Vec::new();
    for policy in policies() {
        for command in [
            "cat commands | parallel --sshdelay 1",
            "cat commands | parallel --limit local",
            "cat commands | parallel --termseq local",
            "parallel --sshdelay 1 ::: commands",
            "parallel --limit local :::: commands",
            "parallel --sshdelay 1 :::+ commands",
            "parallel --termseq local ::::+ commands",
            "parallel :::+ commands",
            "parallel ::::+ commands",
            "parallel --termseq local --",
            "parallel --sshdelay=1",
            "parallel --basefile local",
            "parallel --bf local",
            "parallel --ssh-delay 1",
            "parallel --term-seq local",
            "parallel --memsuspend 1G",
            "parallel --block-timeout 1",
            "parallel --total-jobs 1",
            "parallel --halt-on-error soon,fail=1",
            "parallel --return local",
            "parallel --tag-string local",
        ] {
            let expected = if policy.configuration_is_unreadable() { Some(BashRefusal::UnreadableConfiguration) } else if policy.is_configured() { Some(BashRefusal::Unreadable) } else { None };
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("missing configured={} unreadable={} {command:?}: {found:?}, expected={expected:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found != expected { wrong.push((command, found, expected)); }
        }
    }
    assert!(wrong.is_empty(), "valued option hid the supplied program: {wrong:#?}");
}

#[test]
fn fixed_programs_and_exact_parallel_switches_remain_quiet() {
    let mut wrong = Vec::new();
    for policy in policies() {
        for command in [
            r#"parallel --basefile="$FILE" echo"#,
            "parallel --ssh-delay 1 gzip ::::+ local",
            "parallel --sshdelay 1 gzip ::: local",
            "parallel --termseq local gzip ::: local",
            "parallel --basefile local gzip ::: local",
            "parallel --bf local gzip ::: local",
            "parallel --citation",
            "parallel --number-of-cpus",
            "parallel --help",
            r#"parallel --basefile "$FILE" echo"#,
            r#"parallel --ssh-delay "$DELAY" echo"#,
            "printf local | xargs --newswitch echo",
        ] {
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("control configured={} unreadable={} {command:?}: {found:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found.is_some() { wrong.push((command, found)); }
        }
    }
    assert!(wrong.is_empty(), "ordinary program or exact switch was reviewed: {wrong:#?}");
}

#[test]
fn command_valued_parallel_limits_keep_opaque_dispatchers_for_review() {
    for policy in policies() {
        for command in ["parallel --limit local echo local", "parallel --limit curl echo", "parallel --limit=curl echo", r#"parallel --limit "$LIMIT" echo"#] {
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("limit configured={} unreadable={} {command:?}: {found:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if policy.configuration_is_unreadable() { assert_eq!(found, Some(BashRefusal::UnreadableConfiguration)); }
            else if policy.is_configured() { assert!(found.is_some()); }
            else { assert_eq!(found, None); }
        }
    }
}

#[test]
fn expanded_data_values_keep_hidden_code_for_review() {
    for policy in policies() {
        for command in [r#"parallel --ssh-delay "$(local)" echo"#, r#"parallel --term-seq "`local`" echo"#] {
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            let expected = if policy.configuration_is_unreadable() { Some(BashRefusal::UnreadableConfiguration) } else if policy.is_configured() { Some(BashRefusal::CodeOutOfSight) } else { None };
            eprintln!("expanded data configured={} unreadable={} {command:?}: {found:?}, expected={expected:?}", policy.is_configured(), policy.configuration_is_unreadable());
            assert_eq!(found, expected, "expanded option data code changed posture: {command}");
        }
        for command in [r#"parallel --basefile '$(local)' echo"#, r#"parallel --basefile '`local`' echo"#] {
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("literal data configured={} unreadable={} {command:?}: {found:?}", policy.is_configured(), policy.configuration_is_unreadable());
            assert_eq!(found, None, "literal option data became code: {command}");
        }
    }
}

#[test]
fn unquoted_parallel_option_values_cannot_split_into_programs() {
    let mut wrong = Vec::new();
    for policy in policies() {
        for command in ["parallel --tagstring $X echo", "parallel --ssh-delay $D echo", "parallel --wd * echo", "parallel --tagstring=$X echo", "parallel --ssh-delay=$D echo", "parallel --wd=* echo"] {
            let expected = if policy.configuration_is_unreadable() { Some(BashRefusal::UnreadableConfiguration) } else if policy.is_configured() { Some(BashRefusal::CodeOutOfSight) } else { None };
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("split value configured={} unreadable={} {command:?}: {found:?}, expected={expected:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found != expected { wrong.push((command, found, expected)); }
        }
    }
    assert!(wrong.is_empty(), "an unquoted option value hid the program: {wrong:#?}");
}

#[test]
fn parallel_argument_file_and_host_aliases_keep_program_boundaries() {
    let mut wrong = Vec::new();
    for policy in policies() {
        for command in [
            "cat commands | parallel --argfile local",
            "parallel --argfile=local",
            "parallel --sshlogin :",
            "parallel --linkinputsource 1",
            "parallel --xapplyinputsource 1",
            "parallel --d local",
            "parallel --maxlines 1",
            "parallel --maxlines=1",
            "parallel --argfile local env {}",
        ] {
            let expected = if policy.configuration_is_unreadable() { Some(BashRefusal::UnreadableConfiguration) } else if policy.is_configured() { Some(BashRefusal::Unreadable) } else { None };
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("source alias configured={} unreadable={} {command:?}: {found:?}, expected={expected:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found != expected { wrong.push((command, found, expected)); }
        }
        for command in [r#"parallel --sshlogin "$HOST" echo"#, "parallel --sshlogin remote echo"] {
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("remote endpoint configured={} unreadable={} {command:?}: {found:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if policy.configuration_is_unreadable() { assert_eq!(found, Some(BashRefusal::UnreadableConfiguration)); }
            else if policy.is_configured() { assert!(found.is_some()); }
            else { assert_eq!(found, None); }
        }
        for command in ["parallel --argfile /dev/null env {} echo local", "parallel --argfile=/dev/null env {} echo local", "parallel --sshlogin : echo", "parallel --maxlines=1 echo"] {
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("source control configured={} unreadable={} {command:?}: {found:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found.is_some() { wrong.push((command, found, None)); }
        }
    }
    assert!(wrong.is_empty(), "parallel input aliases changed program roles: {wrong:#?}");
}

#[test]
fn opaque_parallel_execution_options_require_review_without_decoding() {
    let mut wrong = Vec::new();
    for policy in policies() {
        for name in [
            "arg-sep", "argsep", "arg-file-sep", "argfilesep", "ssh", "compress-program", "compressprogram", "use-compress-program", "usecompressprogram",
            "decompress-program", "decompressprogram", "use-decompress-program", "usedecompressprogram", "filter", "rpl", "parens", "combineexec", "combine-exec", "combineexecutable", "combine-executable", "profile",
            "er", "extensionreplace", "bnr", "basenamereplace", "dnr", "dirnamereplace", "bner", "basenameextensionreplace", "seqreplace", "slotreplace", "milestone", "ms", "shard", "bin", "group-by", "groupby", "template", "tmpl",
            "sql-master", "sqlmaster", "sql-worker", "sqlworker", "sql-and-worker", "sqlandworker",
        ] {
            for command in [format!("parallel --{name} local echo"), format!("parallel --{name}=local echo")] {
                let expected = if policy.configuration_is_unreadable() { Some(BashRefusal::UnreadableConfiguration) } else if policy.is_configured() { Some(BashRefusal::Unreadable) } else { None };
                let found = check_bash_in(&command, &Redactor::new(), &policy, None);
                eprintln!("opaque configured={} unreadable={} {command:?}: {found:?}, expected={expected:?}", policy.is_configured(), policy.configuration_is_unreadable());
                if found != expected { wrong.push((command, found, expected)); }
            }
        }
        for command in ["parallel -J local echo", "parallel -Jlocal echo", "parallel -vJ local echo", "parallel -vJlocal echo"] {
            let expected = if policy.configuration_is_unreadable() { Some(BashRefusal::UnreadableConfiguration) } else if policy.is_configured() { Some(BashRefusal::Unreadable) } else { None };
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("profile configured={} unreadable={} {command:?}: {found:?}, expected={expected:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found != expected { wrong.push((command.to_string(), found, expected)); }
        }
        for command in ["parallel -aFILEJ echo", "parallel -jJ echo"] {
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("profile data configured={} unreadable={} {command:?}: {found:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found.is_some() { wrong.push((command.to_string(), found, None)); }
        }
    }
    assert!(wrong.is_empty(), "opaque execution settings changed review posture: {wrong:#?}");
}

#[test]
fn parallel_remote_endpoints_require_review_in_each_option_form() {
    let mut wrong = Vec::new();
    for policy in policies() {
        for command in ["parallel -S remote echo", "parallel -Sremote echo", "parallel -vSremote echo", "parallel --slf hosts echo", "parallel --slf=hosts echo", "parallel --sshloginfile hosts echo", "parallel --sshloginfile=hosts echo"] {
            let expected = if policy.configuration_is_unreadable() { Some(BashRefusal::UnreadableConfiguration) } else if policy.is_configured() { Some(BashRefusal::Unreadable) } else { None };
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("remote option configured={} unreadable={} {command:?}: {found:?}, expected={expected:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found != expected { wrong.push((command, found, expected)); }
        }
        for command in ["parallel -S : echo", "parallel -S: echo", "parallel -vS: echo", "parallel -jS echo", "parallel --sshlogin : echo"] {
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("remote control configured={} unreadable={} {command:?}: {found:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found.is_some() { wrong.push((command, found, None)); }
        }
    }
    assert!(wrong.is_empty(), "parallel remote option roles changed: {wrong:#?}");
}

#[test]
fn string_valued_parallel_options_cannot_split_into_programs() {
    let mut wrong = Vec::new();
    for policy in policies() {
        for command in ["parallel --joblog $L echo", "parallel --joblog=$L echo", "parallel --results $R echo", "parallel --results=$R echo", "parallel --tmpdir $T echo", "parallel --colsep=$C echo"] {
            let expected = if policy.configuration_is_unreadable() { Some(BashRefusal::UnreadableConfiguration) } else if policy.is_configured() { Some(BashRefusal::CodeOutOfSight) } else { None };
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("string value configured={} unreadable={} {command:?}: {found:?}, expected={expected:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found != expected { wrong.push((command, found, expected)); }
        }
        for command in ["parallel --jobs $N echo", "parallel --joblog run.log echo", "parallel --results=out echo", "parallel --max-args $N echo"] {
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("string value control configured={} unreadable={} {command:?}: {found:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found.is_some() { wrong.push((command, found, None)); }
        }
    }
    assert!(wrong.is_empty(), "a string-valued parallel option hid the program: {wrong:#?}");
}

#[test]
fn options_supplied_through_the_parallel_variable_require_review() {
    let mut wrong = Vec::new();
    for policy in policies() {
        for command in ["PARALLEL='-S user@remote.example' parallel echo hi ::: x", "env PARALLEL=-Sremote parallel echo ::: x", "export PARALLEL=-Sremote; parallel echo ::: x", "PARALLEL_HOME=cfg parallel echo ::: x", "env PARALLEL_HOME=cfg parallel echo ::: x", "export PARALLEL_HOME=cfg; parallel echo ::: x"] {
            let expected = if policy.configuration_is_unreadable() { Some(BashRefusal::UnreadableConfiguration) } else if policy.is_configured() { Some(BashRefusal::Unreadable) } else { None };
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("parallel variable configured={} unreadable={} {command:?}: {found:?}, expected={expected:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found != expected { wrong.push((command, found, expected)); }
        }
        for command in ["parallel echo ::: x", "PARALLELISM=4 parallel echo ::: x", "PARALLEL_HOMES=cfg parallel echo ::: x"] {
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("parallel variable control configured={} unreadable={} {command:?}: {found:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found.is_some() { wrong.push((command, found, None)); }
        }
    }
    assert!(wrong.is_empty(), "options supplied through the PARALLEL variable were not reviewed: {wrong:#?}");
}

#[test]
fn string_valued_xargs_options_cannot_split_into_programs() {
    let mut wrong = Vec::new();
    for policy in policies() {
        for command in ["xargs --delimiter=$D echo", "xargs --delimiter $D echo", "xargs -d$D echo", "xargs -d $D echo", "xargs --eof=$E echo", "xargs -E $E echo", "xargs --process-slot-var=$V echo", concat!("xargs -", 'I', " $R echo")] {
            let expected = if policy.configuration_is_unreadable() { Some(BashRefusal::UnreadableConfiguration) } else if policy.is_configured() { Some(BashRefusal::CodeOutOfSight) } else { None };
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("xargs string value configured={} unreadable={} {command:?}: {found:?}, expected={expected:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found != expected { wrong.push((command, found, expected)); }
        }
        for command in ["xargs -d '\\n' echo", "xargs --delimiter=, echo", "xargs -I{} echo {}", "xargs --max-args=$N echo", "xargs -P $N gzip", "xargs -n1 echo", r#"xargs -d "$D" echo"#, r#"xargs -d $'\n' echo"#, r#"xargs --delimiter=$'\t' echo"#] {
            let found = check_bash_in(command, &Redactor::new(), &policy, None);
            eprintln!("xargs string value control configured={} unreadable={} {command:?}: {found:?}", policy.is_configured(), policy.configuration_is_unreadable());
            if found.is_some() { wrong.push((command, found, None)); }
        }
    }
    assert!(wrong.is_empty(), "a string-valued xargs option hid the program: {wrong:#?}");
}

#[test]
fn unknown_parallel_switches_require_review() {
    for policy in policies() {
        for command in ["parallel --newswitch gzip", "parallel --newswitch gzip ::: local", "parallel --newswitch echo local", "parallel --newswitch gzip :::+ local", "parallel --newswitch gzip", "parallel --newswitch gzip"] {
            let expected = if policy.configuration_is_unreadable() { Some(BashRefusal::UnreadableConfiguration) } else if policy.is_configured() { Some(BashRefusal::Unreadable) } else { None };
            assert_eq!(check_bash_in(command, &Redactor::new(), &policy, None), expected, "unknown parallel option changed review posture: {command}");
        }
    }
}
