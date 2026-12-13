import base64, http.server, json, os, pathlib, socket, struct, subprocess, sys, tempfile, threading, time, urllib.request
BIN = sys.argv[1]


class WS:
    def __init__(self, url):
        rest = url.split("://", 1)[1]
        hostport, path = rest.split("/", 1)
        path = "/" + path
        host, port = hostport.split(":")
        self.sock = socket.create_connection((host, int(port)), timeout=30)
        key = base64.b64encode(os.urandom(16)).decode()
        req = (f"GET {path} HTTP/1.1\r\nHost: {hostport}\r\nUpgrade: websocket\r\n"
               f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n"
               f"Sec-WebSocket-Version: 13\r\n\r\n")
        self.sock.sendall(req.encode())
        buf = b""
        for _ in range(200):
            if b"\r\n\r\n" in buf:
                break
            buf += self.sock.recv(4096)
        self.buf = buf.split(b"\r\n\r\n", 1)[1]

    def send(self, text):
        payload = text.encode()
        header = bytearray([0x81])
        n = len(payload)
        mask = os.urandom(4)
        if n < 126:
            header.append(0x80 | n)
        elif n < 65536:
            header.append(0x80 | 126)
            header += struct.pack(">H", n)
        else:
            header.append(0x80 | 127)
            header += struct.pack(">Q", n)
        header += mask
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        self.sock.sendall(bytes(header) + masked)

    def _read(self, n):
        for _ in range(100000):
            if len(self.buf) >= n:
                break
            chunk = self.sock.recv(1 << 20)
            if not chunk:
                raise EOFError
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def recv(self):
        for _ in range(10000):
            b0, b1 = self._read(2)
            opcode = b0 & 0x0F
            length = b1 & 0x7F
            if length == 126:
                length = struct.unpack(">H", self._read(2))[0]
            elif length == 127:
                length = struct.unpack(">Q", self._read(8))[0]
            data = self._read(length)
            if opcode == 1:
                return data.decode()
            if opcode == 8:
                raise EOFError
        raise SystemExit("no text frame arrived")


class CDP:
    def __init__(self, ws):
        self.ws = ws
        self.n = 0

    def call(self, method, params=None):
        self.n += 1
        self.ws.send(json.dumps({"id": self.n, "method": method, "params": params or {}}))
        for _ in range(10000):
            msg = json.loads(self.ws.recv())
            if msg.get("id") == self.n:
                if "error" in msg:
                    raise SystemExit(f"{method}: {msg['error']}")
                return msg.get("result", {})
        raise SystemExit(f"{method}: no answer")




import hashlib, shutil, sqlite3
from cdp_launch import launch as launch_browser, close as close_browser

root = pathlib.Path(tempfile.mkdtemp(prefix="page-scale-", dir=os.environ.get("RESOLUTE_GATE_SCRATCH")))
ONLY = sys.argv[2].split(",") if len(sys.argv) > 2 else None
SCALE = float(os.environ.get("SCALE", "1"))
home = root / "home"; project = root / "project"; home.mkdir(); project.mkdir()
lock = threading.Lock()

def n(count):
    return max(1, int(count * SCALE))

def wait(pred, what, seconds=15):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        v = pred()
        if v: return v
        time.sleep(0.05)
    raise AssertionError(what)

