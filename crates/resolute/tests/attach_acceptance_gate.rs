use std::io::Read;
use std::os::unix::net::UnixListener;
use std::sync::Arc;

fn silent_daemon(tag: &str) -> (std::path::PathBuf, std::thread::JoinHandle<()>) {
    let path = resolute::storage::scratch::root().join(format!(
        "rsl-attach-{tag}-{}.sock",
        std::process::id()
    ));
    std::fs::create_dir_all(resolute::storage::scratch::root()).unwrap();
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind the fake daemon socket");
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut sink = [0u8; 1024];
            let _ = stream.read(&mut sink);
        }
    });
    (path, handle)
}

#[test]
fn gate_an_attach_the_daemon_never_accepted_is_not_a_success() {
    let (path, server) = silent_daemon("silent");
    let client = Arc::new(
        resolute::cli::client::Client::connect(&path).expect("connect to the fake daemon"),
    );
    let mut screen: Vec<u8> = Vec::new();
    let outcome = resolute::cli::client::attach(
        client,
        "s_never_attached",
        (std::io::empty(), true),
        &mut screen,
        (80, 24),
        false,
    );
    let _ = server.join();
    let _ = std::fs::remove_file(&path);

    let message = match outcome {
        Ok(reason) => panic!(
            "the daemon closed without ever accepting the attach and this was \
             reported as SUCCESS ({reason:?}). `cmd_attach` turns `Ok` into \
             `ExitCode::SUCCESS`, so `resolute attach` on a session the daemon \
             refused must not exit 0."
        ),
        Err(message) => message,
    };
    assert!(
        message.contains("without attaching"),
        "the refusal does not say the attach never happened: {message:?}"
    );
    assert!(
        message.contains("resolute sessions"),
        "the refusal does not say what to run next: {message:?}"
    );
}

#[test]
fn control_an_attach_the_daemon_accepted_is_still_a_success() {
    use std::io::Write;
    let path = resolute::storage::scratch::root().join(format!(
        "rsl-attach-accept-{}.sock",
        std::process::id()
    ));
    std::fs::create_dir_all(resolute::storage::scratch::root()).unwrap();
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind");
    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut sink = [0u8; 1024];
            let _ = stream.read(&mut sink);
            let _ = stream.write_all(
                br#"{"type":"attached","session_id":"s_1","role":"interactive","state":"running"}
{"type":"closed","session_id":"s_1","state":"detached","reason":"session detached"}
"#,
            );
            let _ = stream.flush();
        }
    });
    let client = Arc::new(resolute::cli::client::Client::connect(&path).expect("connect"));
    let mut screen: Vec<u8> = Vec::new();
    let outcome =
        resolute::cli::client::attach(client, "s_1", (std::io::empty(), true), &mut screen, (80, 24), false);
    let _ = server.join();
    let _ = std::fs::remove_file(&path);

    assert_eq!(
        outcome.as_ref().map(|closing| closing.reason.as_str()),
        Ok("session detached"),
        "an attach the daemon accepted and then closed cleanly is a success, \
         and the reason it ended is what the caller prints"
    );
}
