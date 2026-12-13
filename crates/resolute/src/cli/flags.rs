pub struct Route {
    pub words: &'static [&'static str],
    pub switches: &'static [&'static str],
    pub values: &'static [&'static str],
}

pub static ROUTES: &[Route] = &[
    Route { words: &["mcp", "server", "token", "generate"], switches: &[], values: &["--trust", "--tools", "--projects", "--relay-source"] },
    Route { words: &["agent", "access", "grant"], switches: &["--home-devices", "--shared-memory"], values: &["--projects", "--can-message"] },
    Route { words: &["agent", "access", "revoke"], switches: &["--home-devices", "--shared-memory"], values: &["--projects", "--can-message"] },
    Route { words: &["agent", "budget", "override"], switches: &[], values: &["--amount"] },
    Route { words: &["agent", "memory", "clear"], switches: &["--yes"], values: &[] },
    Route { words: &["memory", "clear"], switches: &["--yes"], values: &[] },
    Route { words: &["memory", "list"], switches: &["--shared"], values: &[] },
    Route { words: &["memory", "show"], switches: &["--shared"], values: &[] },
    Route { words: &["memory", "remove"], switches: &["--shared"], values: &[] },
    Route { words: &["agent", "messages"], switches: &["--clear", "--yes"], values: &[] },
    Route { words: &["sessions", "clean"], switches: &["--dry-run"], values: &["--older-than", "--state", "--cascade"] },
    Route { words: &["skills", "install"], switches: &["--allow-unverified", "--project"], values: &[] },
    Route { words: &["skills", "pin"], switches: &["--project"], values: &[] },
    Route { words: &["skills", "unpin"], switches: &["--project"], values: &[] },
    Route { words: &["agent", "install"], switches: &["--allow-unverified"], values: &[] },
    Route { words: &["agent", "uninstall"], switches: &["--remove-folder"], values: &[] },
    Route { words: &["plugins", "install"], switches: &["--confined", "--unconfined"], values: &[] },
    Route { words: &["session", "approve"], switches: &[], values: &["--call"] },
    Route { words: &["session", "resume"], switches: &["--this-folder"], values: &[] },
    Route { words: &["grants", "revoke"], switches: &[], values: &["--session"] },
    Route { words: &["grants", "list"], switches: &[], values: &["--session"] },
    Route { words: &["config", "show"], switches: &["--secrets"], values: &[] },
    Route { words: &["automations", "runs"], switches: &[], values: &["--limit"] },
    Route { words: &["canary", "list"], switches: &["--all"], values: &[] },
    Route { words: &["canary", "clean"], switches: &["--orphaned", "--yes"], values: &[] },
    Route { words: &["canary", "seen"], switches: &[], values: &["--through"] },
    Route { words: &["update"], switches: &["--yes"], values: &[] },
    Route { words: &["devices"], switches: &["--all"], values: &["--level", "--agent"] },
    Route { words: &["prompt", "new"], switches: &[], values: &["--category", "--body"] },
    Route { words: &["prompt", "edit"], switches: &[], values: &["--name", "--body"] },
    Route { words: &["agent", "wake"], switches: &[], values: &["--from", "--about"] },
    Route { words: &["team", "tasks"], switches: &["--active", "--completed"], values: &["--agent"] },
    Route { words: &["task", "list"], switches: &["--expired"], values: &["--since", "--limit"] },
    Route { words: &["task", "assign"], switches: &[], values: &["--from", "--priority", "--deadline"] },
    Route { words: &["mcp", "reconnect"], switches: &[], values: &["--session"] },
    Route { words: &["mcp", "add"], switches: &[], values: &["--transport", "--command", "--url", "--socket-path", "--trust", "--args"] },
    Route { words: &["run"], switches: &["--detach", "--no-setup", "--answers-on-stdin"], values: &["--model", "--mode", "--skill", "--yes-fs-read", "--max-turns", "--timeout", "--agent"] },
    Route { words: &["resume"], switches: &["--detach", "--no-setup", "--answers-on-stdin"], values: &["--model", "--mode", "--skill", "--yes-fs-read", "--max-turns", "--timeout", "--agent"] },
    Route { words: &["list"], switches: &[], values: &["--type"] },
    Route { words: &["remove"], switches: &[], values: &["--type"] },
    Route { words: &["search"], switches: &[], values: &["--type"] },
    Route { words: &["install"], switches: &["--allow-unverified", "--confined", "--unconfined"], values: &[] },
    Route { words: &["package"], switches: &["--check"], values: &[] },
    Route { words: &["log"], switches: &["--raw", "--relay", "--context"], values: &["--tail", "--from", "--to"] },
    Route { words: &["attach"], switches: &["--answers-on-stdin"], values: &[] },
    Route { words: &["setup"], switches: &["--answers-on-stdin"], values: &[] },
    Route { words: &["kill"], switches: &["--force"], values: &["--reason"] },
    Route { words: &["undo"], switches: &["--cascade", "--force"], values: &["--session"] },
    Route { words: &["doctor"], switches: &["--fix", "--landlock"], values: &[] },
    Route { words: &["version"], switches: &["--verify", "--build-info"], values: &[] },
    Route { words: &["usage"], switches: &["--all", "--by-model", "--balance", "--project"], values: &["--category"] },
    Route { words: &["backup", "restore"], switches: &[], values: &["--into", "--folder"] },
    Route { words: &["export"], switches: &["--with-secrets"], values: &[] },
    Route { words: &["import"], switches: &["--force"], values: &["--into"] },
    Route { words: &["hooks"], switches: &["--all"], values: &[] },
    Route { words: &["audit"], switches: &["--redaction"], values: &[] },
    Route { words: &["scoreboard"], switches: &["--stale", "--all"], values: &["--limit"] },
    Route { words: &["project", "delete"], switches: &[], values: &["--name"] },
    Route { words: &["project", "remove"], switches: &[], values: &["--id"] },
    Route { words: &["project", "accept"], switches: &[], values: &["--folder", "--identity"] },
    Route { words: &["project", "share"], switches: &["--with-history"], values: &[] },
    Route { words: &["project", "list"], switches: &["--notes-read"], values: &[] },
];

