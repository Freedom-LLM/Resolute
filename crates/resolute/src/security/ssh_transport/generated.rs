use super::{
    arguments::{self, Checked},
    call::Context,
};
use std::io;

pub fn rsync(context: &Context) -> io::Result<Checked> {
    let target = super::Target {
        alias: context.destination.ssh.as_ref().unwrap().alias.clone(),
        host: context.destination.host.clone(),
        peer: context.destination.peer,
        user: context.destination.ssh.as_ref().unwrap().user.clone(),
        host_key_alias: context
            .destination
            .ssh
            .as_ref()
            .unwrap()
            .host_key_alias
            .clone(),
        approved_argv: context.approved.clone(),
        approved_git_url: context.git_url.clone(),
    };
    let user = target
        .user
        .clone()
        .map(Ok)
        .unwrap_or_else(super::operator_user)?;
    let root = &context.root;
    let capture = root.write_material_file("rsync-arguments", b"", false)?;
    let script = format!(
        "#!/bin/sh\nprintf '%s\\0' \"$@\" > {}\nexit 255\n",
        super::quote_transport_word(&capture.to_string_lossy())
    );
    let recorder = root.write_material_file("record-ssh", script.as_bytes(), true)?;
    let local = root.write_material_file("local-input", b"", false)?;
    let mut args = Vec::new();
    let mut operands = 0;
    let mut remote = 0;
    for argument in &context.approved[1..] {
        if argument.starts_with('-') {
            args.push(argument.clone());
            continue;
        }
        operands += 1;
        if remote_operand(argument).is_some() {
            remote += 1;
            args.push(argument.clone());
        } else {
            args.push(local.to_string_lossy().into_owned());
        }
    }
    if operands != 2 || remote != 1 {
        return Err(io::Error::other(
            "The rsync launcher requires one local operand and one remote operand. The operator can split this transfer into plain calls.",
        ));
    }
    let mut child = std::process::Command::new("/usr/bin/rsync")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .args(["-n", "-e"])
        .arg(super::quote_transport_word(&recorder.to_string_lossy()))
        .args(&args)
        .current_dir(root.material_root())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if std::time::Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other(
                "The rsync transport shape could not be frozen in time. The operator can retry after checking the installed rsync client.",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let bytes = std::fs::read(capture)?;
    if bytes.len() > 16384 || bytes.last() != Some(&0) {
        return Err(io::Error::other(
            "The installed rsync client did not supply bounded transport arguments. The operator must repair the client before retrying.",
        ));
    }
    let mut args = bytes[..bytes.len() - 1]
        .split(|byte| *byte == 0)
        .map(|part| std::str::from_utf8(part).map(str::to_owned))
        .collect::<Result<Vec<_>, _>>()
        .map_err(io::Error::other)?;
    let dry = context.approved[1..].iter().any(|arg| {
        arg == "--dry-run"
            || arg.starts_with('-') && !arg.starts_with("--") && arg[1..].contains('n')
    });
    if !dry {
        let at=args.iter().position(|arg|arg=="--server").ok_or_else(||io::Error::other("The installed rsync client did not supply its server mode. The operator must repair the client before retrying."))?;
        let flags=args[at+1..].iter_mut().find(|arg|arg.starts_with('-')&&!arg.starts_with("--")).ok_or_else(||io::Error::other("The rsync server flags could not be frozen. The operator can use a direct SSH call instead."))?;
        *flags = flags.replace('n', "");
    }
    arguments::checked_ssh_arguments(&args, &target, &user).map_err(io::Error::other)
}

pub fn remote_operand(value: &str) -> Option<(&str, &str)> {
    let (authority, path) = value
        .split_once("]:")
        .map(|(authority, path)| (&value[..authority.len() + 1], path))
        .or_else(|| value.split_once(':'))?;
    if authority.contains('/') || path.starts_with(':') || value.contains("://") {
        return None;
    }
    Some((authority, path))
}

pub fn sftp_policy(context: &Context) -> io::Result<super::sftp::Policy> {
    let interactive = context
        .approved
        .first()
        .is_some_and(|program| program == "sftp");
    let mut scopes = Vec::new();
    let mut operands = Vec::new();
    let mut at = 1;
    while at < context.approved.len() {
        let word = &context.approved[at];
        if word == "-P" {
            at += 2;
            continue;
        }
        if !word.starts_with('-') {
            operands.push(word);
        }
        at += 1;
    }
    if interactive {
        if let Some(path) = operands
            .iter()
            .find_map(|operand| remote_operand(operand).map(|(_, path)| path))
            .filter(|path| !path.is_empty())
        {
            scopes.push(super::sftp::Scope {
                root: path.into(),
                recursive: true,
                write: true,
                read: true,
            });
            return Ok(super::sftp::Policy::approved_sftp_policy(scopes, false));
        }
        return Ok(super::sftp::Policy::approved_sftp_policy(scopes, true));
    }
    let recursive = context.approved.iter().any(|arg| arg == "-r");
    let remote = operands
        .iter()
        .enumerate()
        .filter_map(|(at, arg)| remote_operand(arg).map(|(_, path)| (at, path)))
        .collect::<Vec<_>>();
    if remote.len() != 1 || operands.len() != 2 {
        return Err(io::Error::other(
            "The scp launcher requires one local operand and one literal remote path. The operator can split the transfer into plain calls.",
        ));
    }
    let (index, path) = remote[0];
    if path.is_empty() || path.contains(['*', '?', '[', ']']) || path.starts_with('~') {
        return Err(io::Error::other(
            "This scp path needs remote expansion. The operator can approve a literal path or an interactive sftp call instead.",
        ));
    }
    let write = index == operands.len() - 1;
    scopes.push(super::sftp::Scope {
        root: path.into(),
        recursive,
        write,
        read: !write,
    });
    if write {
        let local=std::path::Path::new(operands[0]).file_name().and_then(|name|name.to_str()).ok_or_else(||io::Error::other("The scp source has no literal file name. The operator can name the file explicitly."))?;
        scopes.push(super::sftp::Scope {
            root: format!("{}/{local}", path.trim_end_matches('/')),
            recursive,
            write,
            read: !write,
        });
    }
    Ok(super::sftp::Policy::approved_sftp_policy(scopes, false))
}

pub fn frozen_git_command(target: &super::Target) -> Result<Checked, String> {
    let words = &target.approved_argv;
    let verb = words
        .get(1)
        .ok_or("The Git verb is missing. The operator can approve a fresh plain Git call.")?;
    let pack=match verb.as_str(){"clone"|"fetch"|"pull"|"ls-remote"=>"git-upload-pack","push"=>"git-receive-pack",_=>return Err("The Git action has no supported frozen SSH transport. The operator can approve a plain clone, fetch, pull, push or ls-remote call.".into())};
    let endpoint = target.approved_git_url.as_ref().ok_or(
        "The Git repository path was not frozen. The operator can approve a fresh Git call.",
    )?;
    let path = if endpoint.starts_with("ssh://") {
        let url = reqwest::Url::parse(endpoint).map_err(
            |_| "The Git SSH URL is invalid. The operator can approve a concrete SSH URL.",
        )?;
        let mut decoded = Vec::new();
        let bytes = url.path().as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            if bytes[at] == b'%' {
                let hex=std::str::from_utf8(bytes.get(at+1..at+3).ok_or("The Git path has an incomplete URL escape. The operator can approve a literal path.")?).map_err(|_|"The Git path is invalid. The operator can approve a literal path.")?;
                decoded.push(u8::from_str_radix(hex,16).map_err(|_|"The Git path has an invalid URL escape. The operator can approve a literal path.")?);
                at += 3;
            } else {
                decoded.push(bytes[at]);
                at += 1;
            }
        }
        String::from_utf8(decoded)
            .map_err(|_| "The Git path is not text. The operator can use a text repository path.")?
    } else {
        remote_operand(endpoint).map(|(_,path)|path.to_string()).ok_or("The named Git remote has no frozen repository path. The operator can approve a concrete SSH URL instead.")?
    };
    if path.is_empty() || path.chars().any(char::is_control) {
        return Err("The Git repository path is invalid. The operator can approve a concrete text repository path.".into());
    }
    Ok(Checked {
        flags: Vec::new(),
        remote: vec![format!("{pack} {}", super::quote_transport_word(&path))],
    })
}