class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self): self.answer({"data": [{"id": "test/model"}]})
    def answer(self, value):
        body = json.dumps(value).encode()
        try:
            self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError): pass
    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if req.get("stream"):
            body = ("data: " + json.dumps({"choices": [{"index": 0, "delta": {"role": "assistant", "content": "done"}}]}) + "\n\ndata: " + json.dumps({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}) + "\n\ndata: [DONE]\n\n").encode()
            try:
                self.send_response(200); self.send_header("Content-Type", "text/event-stream"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError): pass
        else:
            self.answer({"choices": [{"message": {"role": "assistant", "content": "done"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 10, "completion_tokens": 10}})

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider); threading.Thread(target=server.serve_forever, daemon=True).start()
(home / "config.toml").write_text('[dashboard]\nenabled=true\n[daemon]\nshutdown_grace_secs=1\n[model]\nbackend="custom"\nid="test/model"\nbase_url="http://127.0.0.1:%d/v1"\napi_key="test-key-unique-token"\n' % server.server_port)
out = open(root / "daemon-output.log", "w")
daemon = subprocess.Popen([BIN, "daemon", "start"], cwd=project, env=dict(os.environ, RESOLUTE_HOME=str(home)), stdin=subprocess.DEVNULL, stdout=out, stderr=out)

class Wire:
    def __init__(self):
        self.frames = []
        self.sock = socket.socket(socket.AF_UNIX); self.sock.connect(str(home / "resolute.sock"))
        threading.Thread(target=self.read, daemon=True).start()
    def read(self):
        try:
            for line in self.sock.makefile():
                self.frames.append(json.loads(line))
        except (ValueError, OSError): pass
    def send(self, m): self.sock.sendall((json.dumps(m) + "\n").encode())
    def request(self, m):
        at = len(self.frames); self.send(m)
        return wait(lambda: next((f for f in self.frames[at:] if f.get("type") in ["reply", "error"]), None), "no answer to " + m["type"], 120)

def store(op, which, action, **args):
    return (op.request({"type": "store", "store": which, "action": action, "args": args}).get("data") or {})

NOW = int(time.time())

def iso(at):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(at))

def write_session(sid, events, state="completed"):
    d = home / "sessions" / sid; d.mkdir(parents=True)
    with open(d / "events.jsonl", "w") as f:
        for e in events: f.write(json.dumps(e) + "\n")
    (d / "meta.json").write_text(json.dumps({"last_seq": len(events) - 1, "log_version": 1, "model_id": "test/model", "project_path": events[0]["payload"]["project_path"], "session_id": sid, "state": state}))

def turn(sid, seq, at, text, result=None):
    call = "c%d" % seq
    out = [
        {"payload": {"from_state": "waiting_user_input", "reason": "user_responded", "to_state": "running"}, "seq": seq, "session": sid, "ts": iso(at), "type": "session_state_change"},
        {"payload": {"content": text, "storage": "inline"}, "seq": seq + 1, "session": sid, "ts": iso(at), "type": "user_msg"},
        {"license_class": "proprietary", "model_id": "test/model", "payload": {"finish_reason": "tool_calls", "latency_ms": 1, "storage": "inline", "tool_calls": [{"args": {"path": "x.txt"}, "call_id": call, "tool": "Read"}], "turn": 1}, "seq": seq + 2, "session": sid, "ts": iso(at), "type": "model_turn"},
        {"action_class": "evidence", "payload": {"args": {"path": "x.txt"}, "budget_remaining": {"session": 499, "turn": 19}, "call_id": call, "tool": "Read"}, "seq": seq + 3, "session": sid, "ts": iso(at), "type": "tool_call"},
        {"action_class": "evidence", "payload": {"call_id": call, "duration_ms": 0, "result": {"content": result if result is not None else "line of x", "file_size": 9, "is_binary": False, "total_lines": 1, "truncated": False}, "storage": "inline", "success": True, "tool": "Read"}, "seq": seq + 4, "session": sid, "ts": iso(at), "type": "tool_result"},
        {"license_class": "proprietary", "model_id": "test/model", "payload": {"content": "answer to " + text, "finish_reason": "stop", "latency_ms": 1, "storage": "inline", "turn": 2}, "seq": seq + 5, "session": sid, "ts": iso(at), "type": "model_turn"},
        {"payload": {"from_state": "running", "reason": "waiting_for_user", "to_state": "waiting_user_input"}, "seq": seq + 6, "session": sid, "ts": iso(at), "type": "session_state_change"},
    ]
    return out

def opening(sid, at, where):
    return [
        {"payload": {"config_snapshot": {"default_mode": "none", "model_max_retries": 3, "model_timeout_sec": 60, "sandbox": True}, "model_id": "test/model", "pid": 1, "project_path": where}, "seq": 0, "session": sid, "ts": iso(at), "type": "session_start"},
        {"payload": {"from_state": "created", "reason": "operator_initiated", "to_state": "running"}, "seq": 1, "session": sid, "ts": iso(at), "type": "session_state_change"},
        {"payload": {"from_state": "running", "reason": "waiting_for_user", "to_state": "waiting_user_input"}, "seq": 2, "session": sid, "ts": iso(at), "type": "session_state_change"},
    ]