pub static SESSIONS_WITHOUT_A_SUBCOMMAND: Route = Route {
    words: &["sessions"],
    switches: &["--all"],
    values: &["--agent", "--limit"],
};

fn leading_words(args: &[&str]) -> usize {
    args.iter().take_while(|word| !word.starts_with('-')).count()
}

pub(super) fn route_for(args: &[&str]) -> Option<&'static Route> {
    let named = leading_words(args);
    ROUTES
        .iter()
        .filter(|route| route.words.len() <= named && args[..route.words.len()] == *route.words)
        .max_by_key(|route| route.words.len())
}

fn accepted(args: &[&str]) -> (&'static [&'static str], &'static [&'static str]) {
    if args.first() == Some(&"models") {
        let sub = args.get(1).copied().unwrap_or("");
        return (&[], super::models::accepted_flags(sub));
    }
    if args.first() == Some(&"sessions") && leading_words(args) == 1 {
        let route = &SESSIONS_WITHOUT_A_SUBCOMMAND;
        return (route.switches, route.values);
    }
    match route_for(args) {
        Some(route) => (route.switches, route.values),
        None => (&[], &[]),
    }
}

pub(super) fn claims_switch(args: &[&str], flag: &str) -> bool {
    accepted(args).0.contains(&flag)
}

pub(super) fn takes_value(args: &[&str], flag: &str) -> bool {
    accepted(args).1.iter().any(|key| flag == *key || flag.strip_prefix("--") == Some(*key))
}

fn invocation_in(args: &[&str]) -> String {
    args.iter().take_while(|a| !a.starts_with('-')).take(2).copied().collect::<Vec<_>>().join(" ")
}

pub fn where_it_is_written_down(args: &[&str]) -> String {
    match invocation_in(args).as_str() {
        "" => "`resolute --help` says what it takes.".to_string(),
        invocation => format!("`resolute {invocation} --help` says what it takes."),
    }
}

pub(super) fn validate(args: &[&str]) -> Result<(),String> {
    let (switches,values)=accepted(args);
    let invocation=invocation_in(args);
    let says_what_it_takes=where_it_is_written_down(args);
    let says_what_it_takes = if args.starts_with(&["mcp", "server", "token", "generate"]) && args.contains(&"--projects") {
        format!("{says_what_it_takes} The operator supplies existing project directory paths after --projects when issuing the token. Manual: MCP.")
    } else { says_what_it_takes };
    let mut iter=args.iter();
    while let Some(arg)=iter.next() {
        if *arg=="--" && (matches!(args.first(),Some(&"run" | &"resume")) || args.starts_with(&["config", "set"])) { break; }
        if takes_value(args, arg) {
            let Some(value)=iter.next() else { return Err(format!("Flag `{arg}` needs a value. {says_what_it_takes}")); };
            if value.starts_with("--") && *arg!="--args" && *arg!="--body" {
                return Err(format!("Flag `{arg}` needs a value; `{value}` was supplied as that value. {says_what_it_takes}"));
            }
            continue;
        }
        if switches.contains(arg) || matches!(*arg,"--help"|"-h"|"--version"|"-V") { continue; }
        if arg.starts_with("--") {
            let flags=switches.iter().chain(values.iter()).map(|flag| if flag.starts_with("--") {flag.to_string()} else {format!("--{flag}")}).collect::<Vec<_>>();
            let nearest=flags.iter().min_by_key(|s| distance(arg,s)).filter(|s| distance(arg,s)<=2);
            let advice=match nearest {Some(flag)=>format!("The nearest accepted flag is `{flag}`."),None=>String::new()};
            let choices=if flags.is_empty(){"takes no flags".into()}else{format!("takes {}",flags.join(", "))};
            return Err(format!("`resolute {invocation}` does not take `{arg}`; it {choices}. {advice}"));
        }
    }
    Ok(())
}

fn distance(a:&str,b:&str)->usize {
    let mut row:Vec<usize>=(0..=b.chars().count()).collect();
    for (i,x) in a.chars().enumerate() {
        let mut diagonal=row[0];row[0]=i+1;
        for (j,y) in b.chars().enumerate() {
            let held=row[j+1];row[j+1]=(row[j]+1).min(held+1).min(diagonal+usize::from(x!=y));diagonal=held;
        }
    }
    *row.last().unwrap()
}
