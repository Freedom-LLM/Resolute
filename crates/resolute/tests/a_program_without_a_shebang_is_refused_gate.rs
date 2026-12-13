#[path = "common/enforcement.rs"]
mod enforcement;

use std::os::unix::fs::PermissionsExt;

#[test]
fn a_program_without_a_shebang_is_refused() {
    exercise(false);
}

#[test]
fn a_confined_program_without_a_shebang_is_refused() {
    exercise(true);
}

fn exercise(confined: bool) {
    let root = resolute::storage::scratch::root().join(format!(
        "exec-format-gate-{}-{confined}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let program = root.join("program");
    let marker = root.join("ran");
    let run = || {
        resolute::sandbox::run::confined(
            program.to_str().unwrap(),
            &[],
            &root,
            if confined {
                resolute::sandbox::run::Confinement::standard().without_network()
            } else {
                resolute::sandbox::run::Confinement::standard().without_isolation()
            },
            &Default::default(),
        )
    };
    std::fs::write(&program, "#!/bin/sh\nprintf control\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let control = match run() {
        Ok(control) => control,
        Err(why) if confined => {
            std::fs::remove_dir_all(&root).unwrap();
            enforcement::stood_down(
                "confined executable format",
                Some(&why.to_string()),
                "crates/resolute/ops/verify-sandbox-in-container.sh",
            );
            return;
        }
        Err(why) => panic!("the executable control failed: {why}"),
    };
    assert_eq!(control.exit_code, Some(0));
    assert_eq!(control.stdout, b"control");
    std::fs::write(&program, format!("touch '{}'\n", marker.display())).unwrap();
    let result = run();
    let ran = marker.exists();
    std::fs::remove_dir_all(&root).unwrap();
    let error = match result {
        Err(error) => error.to_string(),
        Ok(_) => panic!("a program without a shebang ran; marker={ran}"),
    };
    assert!(!ran);
    assert!(error.contains(program.to_str().unwrap()), "{error}");
    assert!(error.contains("no `#!` line"), "{error}");
    assert!(
        error.contains("add a first line such as #!/bin/sh"),
        "{error}"
    );
}

#[test]
fn a_hook_without_a_shebang_is_refused() {
    let root = resolute::storage::scratch::root().join(format!("hook-format-gate-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let program = root.join("program");
    let marker = root.join("ran");
    let hook = || {
        resolute::hooks::runner::Hook::under_policy_and_timeout(
            resolute::hooks::runner::HookConfig {
                name: "format-check".into(),
                event: "pre_tool_call".into(),
                command: program.to_string_lossy().into_owned(),
                scope: "session".into(),
                milestones: vec![],
                fail_open: false,
            },
            resolute::hooks::restart_policy(None),
            std::time::Duration::from_secs(2),
        )
    };
    let body = "while read line; do printf '%s\\n' '{\"response\":\"allow\"}'; done\n";
    std::fs::write(&program, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut control = hook();
    control.fire("pre_tool_call", &serde_json::json!({}));
    assert!(control.last_error.is_none(), "{:?}", control.last_error);
    drop(control);
    std::fs::write(&program, format!("touch '{}'\n{body}", marker.display())).unwrap();
    let mut refused = hook();
    refused.fire("pre_tool_call", &serde_json::json!({}));
    let error = refused.last_error.clone().unwrap_or_default();
    drop(refused);
    let ran = marker.exists();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(!ran, "the hook ran through an implicit shell");
    assert!(
        error.contains("no `#!` line")
            && error.contains("#!/bin/sh")
            && error.contains(program.to_str().unwrap()),
        "{error}"
    );
}

#[test]
fn an_mcp_program_without_a_shebang_is_refused() {
    let root = resolute::storage::scratch::root().join(format!("mcp-format-gate-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let program = root.join("program");
    let marker = root.join("ran");
    let connect = || {
        resolute::mcp::stdio::Server::connect_with_env(
            "format-check",
            program.to_str().unwrap(),
            &[],
            &Default::default(),
            Some(std::time::Duration::from_secs(2)),
            Some(&root),
        )
    };
    std::fs::write(&program, "#!/usr/bin/python3\nimport json, sys\nfor line in sys.stdin:\n m = json.loads(line)\n if 'id' not in m: continue\n r = {'protocolVersion':m['params']['protocolVersion'], 'capabilities':{}} if m['method'] == 'initialize' else {'tools':[]}\n print(json.dumps({'jsonrpc':'2.0','id':m['id'],'result':r}), flush=True)\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let control = match connect() {
        Ok(server) => server,
        Err(why) => panic!("MCP control failed: {why}"),
    };
    drop(control);
    std::fs::write(&program, format!("touch '{}'\nexit 0\n", marker.display())).unwrap();
    let result = connect();
    let error = match result {
        Err(why) => why,
        Ok(server) => {
            drop(server);
            String::new()
        }
    };
    let ran = marker.exists();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(!ran, "the MCP program ran through an implicit shell");
    assert!(
        error.contains("no `#!` line")
            && error.contains("#!/bin/sh")
            && error.contains(program.to_str().unwrap()),
        "{error}"
    );
}