def closing(sid, seq, at):
    return [{"payload": {"from_state": "waiting_user_input", "reason": "operator_ended", "to_state": "completed"}, "seq": seq, "session": sid, "ts": iso(at), "type": "session_state_change"}]

projects = []
def seed(op):
    t0 = time.monotonic()
    for i in range(50):
        p = root / "projects" / ("project-%02d" % i); p.mkdir(parents=True); projects.append(str(p))
        made = op.request({"type": "project.create", "path": str(p)})
        if made.get("type") != "reply": raise RuntimeError("the folder %s was not made a project: %s" % (p, made))
    for i in range(n(5000)):
        sid = "s_" + hashlib.md5(b"scale%d" % i).hexdigest()
        at = NOW - 86400 * 30 + i * 300
        ev = opening(sid, at, projects[i % 50]) + turn(sid, 3, at + 5, "question %d" % i)
        write_session(sid, ev + closing(sid, len(ev), at + 10))
    big = "s_" + hashlib.md5(b"big").hexdigest()
    ev = opening(big, NOW - 3600, projects[0])
    seq = 3; k = 0
    while len(ev) < n(50000):
        ev += turn(big, seq, NOW - 3600 + k, "big question %d" % k); seq += 7; k += 1
    ev += turn(big, seq, NOW - 70, "the five megabyte question", "Z" * (5 * 1024 * 1024)); seq += 7
    ev += turn(big, seq, NOW - 60, "the last big question")
    write_session(big, ev + closing(big, seq + 7, NOW - 50))
    notes = home / "notes"
    for i in range(n(10000)):
        folder = notes / ("folder-%02d" % (i % 20)) if i % 10 == 0 else notes
        folder.mkdir(parents=True, exist_ok=True)
        (folder / ("note %05d.md" % i)).write_text(("# note %d\n\n" % i) + ("words of the note body. " * 40))
    store(op, "prompts", "create", name="seed prompt", body="seed body")
    store(op, "automations", "create", name="seed automation", cron="0 3 * * *", instructions="seed", delivery="dashboard")
    store(op, "schedule", "create", title="every day for ten years", starts_at=NOW - 10 * 365 * 86400, duration_secs=1800, repeat="daily")
    found = [p for p in home.rglob("*.db")] + [p for p in home.rglob("*.sqlite")]
    dbs = {p.parent.name: p for p in found}
    with sqlite3.connect(str(dbs["prompts"])) as c:
        c.executemany("INSERT INTO prompts (name, category, body, description, icon, color, favorite, uses, created_at, updated_at) SELECT ?, ?, body || ?, description, icon, color, 0, ?, created_at, updated_at FROM prompts WHERE name = 'seed prompt'",
            [("prompt %04d" % i, "category %02d" % (i % 40), " %d" % i, i % 7) for i in range(n(2000))])
    with sqlite3.connect(str(dbs["automations"])) as c:
        c.executemany("INSERT INTO automations (name, description, icon, color, enabled, cron, instructions, delivery, destination, mode, created_at, updated_at) SELECT ?, description, icon, color, 0, cron, instructions, delivery, destination, mode, created_at, updated_at FROM automations WHERE name = 'seed automation'",
            [("automation %03d" % i,) for i in range(n(500))])
        ids = [r[0] for r in c.execute("SELECT id FROM automations")]
        c.executemany("INSERT INTO runs (automation_id, started_at, finished_at, state, detail, result_path, was_test) VALUES (?, ?, ?, 'delivered', 'ran', '', 0)",
            [(a, NOW - 86400 * r - a, NOW - 86400 * r - a + 30) for a in ids for r in range(200)])
    shipped = pathlib.Path(__file__).resolve().parent.parent / "assets" / "modes" / "deep-reasoning"
    for i in range(n(100)):
        m = home / "models" / "scale" / ("model-%03d" % i); m.mkdir(parents=True)
        (m / "manifest.toml").write_text('[model]\nid = "scale/model-%03d"\nname = "Scale Model %03d"\nbackend = "openai_compat"\nlicense_class = "proprietary"\n\n[connection]\nconfig_key = "custom"\n\n[context]\nwindow = 128000\n\n[capabilities]\ninstruction_tier = "medium"\n\n[fallback]\nchain = []\nretry_before_fallback = true\nmax_retries = 3\n' % (i, i))
        a = home / "agents" / ("scaleagent%03d" % i); a.mkdir(parents=True)
        (a / "resolute.toml").write_text('[agent]\nname = "scaleagent%03d"\nversion = "1.0.0"\nlicense = "AGPL-3.0"\nsummary = "Scale."\n[identity]\nrole = "a scale one"\npersona = "It works."\n[memory]\nscope = "agent"\n[schedule]\ntype = "event-driven"\n' % i)
        shutil.copytree(shipped, home / "modes" / ("scalemode%03d" % i))
        mf = home / "modes" / ("scalemode%03d" % i) / "resolute.toml"
        mf.write_text(mf.read_text().replace('name = "deep-reasoning"', 'name = "scalemode%03d"' % i, 1))
    op.request({"type": "session.rename", "session_id": big, "label": "big"})
    return dict(seed_secs=round(time.monotonic() - t0, 1), dbs=sorted(dbs), big=big)

