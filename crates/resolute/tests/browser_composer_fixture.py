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





root = pathlib.Path(tempfile.mkdtemp(prefix="browser-composer-", dir=os.environ.get("RESOLUTE_GATE_SCRATCH")))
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

class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self): self.answer({"data": [{"id": "test/model"}]})
    def answer(self, value):
        body = json.dumps(value).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        users = [m.get("content") for m in req.get("messages", []) if m.get("role") == "user"]
        goal = next((u for u in users if isinstance(u, str) and u.startswith("GOAL")), None)
        with lock:
            counts[goal] = counts.get(goal, 0) + 1; n = counts[goal]
        record("provider", goal=goal, n=n)
        if goal and n == 1:
            response = tool("Write", {"path": str(project / "out.txt"), "content": "written by the watched session"}, "write_one")
        else:
            response = {"role": "assistant", "content": "done"}
        finish = "tool_calls" if "tool_calls" in response else "stop"
        if req.get("stream"):
            delta = dict(response)
            if "tool_calls" in delta: delta["tool_calls"] = [dict(c, index=i) for i, c in enumerate(delta["tool_calls"])]
            body = ("data: " + json.dumps({"choices": [{"index": 0, "delta": delta}]}) + "\n\ndata: " + json.dumps({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]}) + "\n\ndata: [DONE]\n\n").encode()
            self.send_response(200); self.send_header("Content-Type", "text/event-stream"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
        else:
            self.answer({"choices": [{"message": response, "finish_reason": finish}], "usage": {"prompt_tokens": 10, "completion_tokens": 10}})

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider); threading.Thread(target=server.serve_forever, daemon=True).start()
(home / "config.toml").write_text(f'[dashboard]\nenabled=true\n[daemon]\nshutdown_grace_secs=1\n[model]\nbackend="custom"\nid="test/model"\nbase_url="http://127.0.0.1:{server.server_port}/v1"\napi_key="test-key-unique-token"\n')
out = open(root / "daemon-output.log", "w")
daemon = subprocess.Popen([BIN, "daemon", "start"], cwd=project, env=dict(os.environ, RESOLUTE_HOME=str(home)), stdin=subprocess.DEVNULL, stdout=out, stderr=out)
chrome = None
STATE_JS = r'''(() => {
  const p = document.getElementById('prompt');
  const s = document.querySelector('button[aria-label="Send"]');
  const asks = [...document.querySelectorAll('.ask__actions button')].map(b => ({label: b.textContent.trim(), disabled: b.disabled}));
  return {disabled: p ? p.disabled : null, sendDisabled: s ? s.disabled : null, placeholder: p ? p.placeholder : null, asks, body: document.body.innerText.slice(0, 400)};
})()'''

from cdp_launch import BROWSER_HALF, stand_down, launch as launch_browser, close as close_browser

USER_PASSWORD = "browser-composer-user-password-6630"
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

def js(cdp, expr):
    r = cdp.call("Runtime.evaluate", {"expression": expr, "returnByValue": True, "awaitPromise": True})
    return r.get("result", {}).get("value")
def state(cdp, label):
    s = js(cdp, STATE_JS); s["label"] = label; record("dom", **s); return s
def shot(cdp, name):
    r = cdp.call("Page.captureScreenshot", {"captureBeyondViewport": True})
    (root / name).write_bytes(base64.b64decode(r["data"]))
