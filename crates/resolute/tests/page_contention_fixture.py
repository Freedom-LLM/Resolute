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





root = pathlib.Path(tempfile.mkdtemp(prefix="page-contention-", dir=os.environ.get("RESOLUTE_GATE_SCRATCH")))
N = int(sys.argv[2]) if len(sys.argv) > 2 else 1
ONLY = sys.argv[3].split(",") if len(sys.argv) > 3 else None
home = root / "home"; project = root / "project"; home.mkdir(); project.mkdir()
records = []; lock = threading.Lock(); counts = {}

def record(kind, **v):
    with lock:
        records.append(dict(t=round(time.monotonic(), 3), kind=kind, **v))

def wait(pred, what, seconds=15):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        v = pred()
        if v: return v
        time.sleep(0.05)
    raise AssertionError(what)

class Wire:
    def __init__(self, name):
        self.name = name; self.frames = []
        self.sock = socket.socket(socket.AF_UNIX); self.sock.connect(str(home / "resolute.sock"))
        threading.Thread(target=self.read, daemon=True).start()
    def read(self):
        try:
            for line in self.sock.makefile():
                f = json.loads(line); self.frames.append(f); record("wire", connection=self.name, frame=f)
        except (ValueError, OSError): pass
    def send(self, m): self.sock.sendall((json.dumps(m) + "\n").encode())
    def request(self, m):
        at = len(self.frames); self.send(m)
        return wait(lambda: next((f for f in self.frames[at:] if f.get("type") in ["reply", "error"]), None), "no answer to " + m["type"])
    def frame(self, kind, at=0):
        return wait(lambda: next((f for f in self.frames[at:] if f.get("type") == kind), None), "missing " + kind)

def tool(name, args, call):
    return {"role": "assistant", "tool_calls": [{"id": call, "type": "function", "function": {"name": name, "arguments": json.dumps(args)}}]}

holds = {}
reached = {}
def hold_for(goal):
    with lock:
        return holds.setdefault(goal, threading.Event())
def reached_for(goal):
    with lock:
        return reached.setdefault(goal, threading.Event())
held_tool = project / "held_tool.py"
held_tool.write_text("import os,pathlib,sys,time\npathlib.Path(sys.argv[1]).write_text(str(os.getpid()))\ntime.sleep(120)\n")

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
        users = [m.get("content") for m in req.get("messages", []) if m.get("role") == "user"]
        goal = next((u for u in users if isinstance(u, str) and ":" in u and u.split(":")[0] in ("PERM", "HOLD", "TOOL")), None)
        with lock:
            counts[goal] = counts.get(goal, 0) + 1; n = counts[goal]
        record("provider", goal=goal, n=n)
        response = {"role": "assistant", "content": "done"}
        if goal and n == 1:
            kind, tag = goal.split(":", 1)
            reached_for(goal).set()
            if kind == "PERM":
                response = tool("Write", {"path": str(project / (tag + ".txt")), "content": "written for " + tag}, "write_" + tag)
            elif kind == "HOLD":
                hold_for(goal).wait(30)
            elif kind == "TOOL":
                response = tool("Bash", {"command": "python3 " + str(held_tool) + " " + str(project / (tag + ".pid"))}, "tool_" + tag)
        finish = "tool_calls" if "tool_calls" in response else "stop"
        if req.get("stream"):
            delta = dict(response)
            if "tool_calls" in delta:
                delta["tool_calls"] = [dict(c, index=i) for i, c in enumerate(delta["tool_calls"])]
            body = ("data: " + json.dumps({"choices": [{"index": 0, "delta": delta}]}) + "\n\ndata: " + json.dumps({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]}) + "\n\ndata: [DONE]\n\n").encode()
            try:
                self.send_response(200); self.send_header("Content-Type", "text/event-stream"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError): pass
        else:
            self.answer({"choices": [{"message": response, "finish_reason": finish}], "usage": {"prompt_tokens": 10, "completion_tokens": 10}})

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider); threading.Thread(target=server.serve_forever, daemon=True).start()
(home / "config.toml").write_text('[dashboard]\nenabled=true\n[daemon]\nshutdown_grace_secs=1\n[model]\nbackend="custom"\nid="test/model"\nbase_url="http://127.0.0.1:%d/v1"\napi_key="test-key-unique-token"\n' % server.server_port)
out = open(root / "daemon-output.log", "w")
def start_daemon():
    return subprocess.Popen([BIN, "daemon", "start"], cwd=project, env=dict(os.environ, RESOLUTE_HOME=str(home)), stdin=subprocess.DEVNULL, stdout=out, stderr=out)