PROBE_JS = r'''(() => {
  window.__long = []; window.__calls = [];
  try { new PerformanceObserver(l => { for (const e of l.getEntries()) window.__long.push(Math.round(e.duration)) }).observe({type: 'longtask', buffered: true}) } catch (e) {}
  const real = window.fetch;
  window.__timed = [];
  window.fetch = (u, i) => { const b = String((i && i.body) || '').slice(0, 90); window.__calls.push(b); const t0 = performance.now(); const p = real(u, i); p.then(r => window.__timed.push({b, ms: Math.round(performance.now() - t0), status: r.status}), e => window.__timed.push({b, ms: Math.round(performance.now() - t0), status: String(e)})); return p };
})()'''

USER_PASSWORD = "page-scale-user-password-5521"
GIVE_THE_USER_PASSWORD_JS = """(() => {
  const form = document.querySelector('.userPassword__form');
  if (!form) return 'no form';
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
  for (const field of form.querySelectorAll('input[type=password]')) {
    set.call(field, %s);
    field.dispatchEvent(new Event('input', { bubbles: true }));
  }
  const button = form.querySelector('button.btn--save');
  if (!button || button.disabled) return 'not ready';
  button.click();
  return 'given';
})()""" % json.dumps(USER_PASSWORD)

class Page:
    def __init__(self):
        self.proc, page, self.port = launch_browser(root / "chrome", root / "chromium.log")
        self.cdp = CDP(WS(page["webSocketDebuggerUrl"])); self.cdp.call("Page.enable"); self.cdp.call("Runtime.enable")
        self.cdp.call("Page.addScriptToEvaluateOnNewDocument", {"source": PROBE_JS})
    def js(self, expr, timeout=None):
        r = self.cdp.call("Runtime.evaluate", {"expression": expr, "returnByValue": True, "awaitPromise": True})
        return r.get("result", {}).get("value")
    def open(self, url):
        if "#t=" in url and OPERATOR:
            url = OPERATOR[0].request({"type": "dashboard"})["data"]["url"]
        self.cdp.call("Page.navigate", {"url": "about:blank"}); time.sleep(0.3)
        t0 = time.monotonic()
        self.cdp.call("Page.navigate", {"url": url})
        given = [0.0]
        def connected_or_password_given():
            if self.js("!!document.querySelector('[data-connection=connected]')"): return True
            if time.monotonic() - given[0] > 2.0 and self.js(GIVE_THE_USER_PASSWORD_JS) == "given": given[0] = time.monotonic()
            return False
        wait(connected_or_password_given, "never connected", 120)
        return time.monotonic() - t0
    def heap(self):
        self.cdp.call("HeapProfiler.collectGarbage")
        return round(self.cdp.call("Runtime.getHeapUsage").get("usedSize", 0) / 1e6, 1)

