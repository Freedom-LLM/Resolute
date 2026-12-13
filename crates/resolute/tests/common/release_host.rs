#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[path = "ports.rs"]
mod ports;

pub fn absent_or_entries(dir: &Path) -> Vec<std::fs::DirEntry> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| entry.unwrap_or_else(|err| panic!("an entry of {} cannot be read, so the listing would not be the whole directory: {err}", dir.display())))
            .collect(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => panic!("{} cannot be listed, so nothing read out of it says what it holds: {err}", dir.display()),
    }
}

pub fn absent_or_read(path: &Path) -> String {
    match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => panic!("{} cannot be read, so nothing read out of it says what it does or does not hold: {err}", path.display()),
    }
}

const STAND_IN: &str = r#"import http.server, ssl, os, sys, threading, urllib.parse, json, uuid
work, cert, key, ready = sys.argv[1:5]
github, objects, plain, api = (int(port) for port in sys.argv[5:9])
tree = os.path.join(work, "tree")
lock = threading.Lock()
def note(origin, path, status, where=""):
    with lock:
        with open(os.path.join(work, "requests.log"), "a") as log:
            log.write(f"{origin} {status} {path} {where}\n")
def switched(name):
    return os.path.exists(os.path.join(work, name))
def tag_of(version):
    return version if version.startswith("v") else "v" + version
def asset(tag, name):
    if not tag or not name or tag in (".", "..") or name in (".", ".."):
        return None
    recorded = os.path.join(work, "api", "releases", tag + ".json")
    if os.path.isfile(recorded):
        with open(recorded) as source:
            if json.load(source).get("draft"): return None
    held = os.path.join(tree, tag, name)
    return held if os.path.isfile(held) else None
def asset_address(tag, name):
    token = str(uuid.uuid5(uuid.NAMESPACE_URL, tag + "/" + name))
    return '/github-production-release-asset/47/' + token + '?response-content-disposition=attachment%3B%20filename%3D' + urllib.parse.quote(name) + '&response-content-type=application%2Foctet-stream&sig=stand-in'
def asset_at(address):
    for tag in os.listdir(tree):
        folder = os.path.join(tree, tag)
        if not os.path.isdir(folder): continue
        for name in os.listdir(folder):
            if address == asset_address(tag, name): return asset(tag, name)
    return None