daemon = start_daemon()

STATE_JS = r'''(() => {
  const p = document.getElementById('prompt');
  const s = document.querySelector('button[aria-label="Send"]');
  const asks = [...document.querySelectorAll('.ask__actions button')].map(b => ({label: b.textContent.trim(), disabled: b.disabled}));
  const refused = document.querySelector('.ask__refused');
  return {disabled: p ? p.disabled : null, sendDisabled: s ? s.disabled : null, placeholder: p ? p.placeholder : null, asks, askRefused: refused ? refused.textContent : null, body: document.body.innerText.slice(0, 300)};
})()'''


from cdp_launch import BROWSER_HALF, stand_down, launch as launch_browser, close as close_browser

USER_PASSWORD = "page-contention-user-password-2918"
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
    def __init__(self, name):
        self.name = name; self.url = None
        self.proc, page, self.port = launch_browser(root / ("chrome-" + name), root / ("chromium-" + name + ".log"))
        self.cdp = CDP(WS(page["webSocketDebuggerUrl"])); self.cdp.call("Page.enable"); self.cdp.call("Runtime.enable")
        self.lock = threading.Lock()
    def js(self, expr):
        with self.lock:
            r = self.cdp.call("Runtime.evaluate", {"expression": expr, "returnByValue": True, "awaitPromise": True})
        return r.get("result", {}).get("value")
    def open(self, url):
        self.url = url
        with self.lock: self.cdp.call("Page.navigate", {"url": "about:blank"})
        time.sleep(0.3)
        with self.lock: self.cdp.call("Page.navigate", {"url": url})
        self.connected_after_the_password(self.name + " never connected", 25)
    def connected_after_the_password(self, what, seconds):
        given = [0.0]
        def connected_or_password_given():
            if self.js("!!document.querySelector('[data-connection=connected]')"): return True
            if time.monotonic() - given[0] > 2.0 and self.js(GIVE_THE_USER_PASSWORD_JS) == "given": given[0] = time.monotonic()
            return False
        wait(connected_or_password_given, what, seconds)
    def state(self, label="poll"):
        s = self.js(STATE_JS) or {}; s["label"] = label; s["page"] = self.name; record("dom", **s); return s
    def click_row(self, label):
        return self.js("(() => { const b = [...document.querySelectorAll('button.sessionItem')].find(b => b.textContent.includes(%s)); if (!b) return 'no row'; b.click(); return 'clicked'; })()" % json.dumps(label))
    def attach(self, label):
        if self.click_row(label) != "clicked":
            self.open(self.url)
        wait(lambda: self.click_row(label) == "clicked", self.name + " never saw row " + label, 15)
    def click_ask(self, label):
        return self.js("(() => { const b = [...document.querySelectorAll('.ask__actions button')].find(b => b.textContent.trim() === %s); if (!b) return 'no button'; b.click(); return 'clicked'; })()" % json.dumps(label))
    def close(self): close_browser(self.proc)

def events(sid):
    p = home / "sessions" / sid / "events.jsonl"
    return [json.loads(l) for l in p.read_text().splitlines()] if p.exists() else []
def alive(pid):
    try:
        st = pathlib.Path("/proc/%d/stat" % pid).read_text().rsplit(")", 1)[1].split()[0]
        return st != "Z"
    except FileNotFoundError:
        return False

results = {}
def outcome(scenario, run, **v):
    results.setdefault(scenario, []).append(dict(run=run, **v)); record("outcome", scenario=scenario, run=run, **v)

pages = []
p1 = p2 = operator = None

def fresh(label):
    holder = Wire("holder-" + label)
    sid = holder.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": False})["data"]["session_id"]
    assert holder.frame("attached")["role"] == "interactive"
    operator.request({"type": "session.rename", "session_id": sid, "label": label})
    watcher = Wire("watcher-" + label); watcher.send({"type": "session.attach", "session_id": sid, "view": "events"})
    assert watcher.frame("attached")["role"] == "read_only"
    return sid, holder, watcher

def settle_pages(label):
    p1.attach(label); p2.attach(label); time.sleep(1.2)