def timed(page, act, done, seconds=120):
    page.js("window.__long = []; window.__calls = []; 0")
    t0 = time.monotonic(); act()
    ok = True
    try: wait(lambda: page.js(done), "never done", seconds)
    except AssertionError: ok = False
    took = round(time.monotonic() - t0, 2)
    time.sleep(1.0)
    longs = page.js("window.__long") or []
    return dict(ok=ok, secs=took, longest_task_ms=max(longs or [0]), long_tasks=len(longs), heap_mb=page.heap(), calls=len(page.js("window.__calls") or []))

def click_text(page, sel, text):
    return page.js("(() => { const b = [...document.querySelectorAll(%s)].find(b => b.textContent.trim() === %s); if (!b) return 'none'; b.click(); return 'clicked'; })()" % (json.dumps(sel), json.dumps(text)))

results = {}
OPERATOR = []
page = None
op = None
url = None

def open_big():
    return page.js("(() => { const b = [...document.querySelectorAll('button.sessionItem')].find(b => b.textContent.trim().startsWith('big')); if (b) b.click(); return !!b; })()")

def s_surfaces():
    t0 = time.monotonic(); page.open(url)
    results["load"] = timed(page, lambda: None, "document.querySelectorAll('button.sessionItem').length > 0")
    results["load"]["connect_secs"] = round(time.monotonic() - t0, 2)
    results["load"]["rows"] = page.js("document.querySelectorAll('button.sessionItem').length")
    results["load"]["nodes"] = page.js("document.getElementsByTagName('*').length")
    more = lambda scope: page.js("(() => { const b = [...document.querySelectorAll('" + scope + " button')].find(b => /^show [0-9,]+ more$/.test(b.textContent.trim())); if (!b) return 'none'; b.click(); return 'clicked'; })()")
    results["load"]["more"] = more(".rail__list"); time.sleep(2)
    results["load"]["rows_after_more"] = page.js("document.querySelectorAll('button.sessionItem').length")
    results["big"] = timed(page, open_big, "document.body.innerText.includes('the last big question') && document.body.innerText.includes('the five megabyte question')", 180)
    results["big"]["nodes"] = page.js("document.getElementsByTagName('*').length")
    shown = {"Notes": "document.querySelectorAll('.noteRow__title').length", "Library": "document.querySelectorAll(\"button[aria-label^='Edit ']\").length", "Automations": "document.querySelectorAll(\"button[aria-label^='Edit ']\").length", "Schedule": "document.querySelectorAll('.cal__day .ev__title').length"}
    for tab, count in shown.items():
        page.open(url)
        r = timed(page, lambda: click_text(page, "button", tab), count + " > 0")
        r["nodes"] = page.js("document.getElementsByTagName('*').length")
        r["shown"] = page.js(count)
        if not r["ok"]: r["text"] = (page.js("document.body.innerText") or "")[-600:]
        if tab == "Notes":
            r["more"] = more(".browser"); time.sleep(2)
            r["shown_after_more"] = page.js(count)
        results[tab] = r
        if tab == "Automations":
            results["Runs"] = timed(page, lambda: click_text(page, "button", "Runs"), "document.body.innerText.includes('automation 0')")
    page.open(url)
    def start_form():
        wait(lambda: page.js("(() => { const b = document.querySelector('.newBtn'); return b && !b.disabled; })()"), "the new-session control never received Write access", 120)
        page.js("document.querySelector('.newBtn').click()")
    results["new"] = timed(page, start_form, "(() => { const p = document.querySelector('#prompt'); return !!p && !p.disabled && !document.querySelector('button.sessionItem[aria-current=\"true\"]'); })()")
    def clock(m):
        t0 = time.monotonic(); r = op.request(m); return round(time.monotonic() - t0, 3), len(json.dumps(r))
    results["socket"] = {k: clock(m) for k, m in {
        "list_all": {"type": "list", "all": True},
        "notes_list": {"type": "store", "store": "notes", "action": "list", "args": {"sort": "recent"}},
        "prompts_list": {"type": "store", "store": "prompts", "action": "list", "args": {}},
        "automations_list": {"type": "store", "store": "automations", "action": "list", "args": {}},
        "runs": {"type": "store", "store": "automations", "action": "runs", "args": {"limit": 50}},
        "between": {"type": "store", "store": "schedule", "action": "between", "args": {"from": NOW - 40 * 86400, "to": NOW + 60 * 86400}},
        "models": {"type": "models"}, "agents": {"type": "agents"}, "modes": {"type": "modes", "session_id": ""},
        "projects": {"type": "projects"},
    }.items()}
    def typing(tab, selector, text, done):
        page.open(url); click_text(page, "button", tab); time.sleep(4)
        page.js("window.__long = []; 0")
        t0 = time.monotonic()
        for i in range(1, len(text) + 1):
            page.js("(() => { const i = document.querySelector(%s); if (!i) return 'none'; const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set; set.call(i, %s); i.dispatchEvent(new Event('input', {bubbles: true})); return i.value; })()" % (json.dumps(selector), json.dumps(text[:i])))
        ok = True
        try: wait(lambda: page.js(done), "", 60)
        except AssertionError: ok = False
        longs = page.js("window.__long") or []
        return dict(ok=ok, secs=round(time.monotonic() - t0, 2), longest_task_ms=max(longs or [0]), long_tasks=len(longs), **({} if ok else dict(value=page.js("(() => { const i = document.querySelector(%s); return i ? i.value : 'no input'; })()" % json.dumps(selector)), text=(page.js("document.body.innerText") or "")[-700:])))
    page.open(url); time.sleep(3)
    page.js("(() => { const b = document.querySelector('button[aria-label=\"Search sessions\"]'); if (b) b.click(); return !!b; })()"); time.sleep(1)
    page.js("window.__long = []; 0")
    t0 = time.monotonic()
    for i in range(1, len("project-49") + 1):
        page.js("(() => { const i = document.querySelector('#session-search'); if (!i) return 'none'; const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set; set.call(i, %s); i.dispatchEvent(new Event('input', {bubbles: true})); return i.value; })()" % json.dumps("project-49"[:i]))
    ok = True
    try: wait(lambda: page.js("(() => { const n = document.querySelectorAll('button.sessionItem').length; return n > 0 && n <= 101 })()"), "", 60)
    except AssertionError: ok = False
    longs = page.js("window.__long") or []
    results["rail_search"] = dict(ok=ok, secs=round(time.monotonic() - t0, 2), longest_task_ms=max(longs or [0]), long_tasks=len(longs), rows=page.js("document.querySelectorAll('button.sessionItem').length"))
    page.open(url); time.sleep(3)
    wait(lambda: open_big(), "the big session row never appeared", 60)
    wait(lambda: page.js("document.body.innerText.includes('the last big question')"), "the big session never drew", 180)
    results["chronicle"] = timed(page, lambda: click_text(page, "button", "Chronicle"), "!document.body.innerText.includes('Reading') && document.querySelector('.chroniclePage .chronicleRow, .chroniclePage [role=alert]') !== null", 60)
    results["chronicle"]["nodes"] = page.js("document.getElementsByTagName('*').length")
    results["chronicle"]["rows"] = page.js("document.querySelectorAll('.chroniclePage .chronicleRow').length")
    results["chronicle"]["text"] = (page.js("document.querySelector('.chroniclePage') ? document.querySelector('.chroniclePage').innerText.slice(0, 300) : ''") or "")
    results["notes_search"] = typing("Notes", "#note-search", "note %05d" % (n(10000) - 1), "document.querySelectorAll('.noteRow__title').length >= 1 && document.querySelectorAll('.noteRow__title').length < 20")
    results["library_search"] = typing("Library", "#library-search", "prompt %04d" % (n(2000) - 1), "document.querySelectorAll(\"button[aria-label^='Edit ']\").length >= 1 && document.querySelectorAll(\"button[aria-label^='Edit ']\").length < 20")

