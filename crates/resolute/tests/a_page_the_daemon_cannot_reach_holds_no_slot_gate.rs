#[path = "common/processes.rs"]
mod processes;

#[path = "common/dashboard_password.rs"]
mod dashboard_password;

#[path = "common/reads.rs"]
mod reads;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

use resolute::daemon::browser::{Access, MOST_BROWSERS, TOO_MANY_BROWSERS, UNREACHED_GRACE};
use resolute::daemon::dashboard::{self, LOOK_FOR_THE_PAGE, LOOPBACK};
use resolute::daemon::log::DaemonLog;

const DAEMON_TS: &str = "dashboard/src/daemon.ts";

const FOUND_BY_THE_LOOK: Duration = Duration::from_secs(8);

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    reads::must_read(&repository_root().join(rel))
}

fn body_after(source: &str, opener: &str, what: &str) -> String {
    let at = source
        .find(opener)
        .unwrap_or_else(|| panic!("`{what}` carries no `{opener}`"));
    let tail = &source[at..];
    let mut depth = 0i32;
    for (index, ch) in tail.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return tail[..=index].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{opener}` in `{what}` never closes")
}

fn pages_held_for(grace: Duration) -> Access {
    let launch = resolute::daemon::browser::mint().expect("a launch token");
    Access::new(launch, grace)
}

fn fill(access: &Access) -> Vec<String> {
    let mut minted = Vec::new();
    for _ in 0..MOST_BROWSERS {
        minted.push(
            access
                .exchange_launch_token(&access.launch_token(), String::new())
                .expect("the daemon refused a page inside its own ceiling"),
        );
    }
    minted
}

#[test]
fn a_page_that_took_no_stream_and_went_quiet_stops_holding_a_slot() {
    let access = pages_held_for(Duration::ZERO);
    let minted = fill(&access);
    assert_eq!(minted.len(), MOST_BROWSERS);
    access
        .exchange_launch_token(&access.launch_token(), String::new())
        .expect("a page that has taken no stream and gone quiet went on holding a slot, so the launch link stops working until the daemon is restarted");
}

#[test]
fn control_a_page_inside_its_grace_still_holds_its_slot() {
    let access = pages_held_for(Duration::from_secs(600));
    fill(&access);
    let over = access
        .exchange_launch_token(&access.launch_token(), String::new())
        .expect_err("the ceiling let a page past it, so nothing above measures a reap");
    assert_eq!(
        over, TOO_MANY_BROWSERS,
        "the ceiling refused for a reason it does not declare"
    );
}

#[test]
fn a_page_reading_its_stream_is_never_reaped_however_quiet_it_is() {
    let access = pages_held_for(Duration::ZERO);
    let reading = access
        .exchange_launch_token(&access.launch_token(), String::new())
        .expect("the first page");
    assert!(
        access
            .find(&reading)
            .expect("the page the daemon just admitted")
            .claim_the_stream(),
        "the first reader of a fresh page was refused its stream"
    );
    for _ in 0..(MOST_BROWSERS * 2) {
        access
            .exchange_launch_token(&access.launch_token(), String::new())
            .expect("a page was refused while every other slot was reapable");
    }
    assert!(
        access.find(&reading).is_some(),
        "a page holding an open stream was reaped to make room for another, so the \
         daemon threw away the one page it could still reach"
    );
}

#[test]
fn a_page_the_daemon_has_just_heard_from_keeps_its_slot() {
    let grace = Duration::from_millis(100);
    let access = pages_held_for(grace);
    let watched = access
        .exchange_launch_token(&access.launch_token(), String::new())
        .expect("the page the walk below keeps asking after");
    for _ in 0..(MOST_BROWSERS + 4) {
        std::thread::sleep(grace * 2);
        access
            .find(&watched)
            .expect("the daemon forgot a page it had just answered a request for");
        access
            .exchange_launch_token(&access.launch_token(), String::new())
            .expect("a page was refused while every other slot was reapable");
    }
    assert!(
        access.find(&watched).is_some(),
        "a page the daemon had just answered a request for was reaped anyway, so a \
         page that reads no stream loses its token while it is still being used"
    );
}

#[test]
fn the_grace_outlasts_opening_a_stream() {
    assert!(
        UNREACHED_GRACE >= Duration::from_secs(5),
        "the grace is short enough that a page which has traded its launch link and \
         not yet opened its stream can lose the token in between"
    );
}

fn log() -> Arc<DaemonLog> {
    let dir = processes::scratch_until_thread_exit(resolute::storage::scratch::root()
        .join(format!("page-reach-gate-{}-{:?}", std::process::id(), std::thread::current().id())));
    Arc::new(DaemonLog::open(&dir.join("daemon.log"), false).expect("a log"))
}

fn a_surface() -> (Arc<resolute::daemon::browser::Surface>, String) {
    let home = resolute::storage::scratch::root().join(format!(
        "page-reach-{}-{:?}-{}",
        std::process::id(),
        std::thread::current().id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&home).expect("a home for the surface");
    processes::scratch_until_thread_exit(home.clone());
    let layout = resolute::storage::Layout::at(&home);
    let registry = resolute::daemon::registry::Registry::new(
        layout.root().to_path_buf(),
        resolute::daemon::perm::Broker::new(),
    );
    let mcp = Arc::new(resolute::mcp::listen::Control::new(
        registry.clone(),
        resolute::storage::Layout::at(&home),
        resolute::mcp::provider::Settings::default(),
        resolute::storage::perms::Policy::default(),
    ));
    let stores = Arc::new(resolute::storage::stores::Roots::under_home(&layout));
    stores.ensure().expect("the stores");
    let launch = resolute::daemon::browser::mint().expect("a launch token");
    let surface = Arc::new(resolute::daemon::browser::Surface {
        registry,
        mcp,
        stores,
        policy: resolute::storage::perms::Policy::default(),
        access: Arc::new(Access::new(launch.clone(), UNREACHED_GRACE)),
    });
    (surface, launch)
}

fn a_token(port: u16, launch: &str) -> String {
    let body = serde_json::json!({ "launch": launch }).to_string();
    let mut raw = format!(
        "POST /api/hello HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    raw.push_str(&body);
    let mut stream = TcpStream::connect((LOOPBACK, port)).expect("the dashboard is listening");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("a deadline");
    stream.write_all(raw.as_bytes()).expect("write");
    stream.flush().ok();
    let mut out = Vec::new();
    stream.read_to_end(&mut out).ok();
    let answered = String::from_utf8_lossy(&out).to_string();
    let hello: serde_json::Value = serde_json::from_str(answered.split_once("\r\n\r\n").unwrap().1).unwrap();
    let address = format!("127.0.0.1:{port}");
    dashboard_password::unlock(&address,&address,&hello);
    let at = answered
        .find("\"token\":\"")
        .unwrap_or_else(|| panic!("the daemon handed back no token: {answered}"));
    let tail = &answered[at + 9..];
    tail[..tail.find('"').expect("the token ends")].to_string()
}

fn an_open_stream(port: u16, token: &str) -> TcpStream {
    let raw = format!(
        "GET /api/stream HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
         X-Resolute-Token: {token}\r\n\r\n"
    );
    let mut stream = TcpStream::connect((LOOPBACK, port)).expect("the dashboard is listening");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("a deadline");
    stream.write_all(raw.as_bytes()).expect("write");
    stream.flush().ok();
    let mut head = [0u8; 64];
    let read = stream.read(&mut head).expect("the stream answers");
    let said = String::from_utf8_lossy(&head[..read]).to_string();
    assert!(said.contains("200 OK"), "the stream was refused: {said}");
    stream
}

#[test]
fn a_stream_whose_page_has_gone_frees_its_slot_without_waiting_for_a_write() {
    let (surface, launch) = a_surface();
    let server = dashboard::serve(LOOPBACK, Some(0), log(), Some(Arc::clone(&surface)))
        .expect("the dashboard serves");
    let token = a_token(server.port, &launch);
    let open = an_open_stream(server.port, &token);
    assert!(
        surface.access.find(&token).is_some(),
        "the daemon forgot a page that is reading its stream"
    );
    open.shutdown(std::net::Shutdown::Write)
        .expect("the page stops writing to its end of the stream");

    let started = Instant::now();
    let mut freed = None;
    while started.elapsed() < FOUND_BY_THE_LOOK {
        if surface.access.find(&token).is_none() {
            freed = Some(started.elapsed());
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if freed.is_none() {
        panic!(
            "the daemon went on holding a slot for a page that had stopped writing to it, \
             so a page that keeps dropping fills the ceiling and locks the operator \
             out of their own dashboard. A write into such a socket lands in the kernel \
             buffer and goes on succeeding until that buffer fills, so a daemon waiting \
             for one to fail holds the slot under no bound at all: the look that runs \
             every {LOOK_FOR_THE_PAGE:?} before each idle write is what finds it"
        )
    }
}

#[test]
fn a_page_renews_with_one_exchange_that_replaces_its_slot() {
    let source = read(DAEMON_TS);
    let renewed = body_after(&source, "export function renew(", DAEMON_TS);
    assert!(renewed.contains("launch?.length === 0 ? farewell().then(asking) : asking()"), "launch pages do not renew atomically while paired devices release their old slot: {renewed}");
    assert!(renewed.contains("if (renewing !== null) return renewing"), "concurrent renewals do not share one exchange: {renewed}");
    assert_eq!(renewed.matches("exchanging = ").count(), 1, "renewal has more than one exchange route: {renewed}");
    let exchange = body_after(&source, "async function exchange(", DAEMON_TS);
    assert!(exchange.contains("{ launch, token }"), "renewal does not present the page and spare together: {exchange}");
    let said_goodbye = body_after(&source, "export function farewell(", DAEMON_TS);
    assert!(
        said_goodbye.contains("Promise<void>"),
        "handing a session token back answers nothing, so nothing can wait for \
         it:\n{said_goodbye}"
    );
    assert!(
        said_goodbye.contains("return fetch('/api/bye'"),
        "handing a session token back does not hand back what the daemon says about \
         it:\n{said_goodbye}"
    );
    assert!(
        said_goodbye.contains("keepalive: true"),
        "a page closing hands its token back with a request the browser cancels as \
         it goes, so a closed tab holds its slot until the daemon reaps it"
    );
}

#[test]
fn control_an_exchange_without_its_page_token_is_not_an_atomic_replacement() {
    let without = "async function exchange() { return hello({ launch }) }";
    let found = body_after(without, "async function exchange(", "a page");
    assert!(!found.contains("{ launch, token }"), "the walk invented a page-token proof");
    assert!(found.contains("hello({ launch })"), "the walk cannot see the exchange it is pointed at: {found}");
}