verdicts = {}
try:
    wait(lambda: (home / "resolute.sock").exists(), "daemon socket missing")
    terminal = Wire("terminal"); operator = Wire("operator")
    held = terminal.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": False})["data"]["session_id"]
    assert terminal.frame("attached")["role"] == "interactive"
    operator.request({"type": "session.rename", "session_id": held, "label": "watched session"})
    free = operator.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": True})["data"]["session_id"]
    operator.request({"type": "session.rename", "session_id": free, "label": "free session"})
    url = operator.request({"type": "dashboard"})["data"]["url"]
    record("dashboard", url=url)
    profile = root / "chrome"
    chrome, page, port = launch_browser(profile, root / "chromium.log")
    cdp = CDP(WS(page["webSocketDebuggerUrl"]))
    cdp.call("Page.enable"); cdp.call("Runtime.enable")
    cdp.call("Page.navigate", {"url": url})
    given = [0.0]
    def connected_after_the_password():
        if js(cdp, "!!document.querySelector('[data-connection=connected]')"): return True
        if time.monotonic() - given[0] > 2.0 and js(cdp, GIVE_THE_USER_PASSWORD_JS) == "given":
            given[0] = time.monotonic(); record("password", given=True)
        return False
    wait(connected_after_the_password, "page never connected, with the user password given as a first visit gives it", 25)
    verdicts["first_visit_set_the_user_password"] = any(r["kind"] == "password" for r in records) and (home / "admin_password.json").exists()
    state(cdp, "connected-no-session")
    click_row = lambda label: js(cdp, "(() => { const b = [...document.querySelectorAll('button.sessionItem')].find(b => b.textContent.includes(%s)); if (!b) return 'no row'; b.click(); return 'clicked'; })()" % json.dumps(label))
    is_open = lambda label: js(cdp, "(() => { const b = [...document.querySelectorAll('button.sessionItem')].find(b => b.textContent.includes(%s)); return !!b && b.getAttribute('aria-current') === 'true'; })()" % json.dumps(label))
    def opened_by_a_click(label):
        if click_row(label) != "clicked":
            return False
        until = time.time() + 2
        while time.time() < until:
            if is_open(label):
                return True
            time.sleep(0.1)
        return False
    wait(lambda: opened_by_a_click("watched session"), "the watched session never opened on the page", 20)
    def settled():
        first = state(cdp, "settling")
        time.sleep(0.4)
        second = state(cdp, "settling")
        same = lambda a: (a["disabled"], a["sendDisabled"], a["placeholder"])
        return same(first) == same(second) and first["placeholder"] not in (None, "Connecting to the daemon.")
    wait(settled, "the opened session's composer never settled", 15)
    s1 = state(cdp, "attached-read-only"); shot(cdp, "1-attached-read-only.png")
    verdicts["read_only_composer_disabled"] = s1["disabled"] is True and s1["sendDisabled"] is True and s1["placeholder"] == "Watching." and js(cdp, "[...document.querySelectorAll('.takeControl button')].some(b => b.textContent.trim() === 'Take control')") is True
    at = len(terminal.frames)
    terminal.send({"type": "input", "session_id": held, "text": "GOAL"})
    wait(lambda: state(cdp, "poll")["asks"], "permission prompt never appeared in the page", 15)
    s2 = state(cdp, "permission-asked"); shot(cdp, "2-permission-asked.png")
    verdicts["permission_buttons_live_while_read_only"] = s2["disabled"] is True and len(s2["asks"]) >= 2 and all(not a["disabled"] for a in s2["asks"])
    clicked = js(cdp, "(() => { const b = [...document.querySelectorAll('.ask__actions button')].find(b => b.textContent.trim() === 'Allow once'); if (!b) return 'no button'; b.click(); return 'clicked'; })()")
    record("click", what="Allow once", result=clicked)
    wait(lambda: (project / "out.txt").exists(), "the allowed write never happened", 15)
    resolved = wait(lambda: next((f for f in terminal.frames[at:] if f.get("type") == "perm.resolved"), None), "no perm.resolved on the holder's wire")
    verdicts["click_from_read_only_page_resolved_permission"] = clicked == "clicked" and resolved.get("answer") == "once" and (project / "out.txt").read_text() == "written by the watched session"
    wait(lambda: counts.get("GOAL", 0) >= 2, "model never finished the turn")
    wait(lambda: not state(cdp, "poll")["asks"], "prompt did not clear after the answer", 10)
    s3 = state(cdp, "after-answer-still-read-only"); shot(cdp, "3-after-answer.png")
    verdicts["still_read_only_after_answer"] = s3["disabled"] is True and s3["sendDisabled"] is True
    ended = operator.request({"type": "end", "session_id": held}); record("end", reply=ended)
    wait(lambda: any(f.get("type") == "closed" for f in terminal.frames), "holder never saw the session close", 15)
    wait(lambda: (state(cdp, "poll")["placeholder"] or "") != (s3["placeholder"] or "") and settled(), "the page never drew the closed session", 15)
    s4 = state(cdp, "closed"); shot(cdp, "4-closed.png")
    verdicts["closed_composer_disabled"] = s4["disabled"] is True and s4["sendDisabled"] is True
    wait(lambda: opened_by_a_click("free session"), "the free session never opened on the page", 20)
    wait(lambda: state(cdp, "poll")["placeholder"] == "What needs doing?", "control: composer never came alive on a session nobody holds", 15)
    s5 = state(cdp, "control-interactive"); shot(cdp, "5-control-interactive.png")
    verdicts["control_interactive_composer_enabled"] = s5["disabled"] is False and s5["sendDisabled"] is False
    typed = js(cdp, r"""(() => { const p = document.getElementById('prompt'); const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set; set.call(p, 'once only'); p.dispatchEvent(new Event('input', {bubbles: true})); return p.value; })()""")
    record("typed", value=typed); time.sleep(0.3)
    js(cdp, r"""(() => { const f = window.fetch; window.__inputs = 0; window.fetch = (u, i) => { if (String((i && i.body) || '').includes('"type":"input"')) { window.__inputs += 1; return new Promise(r => setTimeout(r, 600)).then(() => f(u, i)); } return f(u, i); }; return 'patched'; })()""")
    k = r"""(() => { const p = document.getElementById('prompt'); p.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true, cancelable: true})); return p.value; })()"""
    first = js(cdp, k); time.sleep(0.12); second = js(cdp, k)
    record("enter-x2-120ms", first=first, second=second, inputs_sent=js(cdp, "window.__inputs"))
    time.sleep(4)
    events = [json.loads(l) for l in (home / "sessions" / free / "events.jsonl").read_text().splitlines()]
    users = [e for e in events if e["type"] == "user_msg"]
    verdicts["double_enter_during_a_slow_call_sends_once"] = len(users) == 1 and js(cdp, "window.__inputs") == 1
    record("double-enter", user_msgs=len(users), inputs_sent=js(cdp, "window.__inputs"))
finally:
    (root / "result.json").write_text(json.dumps(dict(verdicts=verdicts, counts=counts, records=records), indent=1))
    print(json.dumps(verdicts, indent=1)); print("root", root)
    if chrome: close_browser(chrome)
    for w in [x for x in [globals().get("terminal"), globals().get("operator")] if x]:
        try: w.sock.close()
        except OSError: pass
    if daemon.poll() is None:
        daemon.terminate()
        try: daemon.wait(timeout=8)
        except subprocess.TimeoutExpired: daemon.kill()
    server.shutdown(); out.close()