def storm(name, tab, act, count, done):
    page.open(url)
    if tab: click_text(page, "button", tab)
    time.sleep(4)
    page.js("window.__long = []; window.__calls = []; window.__timed = []; 0")
    t0 = time.monotonic()
    for i in range(count): act(i)
    wrote = time.monotonic() - t0
    settled = True
    try: wait(lambda: page.js(done), "", 120)
    except AssertionError: settled = False
    after = round(time.monotonic() - t0 - wrote, 2)
    time.sleep(3)
    calls = page.js("window.__calls") or []
    longs = page.js("window.__long") or []
    timed_calls = page.js("window.__timed") or []
    reads = [c for c in timed_calls if '"action":"list"' in c["b"] or '"type":"list"' in c["b"]]
    results[name] = dict(writes=count, write_secs=round(wrote, 1), settled=settled, settle_secs_after_last_write=after, list_reads=len(reads), slowest_read_ms=max([c["ms"] for c in reads] or [0]), read_statuses=sorted(set(str(c["status"]) for c in reads)), calls=len(calls), longest_task_ms=max(longs or [0]), long_task_ms_total=sum(longs), heap_mb=page.heap(), said=(page.js("[...document.querySelectorAll('.rail__empty, [role=status]')].map(e => e.textContent).join(' | ')") or "")[:300])

