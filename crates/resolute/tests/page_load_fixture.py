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





root = pathlib.Path(tempfile.mkdtemp(prefix="page-load-", dir=os.environ.get("RESOLUTE_GATE_SCRATCH")))
TRIALS = int(sys.argv[2]) if len(sys.argv) > 2 else 1
PAGES = int(sys.argv[3]) if len(sys.argv) > 3 else 4
CHURN = int(sys.argv[4]) if len(sys.argv) > 4 else 10
home = root / "home"; project = root / "project"; home.mkdir(); project.mkdir()
records = []; lock = threading.Lock()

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
        record("provider")
        response = {"role": "assistant", "content": "done"}
        finish = "stop"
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

USER_PASSWORD = "page-load-user-password-7306"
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
        if "#t=" in url:
            url = operator.request({"type": "dashboard"})["data"]["url"]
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
    def close(self): close_browser(self.proc)


def rows_of(page):
    return page.js("[...document.querySelectorAll('.sessionRow')].map(r => ({label: r.querySelector('.sessionItem__label')?.textContent.trim(), running: !!r.querySelector('.dot--running, .sessionItem--running, [class*=running]')}))") or []

def daemon_rows():
    rows = operator.request({"type": "list", "all": True})["data"]["sessions"]
    return {r["session_id"]: dict(label=(r.get("label") or r.get("project", "").split("/")[-1]), live=r["live"]) for r in rows}

results = {"trials": []}
pages = []
try:
    wait(lambda: (home / "resolute.sock").exists(), "daemon socket missing")
    operator = Wire("operator")
    url = operator.request({"type": "dashboard"})["data"]["url"]
    for i in range(PAGES):
        p = Page("p%d" % i); pages.append(p); p.open(operator.request({"type": "dashboard"})["data"]["url"])
    for trial in range(1, TRIALS + 1):
        t0 = time.monotonic()
        started = []
        holders = {}
        for k in range(CHURN):
            label = "t%dk%d" % (trial, k)
            h = Wire("holder-" + label)
            reply_ = h.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": (k % 2 == 0)})
            if reply_.get("type") != "reply":
                record("start-refused", k=k, said=reply_); results.setdefault("refusals", []).append(dict(trial=trial, k=k, said=str(reply_.get("message"))[:200])); continue
            sid = reply_["data"]["session_id"]
            if k % 2 == 1: h.frame("attached")
            operator.request({"type": "session.rename", "session_id": sid, "label": label})
            started.append(sid); holders[sid] = h
        attached_to = {}
        for i, p in enumerate(pages):
            target = started[i % len(started)]
            label = "t%dk%d" % (trial, i % len(started))
            if p.click_row(label) == "clicked": attached_to[p.name] = (target, label)
        time.sleep(1.0)
        before_truth = daemon_rows()
        ends = 0; kills = 0; renames = 0
        for k, sid in enumerate(started):
            if k % 3 == 0:
                operator.request({"type": "kill", "session_id": sid, "force": True}); kills += 1
            elif k % 3 == 1:
                operator.request({"type": "end", "session_id": sid}); ends += 1
            else:
                operator.request({"type": "session.rename", "session_id": sid, "label": "t%dk%d-renamed" % (trial, k)}); renames += 1
        churn_seconds = round(time.monotonic() - t0, 2)
        mid = {p.name: sorted(r["label"] for r in rows_of(p) if r["label"]) for p in pages}
        time.sleep(3.0)
        truth = daemon_rows()
        allowed = set(v["label"] for v in before_truth.values()) | set(v["label"] for v in truth.values())
        never_said = {name: sorted(set(labels) - allowed) for name, labels in mid.items()}
        page_reports = []
        for p in pages:
            seen = rows_of(p)
            labels = sorted(r["label"] for r in seen if r["label"])
            truth_labels = sorted(v["label"] for v in truth.values())
            extra = sorted(set(labels) - set(truth_labels)); missing = sorted(set(truth_labels) - set(labels))
            st = p.state("after-churn")
            att = attached_to.get(p.name)
            att_truth = truth.get(att[0]) if att else None
            composer_claims_live = (st["disabled"] is False) if att else None
            page_reports.append(dict(page=p.name, rows=len(seen), extra=extra, missing=missing, attached=att[1] if att else None, attached_live_per_daemon=(att_truth["live"] if att_truth else None), composer_live=composer_claims_live, placeholder=(st["placeholder"] or "")[:50]))
        record("trial", trial=trial, reports=page_reports)
        results["trials"].append(dict(trial=trial, churn_seconds=churn_seconds, kills=kills, ends=ends, renames=renames, daemon_rows=len(truth), mid_churn_labels_never_said={k: v for k, v in never_said.items() if v}, pages=page_reports))
        for k, sid in enumerate(started):
            if k % 3 == 2:
                try: operator.request({"type": "end", "session_id": sid})
                except Exception: pass
        time.sleep(1.0)
        for sid in started:
            try: operator.request({"type": "session.forget", "session_id": sid})
            except Exception: pass
        time.sleep(1.5)
finally:
    (root / "result.json").write_text(json.dumps(dict(results=results, records=records), indent=1))
    print(json.dumps(results, indent=1)); print("root", root)
    for p in pages: p.close()
    if daemon.poll() is None:
        daemon.terminate()
        try: daemon.wait(timeout=10)
        except subprocess.TimeoutExpired: daemon.kill()
    server.shutdown(); out.close()
