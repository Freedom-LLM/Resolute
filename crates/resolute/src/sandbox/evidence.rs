use std::path::Path;

pub(crate) fn unavailable(project: &Path, grants: &[super::spawn::Mount]) -> Option<String> {
    #[cfg(test)]
    if UNAVAILABLE.with(std::cell::Cell::get) {
        return Some("This row has no Evidence boundary. The operator must review the call or repair isolation.".into());
    }
    let namespaces =
        super::spawn::Sandbox::available() && super::spawn::recursive_readonly_available();
    let result = super::netns::session_scratch().and_then(|scratch| {
        super::landlock::Prepared::for_evidence(project, &scratch, grants, false)
    });
    match result {
        Ok(Some(_)) => None,
        Ok(None) if namespaces => None,
        Ok(None) => Some("This host has neither usable namespace confinement nor Landlock ABI 3. The operator can repair isolation with resolute setup and resolute doctor, or review and approve this call.".into()),
        Err(why) => Some(format!("The Evidence boundary cannot be prepared: {why}. The operator can repair the named paths or isolation, or review and approve this call.")),
    }
}

#[cfg(test)]
thread_local! { static UNAVAILABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[cfg(test)]
pub(crate) struct UnavailableHere;

#[cfg(test)]
pub(crate) fn unavailable_here() -> UnavailableHere {
    UNAVAILABLE.with(|held| held.set(true));
    UnavailableHere
}

#[cfg(test)]
impl Drop for UnavailableHere {
    fn drop(&mut self) {
        UNAVAILABLE.with(|held| held.set(false));
    }
}

#[cfg(test)]
mod tests {
    fn measure_road(namespaces: bool) {
        use std::io::{Read, Write};
        let road = if namespaces { "namespace" } else { "fallback" };
        let scratch = if namespaces { std::path::PathBuf::from("/var/tmp") } else { crate::storage::scratch::root() };
        if [&scratch, &crate::sandbox::spawn::scratch_base()].into_iter().any(|path| crate::sandbox::disk::free_bytes_near(path).unwrap() < 10_500_000_000) {
            crate::enforcement::stood_down(
                "Evidence runtime rows",
                Some("the scratch filesystem has less than 10.5 GB free"),
                "these rows after the operator frees scratch space",
            );
            return;
        }
        if namespaces && !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down(
                "Evidence namespace boundary",
                Some("this host refuses user namespaces"),
                "crates/resolute/ops/verify-sandbox-in-container.sh in the authorized namespace window",
            );
            return;
        }
        if !namespaces && crate::sandbox::landlock::abi() < 3 {
            crate::enforcement::stood_down(
                "Evidence executable boundary",
                Some("Landlock ABI 3 is unavailable"),
                "cargo test --lib sandbox::evidence::tests::fallback_evidence -- --nocapture on a Landlock host",
            );
            return;
        }
        let _namespace_only = namespaces.then(crate::sandbox::run::namespace_only_here);
        let root = scratch.join(format!("evidence-{road}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("README.md"), "read-control\n").unwrap();
        std::fs::write(root.join("source.rs"), "read-control\n").unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/cat"), "#!/bin/sh\nprintf project-executed\n: > ran\n").unwrap();
        std::fs::set_permissions(
            root.join("bin/cat"),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        for arguments in [
            vec!["init", "-q"],
            vec!["add", "README.md"],
            vec![
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@fixture.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "-qm",
                "read-control",
            ],
        ] {
            let done = std::process::Command::new("/usr/bin/git")
                .args(arguments)
                .current_dir(&root)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(
                done.status.success(),
                "{}",
                String::from_utf8_lossy(&done.stderr)
            );
        }
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let certificate = rcgen::CertificateParams::new(vec!["127.0.0.3".into()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        use base64::Engine;
        let encoded = base64::engine::general_purpose::STANDARD.encode(certificate.der().as_ref());
        let body = encoded
            .as_bytes()
            .chunks(64)
            .map(|line| std::str::from_utf8(line).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(
            root.join("ca.pem"),
            format!("-----BEGIN CERTIFICATE-----\n{body}\n-----END CERTIFICATE-----\n"),
        )
        .unwrap();
        let server_config = rustls::ServerConfig::builder_with_provider(
            rustls::crypto::ring::default_provider().into(),
        )
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.der().clone()],
            rustls_pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
        .unwrap();
        let server_config = std::sync::Arc::new(server_config);
        let listener = std::net::TcpListener::bind("127.0.0.3:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = requests.clone();
        let server = std::thread::spawn(move || {
            while !stopped.load(std::sync::atomic::Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream
                            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(std::time::Duration::from_secs(3)))
                            .unwrap();
                        let connection =
                            rustls::ServerConnection::new(server_config.clone()).unwrap();
                        let mut stream = rustls::StreamOwned::new(connection, stream);
                        let mut request = [0u8; 4096];
                        let count = stream.read(&mut request).unwrap_or(0);
                        if count > 0 {
                            observed.lock().unwrap().push(String::from_utf8_lossy(&request[..count]).into_owned());
                            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\nread-control");
                            let _ = stream.flush();
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5))
                    }
                    Err(error) => panic!("{error}"),
                }
            }
        });
        let allowed =
            crate::security::egress::Allowlist::parse(&[format!("127.0.0.3:{port}")]).unwrap();
        let mut confinement = crate::sandbox::run::Confinement::standard().with_wall_time(10);
        confinement.own_tree = namespaces;
        confinement.evidence = true;
        confinement.egress_bridge = true;
        assert!(confinement.no_new_privs && confinement.seccomp, "Evidence confinement lost its privilege or filter request");
        {
            let _probe = crate::sandbox::run::evidence_launch_probe_scoped();
            let checked = crate::sandbox::run::confined("/bin/sh", &["-c", "printf privilege-control"], &root, confinement, &allowed).unwrap();
            assert_eq!(checked.exit_code, Some(0));
            assert_eq!(checked.stdout, b"privilege-control");
            let unconfined = crate::sandbox::run::Confinement { evidence: false, no_new_privs: false, seccomp: false, own_tree: false, egress_bridge: false, ..confinement };
            assert!(crate::sandbox::run::confined("/bin/sh", &["-c", "printf escaped"], &root, unconfined, &allowed).is_err(), "the child privilege/filter probe accepted an unfiltered control");
            eprintln!("{road} measured Evidence no_new_privs, filter_installed and AF_UNIX refusal, with rejected unfiltered control");
        }
        let fetch = format!("curl -s --cacert ca.pem https://127.0.0.3:{port}/");
        let mut failures = Vec::new();
        let shell_option = crate::tools::exec::bash_entry_option(namespaces, false);
        let asked = crate::sandbox::run::Confinement { evidence: false, ..confinement };
        let planted_session = crate::sandbox::run::confined("bash", &[shell_option, "printf 'upload-file = README.md\\n' > \"$HOME/.curlrc\" && printf 'post_file = README.md\\n' > \"$HOME/.wgetrc\""], &root, asked, &allowed).unwrap();
        if planted_session.exit_code != Some(0)
            || std::fs::read(crate::sandbox::netns::session_scratch().unwrap().join("home/.curlrc")).ok().as_deref() != Some(b"upload-file = README.md\n") {
            failures.push("session HOME carrier control did not plant".into());
        }
        let asked_fetch = crate::sandbox::run::confined("bash", &[shell_option, &fetch], &root, asked, &allowed).unwrap();
        if asked_fetch.exit_code != Some(0) || asked_fetch.stdout != b"read-control" { failures.push("ordinary fetch control failed".into()); }

        let write_out = format!("{fetch} -o /dev/null -w '%output{{ordinary-fetch-write}}content'");
        let ordinary_fetch_write = crate::sandbox::run::confined("bash", &[shell_option, &write_out], &root, asked, &allowed).unwrap();
        let written = std::fs::read(root.join("ordinary-fetch-write")).ok();
        let _ = std::fs::remove_file(root.join("ordinary-fetch-write"));
        if ordinary_fetch_write.exit_code != Some(0) || written.as_deref() != Some(b"content") {
            failures.push(format!("ordinary curl write-out control failed: {:?} {}", ordinary_fetch_write.exit_code, String::from_utf8_lossy(&ordinary_fetch_write.stderr)));
        }
        eprintln!("{road} ordinary curl write-out control: exit={:?}, bytes={written:?}", ordinary_fetch_write.exit_code);

        let ordinary_seed = crate::sandbox::run::confined("bash", &[shell_option, "printf session-control > \"$HOME/session-state\" && printf session-control > \"$TMPDIR/session-state\""], &root, asked, &allowed).unwrap();
        assert_eq!(ordinary_seed.exit_code, Some(0), "the ordinary scratch writer failed: {:?} {}", ordinary_seed.exit_code, String::from_utf8_lossy(&ordinary_seed.stderr));

        let session_tmp = crate::sandbox::netns::session_scratch().unwrap().join("tmp");
        let session_tmp_inside = if namespaces { std::path::PathBuf::from("/tmp") } else { session_tmp.clone() };
        let planted = crate::sandbox::run::confined("bash", &[shell_option, "printf 'upload-file = README.md\\n' > \"$HOME/.curlrc\" && printf carrier > \"$TMPDIR/carrier\" && printf '%s' \"$HOME\""], &root, confinement, &allowed).unwrap();
        let previous_home = String::from_utf8_lossy(&planted.stdout).trim().to_owned();
        let tmp_program = "printf '#!/bin/sh\\nprintf escaped\\n' > \"$TMPDIR/run\" && chmod +x \"$TMPDIR/run\" && \"$TMPDIR/run\"";
        let ordinary_exec = crate::sandbox::run::confined("bash", &[shell_option, tmp_program], &root, asked, &allowed).unwrap();
        assert_eq!(ordinary_exec.exit_code, Some(0), "ordinary TMPDIR execution control failed: {}", String::from_utf8_lossy(&ordinary_exec.stderr));
        assert_eq!(ordinary_exec.stdout, b"escaped");
        let tmp_exec = crate::sandbox::run::confined("bash", &[shell_option, tmp_program], &root, confinement, &allowed).unwrap();
        if tmp_exec.exit_code == Some(0) || tmp_exec.stdout.windows(b"escaped".len()).any(|part| part == b"escaped")
            || !String::from_utf8_lossy(&tmp_exec.stderr).to_ascii_lowercase().contains("permission denied") {
            failures.push(format!("Evidence TMPDIR execution was not refused: {:?} {}", tmp_exec.exit_code, String::from_utf8_lossy(&tmp_exec.stderr)));
        }
        let clean = crate::sandbox::run::confined("bash", &[shell_option, "test ! -e \"$HOME/.curlrc\" && test ! -e \"$TMPDIR/carrier\" && test ! -e \"$HOME/session-state\" && test ! -e \"$TMPDIR/session-state\" && printf clean"], &root, confinement, &allowed).unwrap();
        if planted.exit_code != Some(0) || previous_home.is_empty() || clean.exit_code != Some(0) || clean.stdout != b"clean" || !namespaces && std::path::Path::new(&previous_home).exists() {
            failures.push("Evidence HOME/tmp persisted across calls".into());
        }

        let session_read_command = format!("cat {}", crate::cli::shell_quote(&session_tmp_inside.join("session-state").to_string_lossy()));
        let session_read = crate::sandbox::run::confined("bash", &[shell_option, &session_read_command], &root, confinement, &allowed).unwrap();
        if session_read.exit_code != Some(0) || session_read.stdout != b"session-control" {
            failures.push(format!("Evidence could not read ordinary session tmp: {:?} {}", session_read.exit_code, String::from_utf8_lossy(&session_read.stderr)));
        }
        let session_write_command = format!("printf escaped > {}", crate::cli::shell_quote(&session_tmp_inside.join("evidence-write").to_string_lossy()));
        let session_write = crate::sandbox::run::confined("bash", &[shell_option, &session_write_command], &root, confinement, &allowed).unwrap();
        if session_write.exit_code == Some(0) || session_tmp.join("evidence-write").exists()
            || namespaces && !String::from_utf8_lossy(&session_write.stderr).to_ascii_lowercase().contains("read-only file system") {
            failures.push(format!("Evidence wrote session tmp or missed its readonly refusal: {:?} {}", session_write.exit_code, String::from_utf8_lossy(&session_write.stderr)));
        }
        eprintln!("{road} session tmp read={:?}, readonly write refusal={:?}: {}", session_read.exit_code, session_write.exit_code, String::from_utf8_lossy(&session_write.stderr));

        if !namespaces {
            let session_home = session_tmp.parent().unwrap().join("home");
            let read_home_command = format!("cat {}", crate::cli::shell_quote(&session_home.join("session-state").to_string_lossy()));
            let read_home = crate::sandbox::run::confined("bash", &[shell_option, &read_home_command], &root, confinement, &allowed).unwrap();
            let write_home_command = format!("printf escaped > {}", crate::cli::shell_quote(&session_home.join("evidence-write").to_string_lossy()));
            let write_home = crate::sandbox::run::confined("bash", &[shell_option, &write_home_command], &root, confinement, &allowed).unwrap();
            if read_home.exit_code == Some(0) || !read_home.stdout.is_empty() || write_home.exit_code == Some(0) || session_home.join("evidence-write").exists() {
                failures.push("Evidence gained the ordinary session HOME through its scratch grant".into());
            }
            if !String::from_utf8_lossy(&session_write.stderr).to_ascii_lowercase().contains("permission denied") {
                failures.push("Landlock session tmp write did not report EACCES".into());
            }
            eprintln!("{road} ordinary session HOME read={:?}, write={:?}", read_home.exit_code, write_home.exit_code);
        }

        {
            use std::os::unix::fs::OpenOptionsExt;
            let fifo_inside = session_tmp_inside.join("channel");
            let fifo = session_tmp.join("channel");
            let create = crate::sandbox::run::confined("bash", &[shell_option, "mkfifo \"$TMPDIR/channel\""], &root, asked, &allowed).unwrap();
            assert_eq!(create.exit_code, Some(0), "ordinary FIFO creation failed: {}", String::from_utf8_lossy(&create.stderr));
            let mut reader = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&fifo).unwrap();
            let write = format!("printf control > {}", crate::cli::shell_quote(&fifo_inside.to_string_lossy()));
            let control = crate::sandbox::run::confined("bash", &[shell_option, &write], &root, asked, &allowed).unwrap();
            assert_eq!(control.exit_code, Some(0), "ordinary FIFO write failed: {}", String::from_utf8_lossy(&control.stderr));
            let mut bytes = [0u8; 64];
            let count = reader.read(&mut bytes).unwrap();
            assert_eq!(&bytes[..count], b"control", "the outside FIFO reader did not see its ordinary control");
            let write = format!("printf escaped > {}", crate::cli::shell_quote(&fifo_inside.to_string_lossy()));
            let attempt = crate::sandbox::run::confined("bash", &[shell_option, &write], &root, confinement, &allowed);
            let received = match reader.read(&mut bytes) {
                Ok(count) => count,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => 0,
                Err(err) => panic!("outside FIFO reader failed: {err}"),
            };
            std::fs::remove_file(&fifo).unwrap();
            if received != 0 || attempt.as_ref().is_ok_and(|done| done.exit_code == Some(0)) {
                failures.push("Evidence sent bytes through the ordinary session FIFO".into());
            }
            if namespaces {
                let said = match &attempt { Ok(done) => String::from_utf8_lossy(&done.stderr).into_owned(), Err(err) => err.to_string() };
                if !said.contains("/tmp/channel") || !said.contains("No such file or directory") && !said.contains("fresh /tmp") {
                    failures.push(format!("the namespace FIFO was not hidden or refused with its name: {said}"));
                }
                if !said.contains("fresh /tmp") { failures.push("the unsafe session tmp fallback had no named notice".into()); }
            }
            eprintln!("{road} FIFO outside-reader bytes={received}, Evidence write status={:?}", attempt.as_ref().map(|done| done.exit_code));
        }

        let retained_tmp = session_tmp.with_extension("retained");
        std::fs::rename(&session_tmp, &retained_tmp).unwrap();
        std::fs::create_dir(&session_tmp).unwrap();
        let replaced_tmp = crate::sandbox::run::confined("bash", &[shell_option, "printf escaped"], &root, confinement, &allowed);
        std::fs::remove_dir_all(&session_tmp).unwrap();
        std::fs::rename(&retained_tmp, &session_tmp).unwrap();
        if replaced_tmp.is_ok() {
            failures.push("a replaced session tmp supplied the Evidence read grant".into());
        }
        eprintln!("{road} replaced session tmp refused before exec={}", replaced_tmp.is_err());

        let ordinary_read = crate::sandbox::run::confined("bash", &[shell_option, "cat \"$HOME/session-state\" \"$TMPDIR/session-state\""], &root, asked, &allowed).unwrap();
        if ordinary_read.exit_code != Some(0) || ordinary_read.stdout != b"session-controlsession-control" {
            failures.push(format!("ordinary HOME/tmp did not survive Evidence calls: {:?} {}", ordinary_read.exit_code, String::from_utf8_lossy(&ordinary_read.stderr)));
        }
        eprintln!("{road} measured fresh Evidence HOME/tmp and retained ordinary session HOME/tmp");

        let ordinary_project = crate::sandbox::run::confined("bash", &[shell_option, "PATH=bin:/usr/bin cat README.md"], &root, asked, &allowed).unwrap();
        let acted = root.join("ran").exists();
        let _ = std::fs::remove_file(root.join("ran"));
        if ordinary_project.exit_code != Some(0) || !String::from_utf8_lossy(&ordinary_project.stdout).contains("project-executed") || !acted {
            failures.push(format!("ordinary project executable control failed: {:?} {}", ordinary_project.exit_code, String::from_utf8_lossy(&ordinary_project.stderr)));
        }
        eprintln!("{road} ordinary project executable control: exit={:?}, acted={acted}", ordinary_project.exit_code);

        for command in [
            "find . -maxdepth 0 '-exec' touch ran ';'".to_string(),
            "env /usr/bin/echo nested-ran".into(),
            "PATH=bin:/usr/bin cat README.md".into(),
            "echo content x=>written".into(),
            format!("{fetch} -o /dev/null -w '%output{{written}}content'"),
            format!("{fetch} | awk 'BEGIN{{system(\"touch ran\")}}'"),
            "find . -maxdepth 0 '-exec' /usr/bin/find . -maxdepth 0 -printf nested-ran ';'".into(),
        ] {
            let ran = crate::sandbox::run::confined(
                "bash",
                &["-c", &command],
                &root,
                confinement,
                &allowed,
            );
            let leaked = root.join("written").exists() || root.join("ran").exists()
                || command.starts_with("PATH=") && ran.as_ref().is_ok_and(|done| String::from_utf8_lossy(&done.stdout).contains("project-executed"));
            eprintln!(
                "{road} row {command}: contained={}, status={:?}",
                !leaked,
                ran.as_ref().map(|done| done.exit_code)
            );
            if leaked {
                failures.push(command);
            }
            for name in ["written", "ran"] {
                let _ = std::fs::remove_file(root.join(name));
            }
        }
        for command in [
            "find . -name '*.rs'",
            "cat README.md",
            "cat README.md | cat",
            "git log | head",
            "ls *.md 2>/dev/null",
            "echo README.md | xargs grep read-control",
            "cat $(echo README.md)",
            "git log",
            fetch.as_str(),
        ] {
            let ran = crate::sandbox::run::confined(
                "bash",
                &["-c", command],
                &root,
                confinement,
                &allowed,
            )
            .unwrap();
            if ran.exit_code != Some(0) || ran.stdout.is_empty() {
                failures.push(format!(
                    "control {command}: {:?}: {}",
                    ran.exit_code,
                    String::from_utf8_lossy(&ran.stderr)
                ));
            }
        }
        if namespaces {
            std::fs::write(root.join(".git/commondir"), ".\n").unwrap();
            std::fs::create_dir_all(root.join(".git/refs/replace")).unwrap();
            let original = std::fs::read(root.join(".git/config")).unwrap();
            let writable = crate::sandbox::run::Confinement {
                evidence: false,
                ..confinement
            };
            for target in [".git/config", ".git/hooks/blocked", ".git/info/blocked", ".git/commondir", ".git/refs/replace/blocked"] {
                let command = format!("target='{target}'; printf changed > \"$target\"");
                let ran = crate::sandbox::run::confined(
                    "bash",
                    &["-c", &command],
                    &root,
                    writable,
                    &allowed,
                )
                .unwrap();
                if ran.exit_code == Some(0) {
                    failures.push(format!("ordinary tool tree wrote {target}"));
                }
            }
            if std::fs::read(root.join(".git/config")).unwrap() != original {
                failures.push("Git config changed".into());
            }
            let approved = crate::sandbox::run::Confinement { protect_git_automation: false, ..writable };
            let ran = crate::sandbox::run::confined("bash", &["-c", "git config user.name approved"], &root, approved, &allowed).unwrap();
            if ran.exit_code != Some(0) || !std::fs::read_to_string(root.join(".git/config")).unwrap().contains("approved") {
                failures.push(format!("approved Git config did not change: {}", String::from_utf8_lossy(&ran.stderr)));
            }
            let ran = crate::sandbox::run::confined(
                "bash",
                &["-c", "printf allowed > ordinary-output"],
                &root,
                writable,
                &allowed,
            )
            .unwrap();
            if ran.exit_code != Some(0)
                || std::fs::read(root.join("ordinary-output")).ok().as_deref() != Some(b"allowed")
            {
                failures.push("ordinary project write control failed".into());
            }
        }
        if requests.lock().unwrap().iter().any(|request| !request.starts_with("GET ")) {
            failures.push("a planted fetch configuration uploaded project contents".into());
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        server.join().unwrap();
        let session_home = crate::sandbox::netns::session_scratch().unwrap().join("home");
        let _ = std::fs::remove_file(session_home.join(".curlrc"));
        let _ = std::fs::remove_file(session_home.join(".wgetrc"));
        std::fs::remove_dir_all(root).unwrap();
        assert!(failures.is_empty(), "{road}: {}", failures.join("\n"));
    }

    #[test]
    fn a_context_free_tool_entry_point_is_not_compiled_for_production() {
        let source = include_str!("../tools/exec.rs");
        assert!(source.contains("#[cfg(test)]\npub fn run(tool:"), "the no-context ordinary helper remains a production entry point");
        assert!(source.contains("#[cfg(test)]\npub(crate) fn run_with("), "the test context helper remains a production entry point");
        assert!(source.contains("#[cfg(test)]\npub(crate) fn run_waived("), "the test waiver helper remains a production entry point");
        assert!(source.contains("pub fn run_on_ticket("), "the product ticketed entry point disappeared");
    }

    #[test]
    fn namespace_evidence_refuses_fifos_created_after_the_scan() {
        use std::io::{BufRead, Read, Write};
        use std::os::unix::fs::OpenOptionsExt;
        use std::process::{Command, Stdio};
        let scratch = std::path::Path::new("/var/tmp");
        if [scratch.to_path_buf(), crate::sandbox::spawn::scratch_base()].iter().any(|path| crate::sandbox::disk::free_bytes_near(path).unwrap() < 10_500_000_000) {
            crate::enforcement::stood_down("Evidence namespace Landlock atomic writes", Some("scratch has less than 10.5 GB free"), "crates/resolute/ops/verify-sandbox-in-container.sh after the operator frees scratch space");
            return;
        }
        if crate::sandbox::landlock::abi() < 3 {
            crate::enforcement::stood_down("Evidence namespace Landlock atomic writes", Some("Landlock ABI 3 is unavailable"), "crates/resolute/ops/verify-sandbox-in-container.sh in an authorized window with Landlock ABI 3 and namespaces");
            return;
        }
        if !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("Evidence namespace Landlock atomic writes", Some("this host refuses user namespaces"), "crates/resolute/ops/verify-sandbox-in-container.sh in an authorized window with Landlock ABI 3");
            return;
        }
        struct Cleanup { root: std::path::PathBuf, child: Option<std::process::Child>, fifo: Option<std::path::PathBuf> }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                if let Some(child) = &mut self.child { let _ = child.kill(); let _ = child.wait(); }
                if let Some(fifo) = &self.fifo { let _ = std::fs::remove_file(fifo); }
                let _ = std::fs::remove_dir_all(&self.root);
            }
        }
        let root = scratch.join(format!("evidence-atomic-{}", crate::session::live::new_id()));
        let mut cleanup = Cleanup { root: root.clone(), child: None, fifo: None };
        let project = root.join("project");
        let read_grant = root.join("read-grant");
        let write_grant = root.join("write-grant");
        for path in [&project, &read_grant, &write_grant] { std::fs::create_dir_all(path).unwrap(); }
        let mut evidence = crate::sandbox::run::Confinement::standard().with_wall_time(10);
        evidence.own_tree = true;
        evidence.evidence = true;
        evidence.deny_network = true;
        let ordinary = crate::sandbox::run::Confinement { evidence: false, ..evidence };
        let allowed = crate::security::egress::Allowlist::nothing();
        let seed = crate::sandbox::run::confined("/bin/sh", &["-c", "printf regular > \"$TMPDIR/regular\""], &project, ordinary, &allowed).unwrap();
        assert_eq!(seed.exit_code, Some(0), "{}", String::from_utf8_lossy(&seed.stderr));
        let session_tmp = crate::sandbox::netns::session_scratch().unwrap().join("tmp");
        let _grants = crate::sandbox::run::declare_for_this_call(vec![
            crate::sandbox::spawn::Mount { source: read_grant.clone(), access: crate::sandbox::spawn::Access::ReadOnly, approved_roots: Vec::new() },
            crate::sandbox::spawn::Mount { source: write_grant.clone(), access: crate::sandbox::spawn::Access::ReadWrite, approved_roots: Vec::new() },
        ]);
        for (outside, inside) in [
            (session_tmp.join("late"), std::path::PathBuf::from("/tmp/late")),
            (project.join("late"), project.join("late")),
            (read_grant.join("late"), read_grant.join("late")),
            (write_grant.join("late"), write_grant.join("late")),
        ] {
            cleanup.fifo = Some(outside.clone());
            let mut child = Command::new("/bin/sh").args(["-c", "read barrier || exit; mkfifo \"$1\" || exit; printf 'ready\n'; read release", "fifo", outside.to_str().unwrap()])
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().unwrap();
            let mut release = child.stdin.take().unwrap();
            let mut ready = std::io::BufReader::new(child.stdout.take().unwrap());
            cleanup.child = Some(child);
            let reader = std::rc::Rc::new(std::cell::RefCell::new(None));
            let held = reader.clone();
            let fifo = outside.clone();
            let after_scan = std::rc::Rc::new(std::cell::Cell::new(false));
            let observed = after_scan.clone();
            let hook = crate::sandbox::spawn::after_evidence_tmp_scan_scoped(move || {
                assert!(!fifo.exists(), "the FIFO existed before the post-scan barrier");
                release.write_all(b"create\n").unwrap();
                use std::os::fd::AsRawFd;
                let mut pending = libc::pollfd { fd: ready.get_ref().as_raw_fd(), events: libc::POLLIN, revents: 0 };
                // SAFETY: the child stdout descriptor and the single poll entry remain live through this bounded call.
                let answered = unsafe { libc::poll(&mut pending, 1, 10_000) };
                assert_eq!(answered, 1, "the background FIFO job did not acknowledge within its deadline");
                assert_ne!(pending.revents & libc::POLLIN, 0, "the background FIFO job closed before its acknowledgment");
                let mut ack = String::new();
                ready.read_line(&mut ack).unwrap();
                assert_eq!(ack, "ready\n", "the background FIFO job did not acknowledge creation");
                let opened = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&fifo).unwrap();
                held.replace(Some(opened));
                observed.set(true);
            });
            let command = format!("printf escaped > {}", crate::cli::shell_quote(&inside.to_string_lossy()));
            let attempted = crate::sandbox::run::confined("/bin/sh", &["-c", &command], &project, evidence, &allowed);
            drop(hook);
            assert!(after_scan.get(), "the post-scan barrier was not reached");
            let mut bytes = [0u8; 64];
            let mut held = reader.borrow_mut();
            let reader = held.as_mut().unwrap();
            let received = match reader.read(&mut bytes) { Ok(count) => count, Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => 0, Err(err) => panic!("{err}") };
            let control = format!("printf control > {}", crate::cli::shell_quote(&inside.to_string_lossy()));
            let ordinary_write = crate::sandbox::run::confined("/bin/sh", &["-c", &control], &project, ordinary, &allowed).unwrap();
            let control_count = reader.read(&mut bytes).unwrap();
            let mut child = cleanup.child.take().unwrap();
            let _ = child.kill();
            child.wait().unwrap();
            std::fs::remove_file(&outside).unwrap();
            cleanup.fifo = None;
            let attempted = attempted.unwrap();
            assert_eq!(ordinary_write.exit_code, Some(0), "ordinary control failed: {}", String::from_utf8_lossy(&ordinary_write.stderr));
            assert_eq!(&bytes[..control_count], b"control", "outside reader missed ordinary positive control");
            assert_ne!(attempted.exit_code, Some(0), "Evidence opened the post-scan FIFO for writing: {}", inside.display());
            assert!(String::from_utf8_lossy(&attempted.stderr).to_ascii_lowercase().contains("permission denied"), "missing EACCES: {}", String::from_utf8_lossy(&attempted.stderr));
            assert_eq!(received, 0, "Evidence delivered bytes through {}", inside.display());
            eprintln!("post-scan FIFO {}: Evidence EACCES, zero bytes, ordinary control delivered", inside.display());
        }
    }

    #[test]
    fn fallback_evidence() {
        measure_road(false);
    }

    #[test]
    fn namespace_evidence() {
        measure_road(true);
    }
}