def s_session_storm():
    def start_end(i):
        sid = op.request({"type": "session.start", "project_path": projects[2], "model": "test/model", "detach": True})["data"]["session_id"]
        op.request({"type": "session.rename", "session_id": sid, "label": "storm session %02d" % i})
    storm("session_storm", None, start_end, 20, "document.body.innerText.includes('storm session 19')")

def s_notes_storm():
    storm("notes_storm", "Notes", lambda i: store(op, "notes", "create", folder="", title="storm note %03d" % i, body="storm"), 50, "document.body.innerText.includes('storm note 049')")

def s_prompt_storm():
    storm("prompt_storm", "Library", lambda i: store(op, "prompts", "create", name="storm %03d" % i, body="storm"), 100, "document.body.innerText.includes('storm 099')")




def open_projects():
    return page.js("(() => { const b = [...document.querySelectorAll('button')].find(b => b.textContent.trim() === 'Projects'); if (!b) return 'none'; b.click(); return 'clicked'; })()")

def s_projects_storm():
    page.open(url); time.sleep(3)
    opened = open_projects(); time.sleep(4)
    before = (page.js("document.querySelector('.overlay') ? document.querySelector('.overlay').innerText.slice(0, 600) : document.body.innerText.slice(-600)") or "")
    page.js("window.__long = []; window.__calls = []; window.__timed = []; 0")
    t0 = time.monotonic()
    for i in range(20):
        sid = op.request({"type": "session.start", "project_path": projects[3], "model": "test/model", "detach": True})["data"]["session_id"]
        op.request({"type": "end", "session_id": sid})
    wrote = time.monotonic() - t0
    time.sleep(40)
    timed_calls = page.js("window.__timed") or []
    reads = [c for c in timed_calls if '"type":"projects"' in c["b"]]
    after = (page.js("document.querySelector('.overlay') ? document.querySelector('.overlay').innerText.slice(0, 600) : document.body.innerText.slice(-600)") or "")
    results["projects_storm"] = dict(opened=opened, write_secs=round(wrote, 1), reads=len(reads), slowest_read_ms=max([c["ms"] for c in reads] or [0]), statuses=sorted(set(str(c["status"]) for c in reads)), before=before[:300], after=after[:300], said_no_answer="did not answer" in after)

runners = {"projects_storm": s_projects_storm, "surfaces": s_surfaces, "session_storm": s_session_storm, "notes_storm": s_notes_storm, "prompt_storm": s_prompt_storm}
try:
    wait(lambda: (home / "resolute.sock").exists(), "daemon socket missing")
    op = Wire()
    OPERATOR.append(op)
    url = op.request({"type": "dashboard"})["data"]["url"]
    results["seed"] = seed(op)
    time.sleep(5)
    page = Page()
    page.cdp.call("Emulation.setCPUThrottlingRate", {"rate": float(os.environ.get("THROTTLE", "4"))})
    for name in (ONLY or list(runners)):
        try: runners[name]()
        except Exception as err: results[name] = dict(harness_failure=str(err)[:400])
except Exception as err:
    results["harness_failure"] = str(err)[:400]
finally:
    print(json.dumps(results, indent=1)); print("root", root)
    if page: close_browser(page.proc)
    if daemon.poll() is None:
        daemon.terminate()
        try: daemon.wait(timeout=10)
        except subprocess.TimeoutExpired: daemon.kill()
    server.shutdown(); out.close()
    if not os.environ.get("KEEP"): shutil.rmtree(root, ignore_errors=True)