def run_A(run):
    label = "A%d" % run; goal = "PERM:" + label
    sid, holder, watcher = fresh(label); settle_pages(label)
    at = len(watcher.frames)
    holder.send({"type": "input", "session_id": sid, "text": goal})
    wait(lambda: p1.state()["asks"] and p2.state()["asks"], "both pages never showed the ask " + label, 20)
    t0 = time.monotonic(); clicks = {}
    def click(p): clicks[p.name] = (p.click_ask("Allow once"), round(time.monotonic() - t0, 4))
    ts = [threading.Thread(target=click, args=(p,)) for p in (p1, p2)]
    for t in ts: t.start()
    for t in ts: t.join()
    wait(lambda: any(e["type"] == "tool_result" for e in events(sid)), "tool never finished " + label, 20)
    wait(lambda: counts.get(goal, 0) >= 2, "turn never completed " + label, 20)
    time.sleep(1.0)
    resolved = [f for f in watcher.frames[at:] if f.get("type") == "perm.resolved"]
    ev = events(sid)
    written = (project / (label + ".txt")).read_text() if (project / (label + ".txt")).exists() else None
    s1, s2 = p1.state("after-A"), p2.state("after-A")
    outcome("A", run, clicks=clicks, perm_resolved=len(resolved), tool_results=sum(1 for e in ev if e["type"] == "tool_result"), perm_events=[e["type"] for e in ev if e["type"].startswith("perm")], written=written, asks_left=[len(s1["asks"]), len(s2["asks"])], refused=[s1["askRefused"], s2["askRefused"]])
    operator.request({"type": "end", "session_id": sid})

def run_C(run):
    label = "C%d" % run; goal = "HOLD:" + label
    sid, holder, watcher = fresh(label); settle_pages(label)
    holder.send({"type": "input", "session_id": sid, "text": goal})
    assert reached_for(goal).wait(15), "model never reached " + label
    at = len(watcher.frames); before = len(events(sid))
    t_end = time.monotonic()
    ended = operator.request({"type": "end", "session_id": sid})
    time.sleep(2.0)
    closed_before_release = next((f for f in watcher.frames[at:] if f.get("type") == "closed"), None)
    s_held = p1.state("C-held-after-end")
    hold_for(goal).set()
    closed = wait(lambda: next((f for f in watcher.frames[at:] if f.get("type") == "closed"), None), "watcher never saw closed " + label, 15)
    t_closed = round(time.monotonic() - t_end, 2)
    time.sleep(2.0)
    ev = events(sid)
    end_at = next((i for i, e in enumerate(ev) if e["type"] == "session_end"), None)
    after = [e["type"] for e in ev[end_at + 1:]] if end_at is not None else None
    s1 = p1.state("after-C")
    outcome("C", run, end_reply=ended.get("data") or ended.get("message"), closed_before_release=closed_before_release is not None, closed_state=closed.get("state"), closed_reason=closed.get("reason"), seconds_to_closed=t_closed, user_msg_before_end=any(e["type"] == "user_msg" for e in ev[:before]), session_end=end_at is not None, events_after_end=after, provider_calls=counts.get(goal), page_while_held=[s_held["disabled"], (s_held["placeholder"] or "")[:40]], page_after=[s1["disabled"], (s1["placeholder"] or "")[:40]])

try:
    wait(lambda: (home / "resolute.sock").exists(), "daemon socket missing")
    operator = Wire("operator")
    url1 = operator.request({"type": "dashboard"})["data"]["url"]
    url2 = operator.request({"type": "dashboard"})["data"]["url"]
    record("launch", same=url1 == url2)
    p1 = Page("one"); p2 = Page("two"); pages = [p1, p2]
    p1.open(url1); p2.open(url2)
    scenarios = ONLY or ["A", "C"]
    runners = {"A": run_A, "C": run_C}
    for run in range(1, N + 1):
        for sc in scenarios:
            try:
                runners[sc](run)
            except Exception as err:
                outcome(sc, run, harness_failure=str(err)[:300])
finally:
    for g in list(holds.values()): g.set()
    (root / "result.json").write_text(json.dumps(dict(results=results, counts=counts, records=records), indent=1))
    print(json.dumps(results, indent=1)); print("root", root)
    for p in pages: p.close()
    for m in project.glob("*.pid"):
        try:
            pid = int(m.read_text().strip())
            if alive(pid): os.kill(pid, 9)
        except Exception: pass
    if daemon.poll() is None:
        daemon.terminate()
        try: daemon.wait(timeout=10)
        except subprocess.TimeoutExpired: daemon.kill()
    server.shutdown(); out.close()