class GitHub(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def answer(self, status, where=None):
        self.send_response(status)
        if where: self.send_header("Location", where)
        self.send_header("Content-Length", "0")
        self.end_headers()
        note("github", self.path, status, where or "")
    def do_GET(self):
        parts = urllib.parse.urlsplit(self.path).path.split("/")
        if switched("unpublished"):
            return self.answer(404)
        if switched("redirect-hops"):
            with open(os.path.join(work, "latest")) as named: latest = named.read().strip()
            with open(os.path.join(work, "redirect-hops")) as named: mode = named.read().strip()
            step = int(self.path.rsplit('/', 1)[-1]) if self.path.startswith('/hop/') else 0
            where = f"https://127.0.0.1:{objects}" + asset_address(tag_of(latest), 'latest.txt') if mode == 'five' and step == 4 else f"https://127.0.0.1:{github}/hop/{step + 1}"
            return self.answer(302, where)
        if len(parts) == 5 and parts[1:4] == ["releases", "latest", "download"]:
            with open(os.path.join(work, "latest")) as named: latest = named.read().strip()
            return self.answer(302, f"https://127.0.0.1:{github}/releases/download/{tag_of(latest)}/{parts[4]}")
        if len(parts) == 5 and parts[1:3] == ["releases", "download"] and parts[4] == "latest.txt" and switched("latest-without-latest-txt"):
            return self.answer(404)
        if len(parts) == 5 and parts[1:3] == ["releases", "download"] and asset(parts[3], parts[4]):
            if switched("redirect-loop"):
                return self.answer(302, f"https://127.0.0.1:{github}{self.path}")
            if switched("redirect-relative"):
                return self.answer(302, f"/releases/hop/{parts[3]}/{parts[4]}")
            if switched("redirect-off-https"):
                return self.answer(302, f"http://127.0.0.1:{plain}/objects/{parts[3]}/{parts[4]}")
            return self.answer(302, f"https://127.0.0.1:{objects}" + asset_address(parts[3], parts[4]))
        if len(parts) == 5 and parts[1:3] == ["releases", "hop"] and asset(parts[3], parts[4]):
            return self.answer(302, f"https://127.0.0.1:{objects}" + asset_address(parts[3], parts[4]))
        self.answer(404)
class Objects(http.server.BaseHTTPRequestHandler):
    origin = "objects"
    def log_message(self, *a): pass
    def do_GET(self):
        parts = urllib.parse.urlsplit(self.path).path.split("/")
        held = (asset(parts[2], parts[3]) if len(parts) == 4 and parts[1] == "objects" else None) if self.origin == "plain" else asset_at(self.path)
        if not held:
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return note(self.origin, self.path, 404)
        with open(held, "rb") as source: body = source.read()
        self.send_response(200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
        note(self.origin, self.path, 200)
class Plain(Objects):
    origin = "plain"
api_dir = os.path.join(work, "api")
def release_file(tag):
    return os.path.join(api_dir, "releases", tag + ".json")
def read_release(tag):
    held = release_file(tag)
    if not os.path.isfile(held): return None
    with open(held) as source: return json.load(source)
def write_release(release):
    os.makedirs(os.path.join(api_dir, "releases"), exist_ok=True)
    with open(release_file(release["tag_name"]), "w") as out: json.dump(release, out)
def release_by_id(number):
    folder = os.path.join(api_dir, "releases")
    for name in (os.listdir(folder) if os.path.isdir(folder) else []):
        with open(os.path.join(folder, name)) as source: release = json.load(source)
        if release["id"] == number: return release
    return None
def next_id():
    os.makedirs(api_dir, exist_ok=True)
    counter = os.path.join(api_dir, "next-id")
    number = int(open(counter).read()) if os.path.exists(counter) else 1000
    with open(counter, "w") as out: out.write(str(number + 1))
    return number
class Api(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def answer(self, status, body=None):
        data = b"" if body is None else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
        with lock:
            with open(os.path.join(work, "api-requests.log"), "a") as log:
                log.write(json.dumps({"method": self.command, "path": self.path, "status": status, "authorization": self.headers.get("Authorization", ""), "accept": self.headers.get("Accept", ""), "content_type": self.headers.get("Content-Type", ""), "sent": self.sent}) + "\n")
    def body(self):
        size = int(self.headers.get("Content-Length", "0") or "0")
        return self.rfile.read(size) if size else b""
    def described(self, release):
        shown = dict(release)
        shown["upload_url"] = f"https://127.0.0.1:{api}/uploads/repos/{release['repository']}/releases/{release['id']}/assets{{?name,label}}"
        if switched("upload-over-http"):
            shown["upload_url"] = shown["upload_url"].replace("https://", "http://", 1)
        shown["html_url"] = f"https://github.com/{release['repository']}/releases/tag/" + (f"untagged-{release['id']}" if release.get("draft") else release["tag_name"])
        return shown
    def flip_latest(self, release):
        if release["make_latest"] == "true" and not release.get("draft"):
            tag = release["tag_name"]
            with open(os.path.join(work, "latest"), "w") as out: out.write(tag[1:] if tag.startswith("v") else tag)
    def all_releases(self):
        folder = os.path.join(api_dir, "releases")
        found = []
        for name in sorted(os.listdir(folder) if os.path.isdir(folder) else []):
            with open(os.path.join(folder, name)) as source: found.append(json.load(source))
        return found
    def asset_by_id(self, number):
        for release in self.all_releases():
            for asset in release["assets"]:
                if asset["id"] == number: return release, asset
        return None, None
    def handle_any(self):
        self.sent = None
        split = urllib.parse.urlsplit(self.path)
        parts = split.path.split("/")
        data = self.body()
        if self.command == "POST" and len(parts) == 8 and parts[1] == "uploads" and parts[5] == "releases" and parts[7] == "assets":
            release = release_by_id(int(parts[6]))
            name = urllib.parse.parse_qs(split.query).get("name", [""])[0]
            if release is None or not name or "/" in name: return self.answer(404, {"message": "Not Found"})
            if switched("rename-special-characters"): name = name.replace("~", ".")
            if switched("hold-uploads"):
                while not switched("release-uploads"): threading.Event().wait(0.05)
            failing = os.path.join(work, "fail-upload-of")
            if os.path.exists(failing) and open(failing).read().strip() == name:
                self.sent = name
                return self.answer(500, {"message": "Server Error"})
            if any(asset["name"] == name for asset in release["assets"]):
                return self.answer(422, {"message": "Validation Failed", "errors": [{"resource": "ReleaseAsset", "code": "already_exists", "field": "name"}]})
            folder = os.path.join(tree, release["tag_name"])
            os.makedirs(folder, exist_ok=True)
            with open(os.path.join(folder, name), "wb") as out: out.write(data)
            asset = {"id": next_id(), "name": name, "size": len(data)}
            release["assets"].append(asset)
            write_release(release)
            self.sent = name
            return self.answer(201, asset)
        if len(parts) < 4 or parts[1] != "repos": return self.answer(404, {"message": "Not Found"})
        repository = parts[2] + "/" + parts[3]
        rest = parts[4:]
        if self.command == "GET" and rest[:3] == ["git", "ref", "tags"] and len(rest) == 4:
            tags = open(os.path.join(work, "api-tags")).read().split() if os.path.exists(os.path.join(work, "api-tags")) else []
            if rest[3] in tags: return self.answer(200, {"ref": "refs/tags/" + rest[3]})
            return self.answer(404, {"message": "Not Found"})
        if self.command == "GET" and rest[:2] == ["releases", "tags"] and len(rest) == 3:
            release = read_release(rest[2])
            if release is None or release.get("draft"): return self.answer(404, {"message": "Not Found"})
            return self.answer(200, self.described(release))
        if self.command == "GET" and rest == ["releases"]:
            return self.answer(200, [self.described(release) for release in self.all_releases()])
        if self.command == "POST" and rest == ["releases"]:
            asked = json.loads(data or b"{}")
            self.sent = asked
            tag = asked.get("tag_name", "")
            if not tag: return self.answer(422, {"message": "Validation Failed"})
            if read_release(tag) is not None:
                return self.answer(422, {"message": "Validation Failed", "errors": [{"resource": "Release", "code": "already_exists", "field": "tag_name"}]})
            release = {"id": next_id(), "tag_name": tag, "name": asked.get("name", ""), "make_latest": asked.get("make_latest", "true"), "draft": bool(asked.get("draft", False)), "repository": repository, "assets": []}
            write_release(release)
            self.flip_latest(release)
            return self.answer(201, self.described(release))
        if self.command == "PATCH" and rest[:1] == ["releases"] and len(rest) == 2 and rest[1].isdigit():
            release = release_by_id(int(rest[1]))
            if release is None: return self.answer(404, {"message": "Not Found"})
            asked = json.loads(data or b"{}")
            self.sent = asked
            if "draft" in asked: release["draft"] = bool(asked["draft"])
            if "make_latest" in asked: release["make_latest"] = asked["make_latest"]
            write_release(release)
            self.flip_latest(release)
            return self.answer(200, self.described(release))
        if self.command == "DELETE" and rest[:1] == ["releases"] and len(rest) == 2 and rest[1].isdigit():
            release = release_by_id(int(rest[1]))
            if release is None: return self.answer(404, {"message": "Not Found"})
            os.remove(release_file(release["tag_name"]))
            return self.answer(204)
        if self.command == "PATCH" and rest[:2] == ["releases", "assets"] and len(rest) == 3:
            release, asset = self.asset_by_id(int(rest[2]))
            if release is None: return self.answer(404, {"message": "Not Found"})
            asked = json.loads(data or b"{}")
            self.sent = asked
            renamed = asked.get("name", asset["name"])
            if renamed != asset["name"] and any(other["name"] == renamed for other in release["assets"]):
                return self.answer(422, {"message": "Validation Failed", "errors": [{"resource": "ReleaseAsset", "code": "already_exists", "field": "name"}]})
            os.replace(os.path.join(tree, release["tag_name"], asset["name"]), os.path.join(tree, release["tag_name"], renamed))
            asset["name"] = renamed
            write_release(release)
            return self.answer(200, asset)
        if self.command == "DELETE" and rest[:2] == ["releases", "assets"] and len(rest) == 3:
            release, gone = self.asset_by_id(int(rest[2]))
            if release is None: return self.answer(404, {"message": "Not Found"})
            release["assets"] = [asset for asset in release["assets"] if asset["id"] != gone["id"]]
            write_release(release)
            held = os.path.join(tree, release["tag_name"], gone["name"])
            if os.path.exists(held): os.remove(held)
            return self.answer(204)
        self.answer(404, {"message": "Not Found"})
    def do_GET(self): self.handle_any()
    def do_POST(self): self.handle_any()
    def do_DELETE(self): self.handle_any()
    def do_PATCH(self): self.handle_any()
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(cert, key)
def server(handler, port, tls):
    httpd = http.server.ThreadingHTTPServer(("127.0.0.1", port), handler)
    if tls: httpd.socket = context.wrap_socket(httpd.socket, server_side=True)
    return httpd
running = [server(GitHub, github, True), server(Objects, objects, True), server(Plain, plain, False), server(Api, api, True)]
for each in running[1:]:
    threading.Thread(target=each.serve_forever, daemon=True).start()
open(ready, "w").close()
running[0].serve_forever()
"#;

pub struct ReleaseHost {
    work: PathBuf,
    github: u16,
    objects: u16,
    plain: u16,
    api: u16,
    child: Child,
}

fn run(command: &mut Command) -> (bool, String) {
    let out = command.output().expect("the command did not run");
    let mut all = String::from_utf8_lossy(&out.stdout).into_owned();
    all.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), all)
}

fn answers(port: u16) -> bool {
    std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
}

enum Gone {
    Exited(String),
    Silent(String),
}

fn came_up(child: &mut Child, ready: &Path, noise: &Path, ports: [u16; 4]) -> Result<(), Gone> {
    let budget = Duration::from_secs(30);
    let deadline = Instant::now() + budget;
    let said = || {
        std::fs::read_to_string(noise)
            .unwrap_or_else(|err| format!("<the capture file at {} is unreadable: {err}>", noise.display()))
    };
    while Instant::now() < deadline {
        if ready.exists() && ports.iter().all(|port| answers(*port)) {
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(Gone::Exited(format!("exit {status}: {}", said().trim())));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(Gone::Silent(format!(
        "after {}s the release stand-in {} reported itself listening, the ports {:?} answer {:?}, and it wrote: {}",
        budget.as_secs(),
        if ready.exists() { "has" } else { "has not" },
        ports,
        ports.map(answers),
        match said().trim() {
            "" => "nothing".to_string(),
            words => words.to_string(),
        }
    )))
}

impl ReleaseHost {
    pub fn serve(work: &Path) -> ReleaseHost {
        let _ = std::fs::remove_dir_all(work);
        std::fs::create_dir_all(work.join("tree")).expect("the stand-in's release tree");
        let cert = work.join("cert.pem");
        let key = work.join("key.pem");
        let (ok, out) = run(Command::new("openssl").args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=127.0.0.1",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-keyout",
            key.to_str().unwrap(),
            "-out",
            cert.to_str().unwrap(),
        ]));
        assert!(ok, "could not make a certificate for the release stand-in: {out}");
        std::fs::write(work.join("wgetrc"), format!("ca_certificate = {}\n", cert.display()))
            .expect("a wgetrc trusting the stand-in");
        std::fs::write(work.join("latest"), "").expect("the stand-in's latest");
        let script = work.join("github.py");
        std::fs::write(&script, STAND_IN).expect("the stand-in's script");
        let ready = work.join("serve.ready");
        assert!(
            !ready.exists(),
            "a marker at {} survived the stand-in's fresh directory, and the wait would read it as a server already up",
            ready.display()
        );
        let noise = work.join("serve.err");
        let mut lost = Vec::new();
        for _ in 0..3 {
            let spoken = std::fs::File::create(&noise).expect("the stand-in's log is unwritable");
            let mut reserved = ports::Held::take(4);
            let (github, objects, plain, api) = (reserved.ports()[0], reserved.ports()[1], reserved.ports()[2], reserved.ports()[3]);
            reserved.release();
            let mut child = Command::new("python3")
                .arg(&script)
                .arg(work)
                .arg(&cert)
                .arg(&key)
                .arg(&ready)
                .args([github, objects, plain, api].map(|port| port.to_string()))
                .stdout(Stdio::null())
                .stderr(Stdio::from(spoken))
                .spawn()
                .expect("python3 did not run to stand in for GitHub");
            match came_up(&mut child, &ready, &noise, [github, objects, plain, api]) {
                Ok(()) => {
                    return ReleaseHost {
                        work: work.to_path_buf(),
                        github,
                        objects,
                        plain,
                        api,
                        child,
                    };
                }
                Err(Gone::Exited(said)) => {
                    let _ = std::fs::remove_file(&ready);
                    lost.push(said);
                }
                Err(Gone::Silent(said)) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("{said}");
                }
            }
        }
        panic!(
            "the release stand-in exited before it was listening three times, each on ports freshly held and released, and it wrote:\n{}",
            lost.join("\n---\n")
        );
    }

    pub fn base_url(&self) -> String {
        format!("https://127.0.0.1:{}/releases", self.github)
    }

    pub fn objects_origin(&self) -> String {
        format!("https://127.0.0.1:{}", self.objects)
    }

    pub fn plain_origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.plain)
    }

    pub fn api_url(&self) -> String {
        format!("https://127.0.0.1:{}", self.api)
    }

    pub fn tag_is_pushed(&self, tag: &str) {
        let tags = self.work.join("api-tags");
        let mut held = absent_or_read(&tags);
        held.push_str(tag);
        held.push('\n');
        std::fs::write(&tags, held).expect("the stand-in's pushed tags");
    }

    pub fn holds_uploads(&self, on: bool) {
        self.switch("hold-uploads", on);
    }

    pub fn lets_uploads_go(&self) {
        self.switch("release-uploads", true);
    }

    pub fn fails_the_upload_of(&self, name: &str) {
        std::fs::write(self.work.join("fail-upload-of"), name).expect("the stand-in's failing upload");
    }

    pub fn latest(&self) -> String {
        absent_or_read(&self.work.join("latest")).trim().to_string()
    }

    pub fn releases_recorded(&self) -> Vec<serde_json::Value> {
        let folder = self.work.join("api/releases");
        let mut found: Vec<serde_json::Value> = absent_or_entries(&folder)
            .into_iter()
            .map(|entry| serde_json::from_str(&std::fs::read_to_string(entry.path()).expect("a recorded release")).expect("a recorded release is JSON"))
            .collect();
        found.sort_by_key(|release: &serde_json::Value| release["id"].as_i64());
        found
    }

    pub fn uploads_over_http(&self, on: bool) {
        self.switch("upload-over-http", on);
    }

    pub fn renames_special_characters(&self, on: bool) {
        self.switch("rename-special-characters", on);
    }

    pub fn api_requests(&self) -> Vec<serde_json::Value> {
        match std::fs::read_to_string(self.work.join("api-requests.log")) {
            Ok(log) => log
                .lines()
                .map(|line| serde_json::from_str(line).expect("the API stand-in logs one JSON object per line"))
                .collect(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(err) => panic!("the API stand-in's request log cannot be read: {err}"),
        }
    }

    pub fn release_assets(&self, tag: &str) -> Vec<String> {
        let mut names: Vec<String> = absent_or_entries(&self.work.join("tree").join(tag))
            .into_iter()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    pub fn cert(&self) -> PathBuf {
        self.work.join("cert.pem")
    }

    pub fn trusted_by(&self, command: &mut Command) {
        command
            .env("CURL_CA_BUNDLE", self.cert())
            .env("SSL_CERT_FILE", self.cert())
            .env("WGETRC", self.work.join("wgetrc"));
    }

    pub fn attach(&self, release: &Path) {
        let tag = release
            .file_name()
            .and_then(|name| name.to_str())
            .expect("a release folder named for its tag")
            .to_string();
        assert!(
            tag.starts_with('v'),
            "{} is not named v<version>, and a GitHub release is a tag v<version> with assets attached",
            release.display()
        );
        let into = self.work.join("tree").join(&tag);
        let _ = std::fs::remove_dir_all(&into);
        std::fs::create_dir_all(&into).expect("the stand-in's copy of a release");
        let mut attached = 0;
        for entry in std::fs::read_dir(release).expect("the release folder reads") {
            let entry = entry.expect("an entry of the release folder reads");
            let path = entry.path();
            assert!(
                path.is_file(),
                "{} holds {}, which is not a file, and a GitHub release's assets are a flat list with no folders",
                release.display(),
                path.display()
            );
            std::fs::copy(&path, into.join(entry.file_name())).expect("an asset copied into the stand-in");
            attached += 1;
        }
        assert!(attached > 0, "{} holds no assets to attach", release.display());
    }

    pub fn latest_is(&self, version: &str) {
        std::fs::write(self.work.join("latest"), format!("{version}\n")).expect("the stand-in's latest");
    }

    pub fn redirects_off_https(&self, on: bool) {
        self.switch("redirect-off-https", on);
    }

    pub fn unpublished(&self, on: bool) {
        self.switch("unpublished", on);
    }

    pub fn latest_without_latest_txt(&self, on: bool) {
        self.switch("latest-without-latest-txt", on);
    }

    pub fn redirects_relatively(&self, on: bool) {
        self.switch("redirect-relative", on);
    }

    pub fn redirects_for_ever(&self, on: bool) {
        self.switch("redirect-loop", on);
    }

    fn switch(&self, name: &str, on: bool) {
        let flag = self.work.join(name);
        if on {
            std::fs::write(&flag, "").expect("a stand-in switch");
        } else {
            let _ = std::fs::remove_file(&flag);
        }
        assert_eq!(flag.exists(), on, "the stand-in switch {name} did not take");
    }

    pub fn requests(&self) -> Vec<String> {
        match std::fs::read_to_string(self.work.join("requests.log")) {
            Ok(log) => log.lines().map(str::to_string).collect(),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(err) => panic!("the stand-in's request log cannot be read: {err}"),
        }
    }

    pub fn served_plain(&self) -> bool {
        self.requests().iter().any(|line| line.starts_with("plain "))
    }

    pub fn asked_for(&self, path: &str) -> bool {
        self.requests()
            .iter()
            .any(|line| line.split(' ').nth(2) == Some(path))
    }
}

impl Drop for ReleaseHost {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.work);
    }
}
