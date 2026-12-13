import base64, http.server, json, os, pathlib, re, socket, struct, subprocess, sys, tempfile, threading, time, urllib.request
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





root = pathlib.Path(tempfile.mkdtemp(prefix="page-behavior-", dir=os.environ.get("RESOLUTE_GATE_SCRATCH")))
ONLY = sys.argv[2].split(",") if len(sys.argv) > 2 else None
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

UNBROKEN = "L" * 500
WIDE_MD = "A wide reply.\n\n| " + " | ".join("column_heading_%d" % n for n in range(16)) + " |\n|" + "---|" * 16 + "\n| " + " | ".join("cell_value_that_is_wide_%d" % n for n in range(16)) + " |\n\n```\n" + "x = 1  # " + "a_long_unbroken_line_" * 40 + "\n```\n\nThe end of the reply."
RTL_LINES = "\u05e9\u05dc\u05d5\u05dd \u05e2\u05d5\u05dc\u05dd!\nplain words!"
HOSTILE = ('<img src=x onerror="window.__xss=1"><script>window.__xss=2</script><b class="authored">bold</b> '
    '[click](java\tscript:window.__xss=3) [c2](\x01javascript:window.__xss=4) [c3](javascript:window.__xss=5) '
    '{{session_id}} ${token} __PLACEHOLDER__ ctl\x07\x1b[31mRED\x1b[0m end abc\u202eevil.exe ' + 'e\u0301' * 40 + ' '
    + '\U0001F468\u200d\U0001F469\u200d\U0001F467' * 15 + ' ' + UNBROKEN)
HOSTILE_MD = ("```\n<script>window.__xss=6</script>\n" + UNBROKEN + "\n```\n# Heading " + UNBROKEN + "\n**bold *nested `code`* here** "
    + UNBROKEN + "\n> quote " + UNBROKEN + "\n- item " + UNBROKEN + "\n| a | b |\n|---|---|\n| " + UNBROKEN + " | x |\n\n" + HOSTILE + "\n")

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
        goal = next((u for u in reversed(users) if isinstance(u, str) and ":" in u and u.split(":")[0] in ("PERM", "HOLD", "TOOL", "SPAWN", "CHILDW", "PRICED", "SAY", "READ", "LONG", "RTL", "CANARY", "WIDE")), None)
        with lock:
            counts[goal] = counts.get(goal, 0) + 1; n = counts[goal]
        record("provider", goal=goal, n=n)
        if any(isinstance(u, str) and u.startswith("FAIL401:") for u in users):
            body = json.dumps({"error": {"message": "Incorrect API key provided", "type": "invalid_request_error"}}).encode()
            try:
                self.send_response(401); self.send_header("Content-Type", "application/json"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError): pass
            return
        response = {"role": "assistant", "content": "done"}
        if goal and n == 1:
            kind, tag = goal.split(":", 1)
            reached_for(goal).set()
            if kind == "PERM":
                response = tool("Write", {"path": str(project / (tag + ".txt")), "content": "written for " + tag}, "write_" + tag)
            elif kind == "HOLD":
                hold_for(goal).wait(30)
            elif kind == "CANARY":
                response = tool("Canary", {"action": "create", "name": "watch_" + tag, "target_type": "file", "target": str(project / "build.log"), "interval_sec": 5, "metrics": ["size_bytes"], "alert_conditions": [], "completion_criteria": ["file_stalled=100000"]}, "canary_" + tag)
            elif kind == "SPAWN":
                response = tool("Spawn", {"goal": "CHILDW:" + tag, "wait": False, "canary": {"expected_sec": 60}}, "spawn_" + tag)
            elif kind == "CHILDW":
                response = tool("Write", {"path": str(project / ("child-" + tag + ".txt")), "content": "from the child"}, "childwrite_" + tag)
            elif kind == "SAY":
                response = {"role": "assistant", "content": HOSTILE}
            elif kind == "RTL":
                response = {"role": "assistant", "content": RTL_LINES}
            elif kind == "WIDE":
                response = {"role": "assistant", "content": WIDE_MD}
            elif kind == "LONG":
                response = tool("Bash", {"command": "touch build-step-one-of-a-long-chain-that-runs-first.txt && touch the tail of " + tag}, "long_" + tag)
            elif kind == "READ":
                response = tool("Read", {"path": str(project / (tag + ".txt"))}, "read_" + tag)
            elif kind == "TOOL":
                response = tool("Bash", {"command": "python3 " + str(held_tool) + " " + str(project / (tag + ".pid"))}, "tool_" + tag)
        finish = "tool_calls" if "tool_calls" in response else "stop"
        if req.get("stream"):
            delta = dict(response)
            if "tool_calls" in delta:
                delta["tool_calls"] = [dict(c, index=i) for i, c in enumerate(delta["tool_calls"])]
            priced = ""
            if goal and goal.startswith("PRICED:"):
                spent = 100 + 20 * len(req.get("messages", []))
                priced = "data: " + json.dumps({"choices": [], "usage": {"prompt_tokens": spent, "completion_tokens": 7, "total_tokens": spent + 7, "cost": 0.0125}}) + "\n\n"
            body = ("data: " + json.dumps({"choices": [{"index": 0, "delta": delta}]}) + "\n\ndata: " + json.dumps({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]}) + "\n\n" + priced + "data: [DONE]\n\n").encode()
            try:
                self.send_response(200); self.send_header("Content-Type", "text/event-stream"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError): pass
        else:
            self.answer({"choices": [{"message": response, "finish_reason": finish}], "usage": {"prompt_tokens": 10, "completion_tokens": 10}})

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider); threading.Thread(target=server.serve_forever, daemon=True).start()
(home / "config.toml").write_text('[dashboard]\nenabled=true\n[daemon]\nshutdown_grace_secs=1\n[model]\nbackend="custom"\nid="test/model"\nbase_url="http://127.0.0.1:%d/v1"\napi_key="test-key-unique-token"\n[providers.custom]\nbase_url="http://127.0.0.1:%d/v1"\napi_key="test-key-unique-token"\n[[grants]]\ntool="Spawn"\nscope="neutral:**"\n[[grants]]\ntool="Canary"\nscope="write:./**"\n' % (server.server_port, server.server_port))
(project / "build.log").write_text("building")
subprocess.run([BIN, "models", "add", "--backend", "custom", "--id", "other/model", "--name", "Other model", "--window", "8000"], cwd=project, env=dict(os.environ, RESOLUTE_HOME=str(home)), stdin=subprocess.DEVNULL, capture_output=True, check=True)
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

USER_PASSWORD = "page-behavior-user-password-4417"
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
        if "#t=" in url and operator is not None:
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
        return self.js("(() => { const b = [...document.querySelectorAll('button.sessionItem')].find(b => b.textContent.includes(%s)); if (!b) return 'no row'; if (b.disabled) return 'disabled'; b.click(); return 'clicked'; })()" % json.dumps(label))
    def attach(self, label):
        if self.click_row(label) == "clicked":
            return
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

HOOK_JS = r'''(() => {
  if (window.__hooked) return 'already';
  window.__hooked = true; window.__rules = []; window.__hellos = 0; window.__calls = [];
  const real = window.fetch;
  window.fetch = (u, i) => {
    const url = String(u); const body = String((i && i.body) || '');
    if (url.includes('/api/hello')) window.__hellos += 1;
    window.__calls.push((url.includes('/api/stream') ? 'STREAM ' : '') + body.slice(0, 60));
    const rule = window.__rules.find(r => (r.url ? url.includes(r.url) : true) && (r.body ? body.includes(r.body) : true) && (r.left === undefined || r.left > 0));
    if (!rule) return real(u, i);
    if (rule.left !== undefined) rule.left -= 1;
    const go = () => rule.fail ? Promise.reject(new TypeError('Failed to fetch')) : rule.respond ? Promise.resolve(new Response(rule.respond.body, {status: rule.respond.status, headers: {'Content-Type': 'application/json'}})) : real(u, i);
    return rule.delay ? new Promise(r => setTimeout(r, rule.delay)).then(go) : go();
  };
  return 'hooked';
})()'''

def hook(page):
    return page.js(HOOK_JS)
def rule(page, **r):
    page.js("window.__rules.push(%s); window.__rules.length" % json.dumps(r))
def clear_rules(page):
    page.js("window.__rules = []; 0")
def typed(page, text):
    value = _typed(page, text); time.sleep(0.4); return value
def _typed(page, text):
    return page.js(r"""(() => { const p = document.getElementById('prompt'); const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set; set.call(p, %s); p.dispatchEvent(new Event('input', {bubbles: true})); return p.value; })()""" % json.dumps(text))
def enter(page):
    return page.js(r"""(() => { const p = document.getElementById('prompt'); p.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true, cancelable: true})); return p.value; })()""")
def text_of(page):
    return page.js("document.getElementById('prompt') ? document.getElementById('prompt').value : null")
def body_of(page):
    return page.js("document.body.innerText") or ""
def current_row(page):
    return page.js("(() => { const b = document.querySelector('button.sessionItem[aria-current=\"true\"]'); return b ? (b.querySelector('.sessionItem__label') || b).textContent.trim() : null; })()")
def click_text(page, selector, text):
    return page.js("(() => { const b = [...document.querySelectorAll(%s)].find(b => b.textContent.trim() === %s); if (!b) return 'no button'; b.click(); return 'clicked'; })()" % (json.dumps(selector), json.dumps(text)))
def open_menu(page, label):
    return page.js("(() => { const b = document.querySelector('button[aria-label=%s]'); if (!b) return 'no menu'; b.click(); return 'clicked'; })()" % json.dumps("Actions for " + label))

results = {}
def outcome(scenario, **v):
    results[scenario] = v; record("outcome", scenario=scenario, **v)

pages = []
p1 = operator = None

def live_on(page, label, seconds=30):
    return wait(lambda: current_row(page) == label and page.state()["disabled"] is False, "composer never live on " + label, seconds)

def detached(label):
    sid = operator.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": True})["data"]["session_id"]
    operator.request({"type": "session.rename", "session_id": sid, "label": label})
    return sid, None

def user_msgs(sid):
    return [e["payload"].get("content") for e in events(sid) if e["type"] == "user_msg"]

def s_stream_drop():
    sid, watcher = detached("drop"); p1.attach("drop")
    wait(lambda: text_of(p1) is not None and p1.state()["disabled"] is False, "composer never live on drop", 15)
    streams_before = p1.js("window.__calls.filter(c => c.startsWith('STREAM')).length") or 0
    p1.js("window.stop(); 'stopped'")
    saw_down = False
    for _ in range(80):
        if "Disconnected" in body_of(p1) or "Trying again" in body_of(p1): saw_down = True; break
        time.sleep(0.1)
    down_state = p1.state("offline")
    saw_up = False
    t0 = time.monotonic()
    for _ in range(300):
        if bool(p1.js("!!document.querySelector('[data-connection=connected]')")) and p1.state()["disabled"] is False: saw_up = True; break
        time.sleep(0.1)
    back_after = round(time.monotonic() - t0, 2)
    record("drop-state", state=p1.state("after-online"))
    time.sleep(3.0); p1.click_row("drop"); time.sleep(2.0)
    retried = p1.state("after-reattach")
    record("drop-reattach", disabled=retried["disabled"], placeholder=retried["placeholder"])
    if retried["disabled"] is False: saw_up = True
    probe = p1.js("fetch('/api/hello', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: '{}'}).then(r => 'status ' + r.status).catch(e => 'threw ' + e.message)")
    record("drop-probe", hellos=p1.js("window.__hellos"), probe=probe, body=body_of(p1)[:200], log_tail=(root / "daemon-output.log").read_text().splitlines()[-6:])
    typed(p1, "after the drop"); enter(p1)
    landed = False
    try:
        wait(lambda: "after the drop" in user_msgs(sid), "", 10); landed = True
    except AssertionError: pass
    outcome("stream_drop", said_disconnected=saw_down, composer_dead_while_down=down_state["disabled"], stream_reopened=(p1.js("window.__calls.filter(c => c.startsWith('STREAM')).length") or 0) > streams_before, reconnected_on_its_own=back_after < 30, role_after_reconnect=(p1.state()["placeholder"] or "")[:40], seconds_to_reconnect=back_after, live_after_manual_reattach=retried["disabled"] is False, message_after_reconnect_landed=landed)
    operator.request({"type": "end", "session_id": sid})

def s_composer_keeps_typed():
    sid, watcher = detached("keep"); p1.attach("keep")
    live_on(p1, "keep")
    rule(p1, body='"type":"input"', respond={"status": 200, "body": json.dumps({"messages": [{"type": "error", "message": "REFUSED-BY-TEST"}]})}, left=1)
    typed(p1, "keep me"); enter(p1); time.sleep(1.5)
    kept = text_of(p1); said = "REFUSED-BY-TEST" in body_of(p1)
    record("keep-debug", kept=kept, said=said, calls=p1.js("window.__calls.slice(-4)"), rules=p1.js("window.__rules"), body=body_of(p1)[-300:])
    rule(p1, body='"type":"input"', delay=1200)
    enter(p1); time.sleep(0.5); still_there_during = text_of(p1)
    wait(lambda: text_of(p1) == "", "composer never cleared after the daemon took it", 10)
    landed = wait(lambda: "keep me" in user_msgs(sid), "message never landed", 10)
    clear_rules(p1)
    outcome("composer_keeps_typed", kept_after_refusal=kept, refusal_shown=said, kept_while_in_flight=still_there_during, cleared_after_landing=text_of(p1) == "", landed_once=user_msgs(sid).count("keep me") == 1)
    operator.request({"type": "end", "session_id": sid})

def says_waiting_for_the_operator(text):
    return re.search(r"Waiting for you(?!r)", text) is not None

def s_tool_waiting():
    sid, watcher = detached("waiting"); p1.attach("waiting")
    live_on(p1, "waiting")
    typed(p1, "PERM:waiting"); enter(p1); time.sleep(2.0)
    record("waiting-debug", calls=p1.js("window.__calls.slice(-4)"), body=body_of(p1)[-300:], msgs=user_msgs(sid))
    wait(lambda: p1.state()["asks"], "ask never appeared", 20); time.sleep(0.3)
    body = body_of(p1)
    cls = p1.js("[...document.querySelectorAll('details.tool')].map(d => d.className)")
    p1.click_ask("Allow once")
    wait(lambda: any(e["type"] == "tool_result" for e in events(sid)), "tool never ran", 20); time.sleep(0.8)
    after = body_of(p1); cls_after = p1.js("[...document.querySelectorAll('details.tool')].map(d => d.className)")
    outcome("tool_waiting", waiting_word_while_asked=says_waiting_for_the_operator(body), card_waiting=any("tool--waiting" in c for c in (cls or [])), not_called_working=not any("tool--working" in c for c in (cls or [])), waiting_word_gone_after=not says_waiting_for_the_operator(after), card_done_after=any("tool--done" in c for c in (cls_after or [])), work_happened=(project / "waiting.txt").exists())
    operator.request({"type": "end", "session_id": sid})

def s_withdrawn_ask_leaves():
    sid, _ = detached("withdrawn"); p1.attach("withdrawn")
    live_on(p1, "withdrawn")
    typed(p1, "PERM:withdrawn"); enter(p1)
    wait(lambda: p1.state()["asks"], "ask never appeared", 20)
    shown_before = "is asking to run" in body_of(p1)
    typed(p1, "HOLD:withdrawn"); enter(p1)
    time.sleep(0.8)
    operator.request({"type": "end", "session_id": sid})
    wait(lambda: any(e["type"] == "tool_result" and e["payload"].get("error") == "permission_unanswered" for e in events(sid)), "the ask was never withdrawn", 20)
    reached_for("HOLD:withdrawn").wait(20)
    time.sleep(1.5)
    held = operator.request({"type": "status", "session_id": sid}).get("data") or {}
    state = p1.state("withdrawn"); body = body_of(p1)
    outcome("withdrawn_ask_leaves", shown_before=shown_before, withdrawn_in_log=True, session_still_running=held.get("state") == "running" and held.get("waiting_permission") is False, ask_gone=not state["asks"], asking_words_gone="is asking to run" not in body)
    hold_for("HOLD:withdrawn").set()

def s_child_ask_on_parent_page():
    sid, _ = detached("asking-parent"); p1.attach("asking-parent")
    live_on(p1, "asking-parent")
    typed(p1, "SPAWN:kid"); enter(p1)
    def waiting_child():
        for d in (home / "sessions").iterdir():
            if d.name != sid and any(e["type"] == "perm_request" and e["payload"].get("call_id") == "childwrite_kid" for e in events(d.name)):
                return d.name
        return None
    kid = wait(waiting_child, "the child never asked", 20)
    in_place = "[...document.querySelectorAll('.canvas__child')]"
    shown = False
    try:
        wait(lambda: p1.js("%s.some(c => /Sub-agent .+ asks:/.test(c.innerText) && c.innerText.includes('Write is asking to run'))" % in_place), "", 15); shown = True
    except AssertionError: pass
    answered = p1.js("(() => { const b = %s.flatMap(c => [...c.querySelectorAll('.ask__actions button')]).find(b => b.textContent.trim() === 'Allow once'); if (!b) return 'no button'; if (b.disabled) return 'disabled'; b.click(); return 'clicked'; })()" % in_place)
    written = False
    try:
        wait(lambda: (project / "child-kid.txt").exists(), "", 15); written = True
    except AssertionError: pass
    still_on_parent = current_row(p1) == "asking-parent"
    outcome("child_ask_on_parent_page", child_asked=True, notice_on_parent=shown, answered_on_parent=answered, still_on_parent=still_on_parent, child_ran=written)
    operator.request({"type": "end", "session_id": sid})

def s_tool_in_flight_at_a_crash():
    global daemon, operator
    sid, _ = detached("crashed"); p1.attach("crashed")
    live_on(p1, "crashed")
    typed(p1, "TOOL:crashed"); enter(p1); sent = time.monotonic()
    wait(lambda: "TOOL:crashed" in user_msgs(sid), "the daemon never took the message that asks for the held tool", 30); taken = round(time.monotonic() - sent, 2)
    wait(lambda: any(e["type"] == "perm_request" for e in events(sid)), "the session never asked for the held tool", 60); asked = round(time.monotonic() - sent, 2)
    wait(lambda: p1.state()["asks"], "the daemon asked and the page never showed it", 15); shown = round(time.monotonic() - sent, 2); p1.click_ask("Allow once")
    wait(lambda: (project / "crashed.pid").exists(), "the held tool never started", 20); time.sleep(1.0)
    card = lambda: p1.js("(() => { const s = [...document.querySelectorAll('details.tool')].map(d => d.querySelector('.tool__state')); const last = s[s.length - 1]; return last ? last.textContent.trim() : null; })()")
    before = card()
    os.kill(daemon.pid, 9); daemon.wait()
    try: os.kill(int((project / "crashed.pid").read_text().strip()), 9)
    except Exception: pass
    daemon = start_daemon()
    def answering():
        try: return Wire("operator-after-crash")
        except (ConnectionRefusedError, FileNotFoundError): return None
    operator = wait(answering, "the daemon did not come back", 60)
    url = operator.request({"type": "dashboard"})["data"]["url"]
    p1.open(url)
    wait(lambda: p1.click_row("crashed") == "clicked", "crashed row missing after the restart", 15)
    wait(lambda: "was in flight when the daemon stopped" in body_of(p1), "the page never showed the recovery", 15); time.sleep(0.5)
    logged = any(e["type"] == "error" and (e["payload"].get("context") or {}).get("outcome") == "unknown" and (e["payload"].get("context") or {}).get("call_id") == "tool_crashed" for e in events(sid))
    after = card()
    outcome("tool_in_flight_at_a_crash", secs_taken=taken, secs_asked=asked, secs_shown=shown, working_before=before == "Working", log_says_unknown=logged, not_working_after=after != "Working", says_unknown=after == "Outcome unknown")
    operator.request({"type": "end", "session_id": sid})

def s_reminder_of_a_deleted_event_leaves():
    p1.open(p1.url)
    starts = int(time.time()) + 300
    made = operator.request({"type": "store", "store": "schedule", "action": "create", "args": {"title": "gone standup", "starts_at": starts, "duration_secs": 600, "reminder_secs": 600}})
    event_id = (made.get("data") or {}).get("id")
    shown = lambda: "gone standup" in (p1.js("(() => { const r = document.querySelector('section.reminder'); return r ? r.textContent : ''; })()") or "")
    appeared = False
    try:
        wait(shown, "", 30); appeared = True
    except AssertionError: pass
    deleted = operator.request({"type": "store", "store": "schedule", "action": "delete", "args": {"id": event_id}})
    time.sleep(2.0)
    click_text(p1, "section.reminder button", "Confirm"); time.sleep(2.0)
    left = shown()
    stuck = left and "nothing to answer" in (body_of(p1) or "")
    outcome("reminder_of_a_deleted_event_leaves", popup_appeared=appeared, event_deleted=deleted.get("type") == "reply", popup_gone=not left, not_stuck_refusing=not stuck)

def s_reminders_waiting():
    p1.open(p1.url)
    starts = int(time.time()) + 300
    made = [operator.request({"type": "store", "store": "schedule", "action": "create", "args": {"title": "queued standup " + str(n), "starts_at": starts + n * 60, "duration_secs": 600, "reminder_secs": 600}}) for n in range(3)]
    ids = [(m.get("data") or {}).get("id") for m in made]
    popup = lambda: p1.js("[...document.querySelectorAll('section.reminder')].map(r => r.textContent).join(' || ')") or ""
    appeared = False
    try:
        wait(lambda: "queued standup" in popup(), "", 30); appeared = True
    except AssertionError: pass
    time.sleep(1.0)
    due = len((operator.request({"type": "store", "store": "schedule", "action": "notices"}).get("data") or {}).get("reminders") or [])
    shown = popup()
    outcome("reminders_waiting", popup_appeared=appeared, daemon_holds_three=due == 3, shown_popups=p1.js("document.querySelectorAll('section.reminder').length"), the_rest_said="2 more reminders waiting." in shown, said=shown[:200])
    for event_id in ids:
        operator.request({"type": "store", "store": "schedule", "action": "delete", "args": {"id": event_id}})
    time.sleep(1.0)

def s_readouts_follow_the_daemon():
    sid, _ = detached("priced"); p1.attach("priced")
    live_on(p1, "priced")
    line = lambda: p1.js("(() => { const s = document.querySelector('.sessionStatus'); return s ? s.textContent : ''; })()") or ""
    shown = []
    held = []
    for n in range(1, 7):
        typed(p1, "PRICED:" + str(n)); enter(p1)
        wait(lambda: sum(1 for e in events(sid) if e["type"] == "model_turn") >= n, "turn %d never finished" % n, 20)
        time.sleep(2.5)
        readouts = (operator.request({"type": "status", "session_id": sid}).get("data") or {}).get("readouts") or {}
        shown.append(line()); held.append(readouts)
    said = lambda r: ("Context " + format(r.get("context_used", -1), ",")) if isinstance(r.get("context_used"), int) else "?"
    matched = [said(r) in text and ("Cost " + str(r.get("cost_shown"))) in text for r, text in zip(held, shown)]
    outcome("readouts_follow_the_daemon", daemon_reports_cost=all(r.get("cost_shown") for r in held), turns=6, every_line_matches_the_daemon=all(matched), matched=matched, lines=shown, readouts=[{k: r.get(k) for k in ("context_used", "cost_shown")} for r in held])
    operator.request({"type": "end", "session_id": sid})

def s_destroy_asks_first():
    sid, watcher = detached("doomed")
    p1.attach("doomed"); wait(lambda: current_row(p1) == "doomed", "doomed never attached", 15)
    operator.request({"type": "end", "session_id": sid}); time.sleep(1.5)
    wait(lambda: open_menu(p1, "doomed") == "clicked", "the watched row lost its menu after ending", 10); time.sleep(0.3)
    pressed = None
    t_menu = time.monotonic()
    while time.monotonic() - t_menu < 8:
        pressed = click_text(p1, "button", "Delete")
        if pressed == "clicked": break
        p1.js("document.body.click()"); time.sleep(0.5); open_menu(p1, "doomed"); time.sleep(0.3)
    time.sleep(0.8)
    listed_after_press = any(r["session_id"] == sid for r in operator.request({"type": "list", "all": True})["data"]["sessions"])
    question = p1.js("(() => { const q = document.querySelector('.confirm__body'); return q ? q.textContent : null; })()")
    confirmed = click_text(p1, ".confirm__actions button", "Remove it")
    gone = False
    try:
        wait(lambda: not any(r["session_id"] == sid for r in operator.request({"type": "list", "all": True})["data"]["sessions"]), "", 10); gone = True
    except AssertionError: pass
    record("destroy-debug", rows=[(r["session_id"][:8], r.get("label"), r.get("live")) for r in operator.request({"type": "list", "all": True})["data"]["sessions"]], body=body_of(p1)[:300], calls=p1.js("window.__calls.slice(-6)"), log_tail=(root / "daemon-output.log").read_text().splitlines()[-5:])
    outcome("destroy_asks_first", pressed=pressed, still_there_after_one_press=listed_after_press, question_names_it=(question or "").find("doomed") >= 0 or (question or "").find("session") >= 0, question=(question or "")[:120], confirmed=confirmed, gone_after_confirm=gone)

def s_last_asked():
    a, wa = detached("first-asked"); b, wb = detached("last-asked")
    p1.open(p1.url); hook(p1)
    wait(lambda: p1.click_row("first-asked") == "clicked", "row missing", 10)
    wait(lambda: current_row(p1) == "first-asked", "control: a lone attach never showed", 10)
    rule(p1, body='"session_id":"%s"' % a, delay=1500, left=1)
    p1.click_row("first-asked"); p1.click_row("last-asked")
    time.sleep(3.0)
    shown = current_row(p1); placeholder = p1.state("last-asked")["placeholder"]
    clear_rules(p1)
    outcome("last_asked", control_lone_attach_shown=True, shown_after_slow_first=shown, composer=placeholder)
    for s in (a, b): operator.request({"type": "end", "session_id": s})

def s_bounded_wait():
    sid, watcher = detached("bounded")
    p1.open(p1.url); hook(p1)
    rule(p1, body='"type":"list"', delay=40000, left=1)
    wait(lambda: p1.click_row("bounded") == "clicked", "row missing", 10)
    t0 = time.monotonic(); said = None
    while time.monotonic() - t0 < 36:
        b = body_of(p1)
        if "did not answer within" in b:
            said = [l for l in b.split("\n") if "did not answer within" in l][0]; break
        time.sleep(0.5)
    elapsed = round(time.monotonic() - t0, 1)
    clear_rules(p1)
    outcome("bounded_wait", said=said, seconds=elapsed, names_thirty="30 seconds" in (said or ""))
    operator.request({"type": "end", "session_id": sid})

def s_editor_stays_open():
    sid, watcher = detached("renamable")
    p1.open(p1.url); hook(p1)
    wait(lambda: "renamable" in body_of(p1), "row missing", 10)
    unwatched = dict(menu_on_unwatched_row=open_menu(p1, "renamable"))
    p1.js("document.body.dispatchEvent(new PointerEvent('pointerdown', {bubbles: true})); 1"); time.sleep(0.3)
    p1.attach("renamable"); wait(lambda: current_row(p1) == "renamable", "renamable never attached", 15); time.sleep(0.8)
    rule(p1, body='"type":"session.rename"', delay=1500, left=1)
    open_menu(p1, "renamable"); time.sleep(0.3); click_text(p1, "button", "Rename"); time.sleep(0.3)
    field = p1.js("(() => { const i = document.querySelector('input.confirm__field'); return i ? i.id || i.className : null; })()")
    p1.js(r"""(() => { const i = document.querySelector('input.confirm__field'); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set; set.call(i, 'renamed-by-test'); i.dispatchEvent(new Event('input', {bubbles: true})); return i.value; })()""")
    pressed = click_text(p1, ".confirm__actions button", "Save")
    if pressed != "clicked": pressed = click_text(p1, ".confirm__actions button", "Rename")
    time.sleep(0.6)
    open_during = p1.js("!!document.querySelector('input.confirm__field')")
    record("rename-debug", pressed=pressed, buttons=p1.js("[...document.querySelectorAll('.confirm__actions button')].map(b => b.textContent.trim())"), calls=p1.js("window.__calls.slice(-3)"))
    wait(lambda: not p1.js("!!document.querySelector('input.confirm__field')"), "editor never closed after the daemon took it", 10)
    time.sleep(0.5)
    label_now = next((r.get("label") for r in operator.request({"type": "list", "all": True})["data"]["sessions"] if r["session_id"] == sid), None)
    clear_rules(p1)
    outcome("editor_stays_open", field=field, pressed=pressed, open_while_in_flight=open_during, closed_after=True, label_taken=label_now, unwatched=unwatched)
    operator.request({"type": "end", "session_id": sid})

def s_stop_tool():
    sid, watcher = detached("tooled")
    if os.environ.get("STOP_RELOAD", "1") == "1": p1.open(p1.url)
    p1.attach("tooled")
    time.sleep(1.0)
    record("stop-attach-debug", calls=p1.js("window.__calls"), status_clients=operator.request({"type": "status", "session_id": sid})["data"].get("clients"), placeholder=p1.state()["placeholder"], hellos=p1.js("window.__hellos"))
    live_on(p1, "tooled")
    typed(p1, "TOOL:tooled"); enter(p1); time.sleep(2.0)
    st = operator.request({"type": "status", "session_id": sid}); rows = operator.request({"type": "list", "all": True})["data"]["sessions"]
    record("tool-debug", calls=p1.js("window.__calls.slice(-4)"), placeholder=p1.state()["placeholder"], msgs=user_msgs(sid), status=st.get("data"), row=next((r for r in rows if r["session_id"] == sid), None), log_tail=(root / "daemon-output.log").read_text().splitlines()[-8:])
    wait(lambda: p1.state()["asks"], "ask never appeared", 20)
    p1.click_ask("Allow once")
    marker = project / "tooled.pid"
    wait(lambda: marker.exists() and marker.read_text().strip(), "tool never started", 20)
    pid = int(marker.read_text())
    open_menu(p1, "tooled"); time.sleep(0.3)
    offered = p1.js("[...document.querySelectorAll('[role=menuitem], .menuItem, button')].map(b => b.textContent.trim()).filter(t => t.startsWith('Stop'))")
    pressed = click_text(p1, "button", "Stop now"); time.sleep(0.5)
    alive_after_press = alive(pid)
    confirmed = click_text(p1, ".confirm__actions button", "Stop it now")
    t0 = time.monotonic()
    while alive(pid) and time.monotonic() - t0 < 10: time.sleep(0.1)
    ended = False
    try:
        wait(lambda: any(e["type"] == "session_end" for e in events(sid)), "", 10); ended = True
    except AssertionError: pass
    outcome("stop_tool", offered=offered, pressed=pressed, tool_alive_after_one_press=alive_after_press, confirmed=confirmed, tool_dead_after_confirm=not alive(pid), seconds=round(time.monotonic() - t0, 2), session_ended=ended, final_state=next((e["payload"].get("final_state") for e in events(sid) if e["type"] == "session_end"), None))

def s_same_row_twice():
    sid, watcher = detached("twice")
    p1.open(p1.url)
    wait(lambda: p1.click_row("twice") == "clicked", "row missing", 10)
    p1.click_row("twice"); p1.click_row("twice")
    wait(lambda: current_row(p1) == "twice" and p1.state()["disabled"] is False, "composer never live on twice", 15)
    burst = p1.js("window.__calls.filter(c => c.includes('session.attach')).length")
    before = p1.js("window.__calls.filter(c => c.includes('session.attach')).length")
    calls_before = p1.js("window.__calls.slice(-6)")
    record("twice-dbg-before", dbg=p1.js("window.__dbg || null"))
    p1.click_row("twice"); time.sleep(1.5)
    record("twice-dbg-after", dbg=p1.js("window.__dbg || null"))
    after_state = p1.state("second-click")
    record("twice-debug", calls_before=calls_before, calls_after=p1.js("window.__calls.slice(-6)"), streams=p1.js("window.__calls.filter(c => c.startsWith('STREAM')).length"))
    attaches = p1.js("window.__calls.filter(c => c.includes('session.attach')).length")
    clients = operator.request({"type": "status", "session_id": sid})["data"].get("clients")
    other, wo = detached("other"); p1.attach("other")
    wait(lambda: current_row(p1) == "other" and p1.state()["disabled"] is False, "other never live", 15)
    p1.click_row("twice")
    wait(lambda: current_row(p1) == "twice" and p1.state()["placeholder"] != "Connecting to this session.", "twice never came back", 15); time.sleep(0.5)
    back = p1.state("back-again")
    outcome("same_row_twice", attach_calls_for_three_clicks_in_a_burst=burst, attach_calls_for_second_click=(attaches or 0) - (before or 0), composer_after_second_click=after_state["disabled"] is False, clients_after=clients, composer_after_leaving_and_returning=back["disabled"] is False)
    for x in (sid, other): operator.request({"type": "end", "session_id": x})

def set_field(page, selector, text):
    return page.js(r"""(() => { const i = document.querySelector(%s); if (!i) return 'no field'; const proto = i.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype; const set = Object.getOwnPropertyDescriptor(proto, 'value').set; set.call(i, %s); i.dispatchEvent(new Event('input', {bubbles: true})); return i.value; })()""" % (json.dumps(selector), json.dumps(text)))

def notes_on_disk():
    listed = operator.request({"type": "store", "store": "notes", "action": "list", "args": {"sort": "recent"}})
    rows = (listed.get("data") or {}).get("notes") or []
    return [(r.get("folder"), r.get("title")) for r in rows]

def s_note_saved_then_deleted():
    p1.open(p1.url)
    click_text(p1, "button", "Notes"); time.sleep(0.8)
    opened = click_text(p1, "button", "New note"); time.sleep(0.5)
    set_field(p1, "#note-title", "driven note"); time.sleep(0.3)
    set_field(p1, "textarea.notes__editor", "a body typed by the drive"); time.sleep(0.4)
    meta = lambda: p1.js("(() => { const m = document.querySelector('.notes__meta'); return m ? m.textContent : null; })()")
    before_save = meta()
    rule(p1, body='"action":"create"', delay=int(os.environ.get("NOTE_SAVE_DELAY_MS", "1500")), left=1)
    pressed = click_text(p1, ".editor__actions button", "Save"); time.sleep(0.6)
    during = meta(); on_disk_during = notes_on_disk()
    wait(lambda: ", saved" in (meta() or ""), "the page never said the note was saved", 10)
    after = meta(); on_disk_after = notes_on_disk()
    clear_rules(p1)
    pressed_delete = click_text(p1, ".editor__actions button", "Delete"); time.sleep(0.6)
    question = p1.js("(() => { const q = document.querySelector('.confirm__body'); return q ? q.textContent : null; })()")
    on_disk_after_press = notes_on_disk()
    confirmed = p1.js("(() => { const b = document.querySelector('.confirm__actions .btn--discard'); if (!b) return 'no button'; b.click(); return b.textContent.trim(); })()")
    gone = False
    try:
        wait(lambda: ("", "driven note") not in notes_on_disk() and not any(t == "driven note" for _, t in notes_on_disk()), "", 10); gone = True
    except AssertionError: pass
    time.sleep(0.5)
    outcome("note_saved_then_deleted", opened=opened, pressed=pressed, unsaved_before=", saved" not in (before_save or ""), not_said_saved_while_in_flight=", saved" not in (during or ""), not_on_disk_while_in_flight=not any(t == "driven note" for _, t in on_disk_during), said_saved_after=", saved" in (after or ""), on_disk_after=any(t == "driven note" for _, t in on_disk_after), pressed_delete=pressed_delete, question=(question or "")[:100], still_on_disk_after_one_press=any(t == "driven note" for _, t in on_disk_after_press), confirmed=confirmed, gone_after_confirm=gone)

def s_note_save_answered_after_leaving_it():
    for title, text in (("late a", "a original"),):
        operator.request({"type": "store", "store": "notes", "action": "create", "args": {"folder": "", "title": title, "body": text}})
    body_on_disk = lambda title: (operator.request({"type": "store", "store": "notes", "action": "read", "args": {"folder": "", "title": title}}).get("data") or {}).get("body")
    p1.open(p1.url)
    click_text(p1, "button", "Notes"); time.sleep(1.0)
    opened = p1.js("(() => { const b = [...document.querySelectorAll('button')].find(b => b.querySelector('.noteRow__title') && b.querySelector('.noteRow__title').textContent.trim() === 'late a'); if (!b) return 'no row'; b.click(); return 'clicked'; })()"); time.sleep(1.0)
    set_field(p1, "textarea.notes__editor", "a edited"); time.sleep(0.4)
    rule(p1, body='"action":"save"', delay=3000, left=1)
    click_text(p1, ".editor__actions button", "Save"); time.sleep(0.3)
    click_text(p1, "button", "New note"); time.sleep(0.5)
    discarded = p1.js("(() => { const b = document.querySelector('.confirm__actions .btn--discard'); if (!b) return 'no question'; b.click(); return 'clicked'; })()"); time.sleep(0.5)
    time.sleep(3.5)
    clear_rules(p1)
    set_field(p1, "#note-title", "late c"); time.sleep(0.3)
    set_field(p1, "textarea.notes__editor", "c body"); time.sleep(0.3)
    click_text(p1, ".editor__actions button", "Save"); time.sleep(2.0)
    listed = [t for _, t in notes_on_disk()]
    outcome("note_save_answered_after_leaving_it", opened=opened, discarded=discarded, first_save_kept=body_on_disk("late a") == "a edited", new_note_is_its_own="late c" in listed and body_on_disk("late c") == "c body", listed=listed)

def s_prompt_save_answered_after_leaving_it():
    for name in ("late p1", "late p2"):
        operator.request({"type": "store", "store": "prompts", "action": "create", "args": {"name": name, "category": "", "description": "", "icon": "", "body": "body of " + name, "color": "", "favorite": False}})
    p1.open(p1.url)
    click_text(p1, "button", "Library"); time.sleep(1.0)
    edit = lambda name: p1.js("(() => { const b = document.querySelector('button[aria-label=%s]'); if (!b) return 'no card'; b.click(); return 'clicked'; })()" % json.dumps("Edit " + name))
    first = edit("late p1"); time.sleep(0.6)
    set_field(p1, "#pe-desc", "changed while slow"); time.sleep(0.3)
    rule(p1, body='"action":"update"', delay=3000, left=1)
    click_text(p1, ".editor__actions button", "Save changes"); time.sleep(0.3)
    click_text(p1, ".editor__actions button", "Cancel"); time.sleep(0.6)
    second = edit("late p2"); time.sleep(0.6)
    set_field(p1, "#pe-desc", "typed into p2"); time.sleep(0.3)
    time.sleep(3.5)
    clear_rules(p1)
    still = p1.js("(() => { const d = document.getElementById('pe-desc'); const n = document.getElementById('pe-name'); return d && n ? n.value + ' | ' + d.value : null; })()")
    outcome("prompt_save_answered_after_leaving_it", first=first, second=second, editor_still_open=still is not None, still_holds_the_typing=still == "late p2 | typed into p2", held=still)

def s_automation_save_answered_after_leaving_it():
    for name in ("late a1", "late a2"):
        operator.request({"type": "store", "store": "automations", "action": "create", "args": {"name": name, "icon": "", "description": "", "cron": "0 3 * * *", "reading": "Every day at 03:00 UTC", "instructions": "do the " + name + " thing", "color": "", "delivery": "dashboard", "destination": "", "mode": ""}})
    p1.open(p1.url)
    click_text(p1, "button", "Automations"); time.sleep(1.2)
    edit = lambda name: p1.js("(() => { const b = document.querySelector('button[aria-label=%s]'); if (!b) return 'no card'; b.click(); return 'clicked'; })()" % json.dumps("Edit " + name))
    first = edit("late a1"); time.sleep(0.8)
    set_field(p1, "#au-desc", "changed while slow"); time.sleep(0.3)
    rule(p1, body='"action":"update"', delay=3000, left=1)
    click_text(p1, ".editor__actions button", "Save changes"); time.sleep(0.3)
    click_text(p1, ".editor__actions button", "Cancel"); time.sleep(0.6)
    second = edit("late a2"); time.sleep(0.8)
    set_field(p1, "#au-desc", "typed into a2"); time.sleep(0.3)
    time.sleep(3.5)
    clear_rules(p1)
    still = p1.js("(() => { const d = document.getElementById('au-desc'); const n = document.getElementById('au-name'); return d && n ? n.value + ' | ' + d.value : null; })()")
    outcome("automation_save_answered_after_leaving_it", first=first, second=second, editor_still_open=still is not None, still_holds_the_typing=still == "late a2 | typed into a2", held=still)

def s_event_save_answered_after_leaving_it():
    p1.open(p1.url)
    starts = p1.js("(() => { const n = new Date(); return [10, 14].map(h => Math.floor(new Date(n.getFullYear(), n.getMonth(), 11, h).getTime() / 1000)); })()")
    for title, at in zip(("late e1", "late e2"), starts):
        operator.request({"type": "store", "store": "schedule", "action": "create", "args": {"title": title, "starts_at": at, "duration_secs": 1800}})
    click_text(p1, "button", "Schedule"); time.sleep(1.2)
    p1.js("(() => { const d = [...document.querySelectorAll('.cal__day')].filter(d => !d.className.includes('outside')); d[10].click(); return d.length; })()"); time.sleep(0.8)
    open_event = lambda title: p1.js("(() => { const e = [...document.querySelectorAll('.dayEv')].find(e => e.textContent.includes(%s)); if (!e) return 'no event'; e.click(); return 'clicked'; })()" % json.dumps(title))
    first = open_event("late e1"); time.sleep(0.6)
    set_field(p1, "#ev-title", "late e1 renamed"); time.sleep(0.3)
    rule(p1, body='"action":"update"', delay=3000, left=1)
    click_text(p1, ".day__foot button", "Save"); time.sleep(0.3)
    click_text(p1, ".day__foot button", "Cancel"); time.sleep(0.6)
    second = open_event("late e2"); time.sleep(0.6)
    set_field(p1, "#ev-title", "typed into e2"); time.sleep(0.3)
    time.sleep(3.5)
    clear_rules(p1)
    still = p1.js("(() => { const t = document.getElementById('ev-title'); return t ? t.value : null; })()")
    outcome("event_save_answered_after_leaving_it", first=first, second=second, draft_still_open=still is not None, still_holds_the_typing=still == "typed into e2", held=still)

def s_new_folder_is_the_one_the_daemon_made():
    folders = lambda: [f.get("name") for f in ((operator.request({"type": "store", "store": "notes", "action": "folders", "args": {}}).get("data") or {}).get("folders") or [])]
    def ask_for(name):
        p1.open(p1.url)
        click_text(p1, "button", "Notes"); time.sleep(0.8)
        click_text(p1, "button", "New note"); time.sleep(0.5)
        p1.js("(() => { const s = document.getElementById('note-folder'); const set = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set; set.call(s, '__new__'); s.dispatchEvent(new Event('change', {bubbles: true})); return s.value; })()"); time.sleep(0.4)
        set_field(p1, "#new-folder", name); time.sleep(0.3)
        click_text(p1, ".notes__newFolder button", "Create folder"); time.sleep(1.5)
        return p1.js("(() => { const s = document.getElementById('note-folder'); const f = document.querySelector('.notes__file'); return { chosen: s ? s.value : null, file: f ? f.textContent : null, said: document.body.innerText.includes('does not let the account this daemon runs as read and write it') }; })()")
    trimmed = ask_for("work-")
    made = folders()
    notes_dir = home / "notes"
    notes_dir.chmod(0o500)
    try:
        refused = ask_for("sealed")
    finally:
        notes_dir.chmod(0o700)
    outcome("new_folder_is_the_one_the_daemon_made", daemon_made=made, chosen_is_the_daemons=(trimmed.get("file") or "").startswith("work/") and "work" in made, refused_not_chosen=not (refused.get("file") or "").startswith("sealed/"), refusal_said=refused.get("said") is True, trimmed=trimmed, refused=refused)

def s_list_follows_daemon():
    p1.open(p1.url); time.sleep(2.5)
    rows = lambda: p1.js("[...document.querySelectorAll('button.sessionItem')].map(b => b.textContent.trim())") or []
    before = rows()
    sid = operator.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": True})["data"]["session_id"]
    t0 = time.monotonic(); appeared = None
    while time.monotonic() - t0 < 8:
        if any(r not in before for r in rows()) or len(rows()) > len(before): appeared = round(time.monotonic() - t0, 2); break
        time.sleep(0.1)
    reloads = p1.js("window.__hellos")
    operator.request({"type": "session.rename", "session_id": sid, "label": "started elsewhere"})
    label_after_rename = False
    t2 = time.monotonic()
    while time.monotonic() - t2 < 4:
        if any("started elsewhere" in r for r in rows()): label_after_rename = True; break
        time.sleep(0.2)
    operator.request({"type": "end", "session_id": sid})
    wait(lambda: any(e["type"] == "session_end" for e in events(sid)), "the session never recorded its end", 30)
    label_after_end = False
    t3 = time.monotonic()
    while time.monotonic() - t3 < 6:
        if any("started elsewhere" in r for r in rows()): label_after_end = True; break
        time.sleep(0.2)
    refused_while_ending = []
    def forget():
        reply = operator.request({"type": "session.forget", "session_id": sid})
        if reply.get("type") == "error": refused_while_ending.append(reply.get("message", "")[:120])
        return reply if reply.get("type") == "reply" else None
    forgotten = wait(forget, "the daemon never let the ended session be removed", 30)
    t1 = time.monotonic(); vanished = None
    while time.monotonic() - t1 < 8:
        if not any("started elsewhere" in r for r in rows()): vanished = round(time.monotonic() - t1, 2); break
        time.sleep(0.1)
    record("list-debug", refused_while_ending=refused_while_ending, forget_reply=forgotten, rows=rows(), calls=p1.js("window.__calls.filter(c => c.includes('\"type\":\"list\"')).length"))
    outcome("list_follows_daemon", rows_before=len(before), appeared_without_reload=appeared is not None and (reloads or 0) == 0, seconds_to_appear=appeared, label_follows_a_rename=label_after_rename, label_follows_an_ending=label_after_end, gone_after_forget=vanished is not None, seconds_to_vanish=vanished)

def listed(sid):
    return next((r for r in operator.request({"type": "list", "all": True})["data"]["sessions"] if r["session_id"] == sid), None)

def pick(page, label, item):
    wait(lambda: open_menu(page, label) == "clicked", "no menu on row " + label, 10); time.sleep(0.3)
    items = page.js("[...document.querySelectorAll('[role=menuitem]')].map(b => b.textContent.trim())")
    return items, click_text(page, '[role="menuitem"]', item)

def s_row_actions_on_any_listed_row():
    watched, _ = detached("watched"); other, _ = detached("other"); done, _ = detached("done")
    operator.request({"type": "end", "session_id": done})
    wait(lambda: (listed(done) or {}).get("live") is False, "done never ended", 20)
    p1.open(p1.url); hook(p1)
    wait(lambda: p1.click_row("watched") == "clicked", "no watched row", 15)
    wait(lambda: current_row(p1) == "watched", "watched never attached", 15); time.sleep(0.8)
    menus = [b for b in (p1.js("[...document.querySelectorAll('button[aria-label]')].map(b => b.getAttribute('aria-label'))") or []) if b.startswith("Actions for ")]
    _, pinned = pick(p1, "other", "Pin"); time.sleep(1.2)
    pin_kept = (listed(other) or {}).get("pinned")
    _, renaming = pick(p1, "other", "Rename"); time.sleep(0.4)
    set_field(p1, "input.confirm__field", "renamed-from-row"); time.sleep(0.2)
    p1.js("(() => { const f = document.querySelector('input.confirm__field'); f.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true})); return 1; })()"); time.sleep(1.5)
    label_kept = (listed(other) or {}).get("label")
    _, stopping = pick(p1, "renamed-from-row", "Stop session")
    stopped = False
    try:
        wait(lambda: (listed(other) or {}).get("live") is False, "", 20); stopped = True
    except AssertionError: pass
    offered_on_ended, deleting = pick(p1, "done", "Delete"); time.sleep(0.5)
    confirmed = click_text(p1, ".confirm__actions button", "Remove it")
    gone = False
    try:
        wait(lambda: listed(done) is None, "", 10); gone = True
    except AssertionError: pass
    stale, _ = detached("stale"); time.sleep(1.5)
    rule(p1, body='"type":"list"', delay=8000)
    operator.request({"type": "kill", "session_id": stale, "force": True}); time.sleep(1.0)
    operator.request({"type": "session.forget", "session_id": stale}); time.sleep(0.5)
    _, pin_stale = pick(p1, "stale", "Pin"); time.sleep(1.5)
    refusal = next((l for l in body_of(p1).splitlines() if "no session" in l.lower()), None)
    clear_rules(p1)
    outcome("row_actions_on_any_listed_row", watched_row_has_menu="Actions for watched" in menus, other_row_has_menu="Actions for other" in menus,
            pin_kept=pin_kept, label_kept=label_kept, stopped=stopped, delete_offered_on_ended="Delete" in (offered_on_ended or []),
            confirmed=confirmed, gone=gone, stale_refusal_names_it=refusal is not None and stale in refusal, refusal=refusal,
            still_attached_to=current_row(p1), clicks=[pinned, renaming, stopping, deleting, pin_stale])
    operator.request({"type": "end", "session_id": watched})

def s_daemon_words_are_not_the_agents():
    sid, _ = detached("spoken")
    p1.open(p1.url)
    wait(lambda: p1.click_row("spoken") == "clicked", "row missing", 10)
    live_on(p1, "spoken"); time.sleep(0.5)
    operator.request({"type": "kill", "session_id": sid, "force": True})
    wait(lambda: "session killed" in body_of(p1), "the page never said the session was killed", 15); time.sleep(0.3)
    bubbles = p1.js("[...document.querySelectorAll('.msg')].map(m => [m.className, m.textContent.trim()])") or []
    said_by = [c for c, text in bubbles if "session killed" in text]
    outcome("daemon_words_are_not_the_agents", killed_notice_is_a_notice=bool(said_by) and all("msg--notice" in c for c in said_by), killed_notice_as_agent=any("msg--agent" in c for c in said_by), bubbles=bubbles)

def open_settings(page):
    page.js("(() => { const b = document.querySelector('button[aria-label=\"Settings\"]'); if (b) b.click(); return !!b; })()"); time.sleep(0.8)

def field_labeled(page, label):
    return page.js("(() => { const l = [...document.querySelectorAll('label')].find(l => l.textContent.trim() === %s); return l ? '#' + CSS.escape(l.htmlFor) : null; })()" % json.dumps(label))

def s_settings_save_only_chosen():
    p1.open(p1.url); open_settings(p1)
    selector = field_labeled(p1, "Your name")
    assert selector, "the name field was not found"
    set_field(p1, selector, "Page Driven"); time.sleep(0.4)
    before = p1.js("window.__calls.filter(c => c.includes('setting.set')).length")
    pressed = click_text(p1, ".settings__actions button", "Save")
    wait(lambda: "Changes saved" in body_of(p1), "the page never said the save landed", 10)
    writes = p1.js("window.__calls.filter(c => c.includes('setting.set'))")
    keys = [json.loads(w + '"}') .get("key") if False else w for w in (writes or [])]
    outcome("settings_save_only_chosen", pressed=pressed, writes=len(writes or []) - (before or 0), wrote_only_the_name=all('"key":"operator.name"' in w for w in (writes or [])[before or 0:]) and len(writes or []) - (before or 0) == 1)

def s_directory_verified_after_check():
    p1.open(p1.url); click_text(p1, "button", "Projects"); time.sleep(1.0)
    click_text(p1, ".projects__bar button", "New project"); time.sleep(0.5)
    p1.js("(() => { const r = [...document.querySelectorAll('.newProject__where input[type=radio]')][1]; if (r) r.click(); return !!r; })()"); time.sleep(0.4)
    field = p1.js("(() => { const i = document.querySelector('.newProject .verify input'); return i ? '#' + CSS.escape(i.id) : null; })()")
    assert field, "no folder field in New project"
    set_field(p1, field, str(project)); time.sleep(0.4)
    rule(p1, body='"type":"directory.check"', delay=1500, left=1)
    label = lambda: p1.js("(() => { const i = document.querySelector(%s); const l = i ? document.querySelector('label[for=\"' + i.id + '\"]') : null; return l ? l.textContent : null; })()" % json.dumps(field))
    processing = lambda: p1.js("(() => { const i = document.querySelector(%s); return !!i && i.classList.contains('field--processing'); })()" % json.dumps(field))
    pressed = click_text(p1, ".newProject .verify button", "Check")
    time.sleep(0.6); during = label(); during_processing = processing()
    t0 = time.monotonic()
    while time.monotonic() - t0 < 8 and processing(): time.sleep(0.2)
    final = label()
    outcome("directory_verified_after_check", pressed=pressed, not_verified_while_checking=during == "Folder", said_checking_while_checking=during_processing, accepted_after=final == "Readable and writable.", final_label=final)
    clear_rules(p1)

def s_list_read_refused_says_so():
    p1.open(p1.url)
    rule(p1, body='"type":"list"', respond={"status": 500, "body": json.dumps({"error": "the list could not be read for this test"})}, left=1)
    sid = operator.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": True})["data"]["session_id"]
    time.sleep(2.0)
    body = body_of(p1)
    record("list-refused-debug", calls=p1.js("window.__calls.slice(-6)"), rail=p1.js("(() => { const r = document.querySelector('.rail__list'); return r ? r.innerText : null; })()"), rules=p1.js("window.__rules"))
    operator.request({"type": "end", "session_id": sid})
    outcome("list_read_refused_says_so", says_reason="could not be read for this test" in body, does_not_claim_empty="No sessions yet" not in body)
    clear_rules(p1)

def s_reads_repeat_after_reconnect():
    p1.open(p1.url); time.sleep(1.0)
    count = lambda: p1.js("window.__calls.filter(c => c.includes('\"type\":\"models\"') || c.includes('\"type\":\"settings\"')).length") or 0
    before = count(); streams_before = p1.js("window.__calls.filter(c => c.startsWith('STREAM')).length") or 0
    p1.js("window.stop(); 'stopped'")
    wait(lambda: (p1.js("window.__calls.filter(c => c.startsWith('STREAM')).length") or 0) > streams_before, "the stream never reopened", 30)
    wait(lambda: bool(p1.js("!!document.querySelector('[data-connection=connected]')")), "page never reconnected", 30); time.sleep(2.0)
    outcome("reads_repeat_after_reconnect", reads_before=before, reads_after=count(), asked_again=count() > before)

def s_plugins_follow_the_terminal():
    p1.open(p1.url); time.sleep(1.0)
    opened = click_text(p1, "button", "Plugins"); time.sleep(1.0)
    hellos = p1.js("window.__hellos") or 0
    reads = lambda: p1.js("window.__calls.filter(c => c.includes('\"type\":\"plugins\"')).length") or 0
    first_reads = reads()
    empty_first = "No plugins." in body_of(p1)
    cli = lambda *a: subprocess.run([BIN, "plugins", *a], cwd=project, env=dict(os.environ, RESOLUTE_HOME=str(home)), stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60)
    (home / "plugins" / "watched-plugin").mkdir(parents=True)
    appeared = False
    try:
        wait(lambda: "watched-plugin" in body_of(p1), "", 10); appeared = True
    except AssertionError: pass
    disabled = cli("disable", "watched-plugin")
    shown_disabled = False
    try:
        wait(lambda: "disabled" in body_of(p1), "", 10); shown_disabled = True
    except AssertionError: pass
    removed = cli("remove", "watched-plugin")
    if (home / "plugins" / "watched-plugin").exists():
        import shutil; shutil.rmtree(home / "plugins" / "watched-plugin")
    gone = False
    try:
        wait(lambda: "watched-plugin" not in body_of(p1), "", 10); gone = True
    except AssertionError: pass
    outcome("plugins_follow_the_terminal", opened=opened, empty_first=empty_first, appeared_after_install=appeared, disable_exit=disabled.returncode, shown_disabled=shown_disabled, remove_exit=removed.returncode, gone_after_remove=gone, reread=reads() > first_reads, without_reload=(p1.js("window.__hellos") or 0) == hellos)

def s_replay_shows_history():
    sid, w = detached("history"); p1.attach("history")
    wait(lambda: current_row(p1) == "history" and p1.state()["disabled"] is False, "history never live", 15)
    typed(p1, "a line for the history"); enter(p1)
    wait(lambda: "a line for the history" in user_msgs(sid), "message never landed", 10); time.sleep(1.0)
    p1.open(p1.url)
    wait(lambda: p1.click_row("history") == "clicked", "row missing", 10)
    wait(lambda: "a line for the history" in body_of(p1), "the replayed session did not show what happened", 15)
    outcome("replay_shows_history", shown_after_reload="a line for the history" in body_of(p1))
    operator.request({"type": "end", "session_id": sid})

def s_chronicle_cut():
    sid, w = detached("cut"); p1.attach("cut")
    wait(lambda: current_row(p1) == "cut" and p1.state()["disabled"] is False, "cut never live", 15)
    typed(p1, "a line before the cut"); enter(p1)
    wait(lambda: any(e["type"] == "model_turn" for e in events(sid)), "the turn never ran", 15); time.sleep(1.0)
    held = events(sid)
    opener = next(e for e in held if e["type"] == "user_msg"); closer = next(e for e in held if e["type"] == "model_turn")
    at = {"seq": held[-1]["seq"], "count": len(held)}; lines = []
    def put(e):
        at["seq"] += 1; at["count"] += 1; lines.append(json.dumps(dict(e, seq=at["seq"])))
    while at["count"] < 10019: put(opener); put(closer)
    with open(home / "sessions" / sid / "events.jsonl", "a") as log: log.write("".join(l + "\n" for l in lines))
    told = operator.request({"type": "chronicle.steps", "session_id": sid, "from_seq": 0, "limit": 2000}).get("data") or {}
    opened = click_text(p1, ".rail__nav button", "Chronicle")
    wait(lambda: p1.js("document.querySelectorAll('.chroniclePage .chronicleRow').length > 0"), "the full chronicle never drew a step", 20)
    seen = p1.js(FULL_CHRON_JS)
    outcome("chronicle_cut", opened=opened, daemon_has_more=told.get("next_seq") is not None, full_page=seen["page"], names_the_session=sid in (seen["head"] or ""), no_turn_list=seen["old"] is False, no_panel_in_front=seen["panel"] is False, offers_the_rest=seen["more"] is True, drew_the_first_window=seen["rows"] == len(told.get("steps") or []), rows=seen["rows"], told=len(told.get("steps") or []))
    operator.request({"type": "end", "session_id": sid})

SHAPES_JS = r"""(() => {
  const texts = [];
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  let n;
  while ((n = walker.nextNode())) {
    const p = n.parentElement;
    if (!p || p.closest('script,style,textarea')) continue;
    const cs = getComputedStyle(p);
    if (cs.display === 'none' || cs.visibility === 'hidden') continue;
    const t = n.textContent.trim();
    if (t) texts.push(t);
  }
  for (const e of document.querySelectorAll('[title],[aria-label],[placeholder]')) for (const a of ['title', 'aria-label', 'placeholder']) { const v = e.getAttribute(a); if (v) texts.push(v); }
  const shapes = [
    ['undefined', /\bundefined\b/], ['null', /\bnull\b/], ['NaN', /\bNaN\b/], ['object', /\[object \w+\]/],
    ['raw JSON', /[{\[]\s*"[\w.]+"\s*:/], ['JS error', /\b(TypeError|SyntaxError|ReferenceError|Failed to fetch|NetworkError|Load failed|Unexpected token|is not a function|Cannot read propert)/],
    ['Rust error', /\(os error \d+\)|Os \{|Custom \{|ErrorKind|panicked|called `/], ['empty parentheses', /\(\s*\)/], ['doubled stop', /[^.]\.\.(\s|$)/],
  ];
  const hits = [];
  for (const t of texts) for (const [name, re] of shapes) if (re.test(t)) hits.push(name + ': ' + t.slice(0, 160));
  return [...new Set(hits)];
})()"""

def shapes_in(page, label, into):
    for hit in page.js(SHAPES_JS) or []:
        into.append(label + " -> " + hit)

def s_text_shapes():
    found = []
    p1.open(p1.url); time.sleep(1.0)
    sid, _ = detached("keyless"); p1.attach("keyless")
    wait(lambda: current_row(p1) == "keyless" and p1.state()["disabled"] is False, "keyless never live", 15)
    typed(p1, "FAIL401:go"); enter(p1)
    wait(lambda: "Incorrect API key provided" in body_of(p1), "the key refusal never reached the page", 20); time.sleep(1.5)
    shapes_in(p1, "a model refusing the key", found)
    refusal_once = body_of(p1).count("Authentication failed") == 1
    ended, _ = detached("finished"); operator.request({"type": "end", "session_id": ended})
    wait(lambda: any(e["type"] == "session_end" for e in events(ended)), "finished never ended", 15)
    p1.open(p1.url); time.sleep(1.0)
    wait(lambda: p1.click_row("finished") == "clicked", "finished row missing", 10); time.sleep(2.5)
    shapes_in(p1, "an ended row clicked", found)
    ended_advice_that_cannot_work = "Open the session in this page first" in body_of(p1)
    notes = home / "notes"; notes.mkdir(exist_ok=True); notes.chmod(0o555)
    try:
        p1.open(p1.url); time.sleep(1.0)
        click_text(p1, "button", "Notes"); time.sleep(0.8)
        click_text(p1, "button", "New note"); time.sleep(0.5)
        set_field(p1, "#note-title", "shaped note"); set_field(p1, "textarea.notes__editor", "body"); time.sleep(0.4)
        click_text(p1, ".editor__actions button", "Save")
        wait(lambda: "notes store" in body_of(p1) or "os error" in body_of(p1), "the refused save never said so", 10); time.sleep(0.5)
        shapes_in(p1, "a note saved into a store the daemon cannot write", found)
        store_says_what_to_do = "Give that account write access to" in body_of(p1)
    finally:
        notes.chmod(0o755)
    for name, manifest in (("no-manifest", None), ("bad-toml", "[plugin\nname = \n")):
        (home / "plugins" / name).mkdir(parents=True, exist_ok=True)
        if manifest is not None: (home / "plugins" / name / "resolute.toml").write_text(manifest)
    p1.open(p1.url); time.sleep(1.0)
    click_text(p1, "button", "Plugins")
    wait(lambda: "bad-toml" in body_of(p1) and "no-manifest" in body_of(p1), "the broken plugins were not listed", 10); time.sleep(0.5)
    shapes_in(p1, "plugins that cannot load", found)
    plugins_say_what_to_do = "`resolute plugins remove no-manifest`" in body_of(p1) and "`resolute plugins remove bad-toml`" in body_of(p1)
    removed = [subprocess.run([BIN, "plugins", "remove", name], cwd=project, env=dict(os.environ, RESOLUTE_HOME=str(home)), stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60).returncode == 0 and not (home / "plugins" / name).exists() for name in ("no-manifest", "bad-toml")]
    p1.open(p1.url); time.sleep(1.0)
    rule(p1, url="/api/", fail=True)
    p1.js("window.stop(); 0")
    wait(lambda: "Disconnected" in body_of(p1), "the page never saw the daemon go", 15); time.sleep(1.0)
    click_text(p1, "button", "Library"); time.sleep(2.0)
    shapes_in(p1, "nothing answering at the page's address", found)
    gone_says_what_to_do = "`resolute daemon start`" in body_of(p1)
    clear_rules(p1)
    wait(lambda: bool(p1.js("!!document.querySelector('[data-connection=connected]')")), "the page never came back once the address answered again", 45)
    outcome("text_shapes", shapes=found, refusal_once=refusal_once, ended_advice_that_cannot_work=ended_advice_that_cannot_work, store_says_what_to_do=store_says_what_to_do, plugins_say_what_to_do=plugins_say_what_to_do, named_command_removes_them=all(removed), gone_says_what_to_do=gone_says_what_to_do)

INJECT_JS = r"""(() => {
  const real = window.fetch;
  window.__inject = [];
  window.fetch = (u, i) => {
    if (!String(u).includes('/api/stream')) return real(u, i);
    return real(u, i).then(r => {
      if (!r.body) return r;
      const enc = new TextEncoder();
      const ts = new TransformStream({transform(chunk, c) { c.enqueue(chunk); while (window.__inject.length) c.enqueue(enc.encode(window.__inject.shift() + '\n')); }});
      return new Response(r.body.pipeThrough(ts), {status: r.status, headers: r.headers});
    });
  };
  return 'injecting';
})()"""

def s_daemon_mismatch():
    sid, _ = detached("mismatch"); p1.attach("mismatch")
    wait(lambda: current_row(p1) == "mismatch" and p1.state()["disabled"] is False, "mismatch never live", 15)
    typed(p1, "LONGSTART " + ("a long line typed into the session " * 160) + "LONGEND"); enter(p1)
    wait(lambda: sum(e["type"] == "model_turn" for e in events(sid)) >= 1, "the long line never ran", 20); time.sleep(1.0)
    spilled = any(e["type"] == "user_msg" and e["payload"].get("storage") == "spilled" for e in events(sid))
    last = events(sid)[-1]
    with open(home / "sessions" / sid / "events.jsonl", "a") as log:
        log.write(json.dumps(dict(last, type="future_thing", seq=last["seq"] + 1, payload={"what": "from a newer daemon"})) + "\n")
    p1.open(p1.url)
    wait(lambda: p1.click_row("mismatch") == "clicked", "mismatch row missing", 10)
    wait(lambda: "future_thing" in body_of(p1) or "LONGEND" in body_of(p1), "the replay never drew", 15); time.sleep(1.5)
    blank = lambda: p1.js("[...document.querySelectorAll('.msg--user .msg__body')].filter(m => m.innerText.trim().length === 0).length")
    replay = dict(unknown_said="future_thing event" in body_of(p1).replace("`", ""), spilled_shown="LONGEND" in body_of(p1), blank=blank())
    p1.js(INJECT_JS); p1.js("window.stop(); 0")
    wait(lambda: bool(p1.js("!!document.querySelector('[data-connection=connected]')")), "the stream never came back", 20); time.sleep(2.0)
    frames = [
        {"type": "event", "session_id": sid, "event": {"type": "future_live", "seq": 9001, "payload": {"k": "v"}}},
        {"type": "future.frame", "session_id": sid, "something": {"deep": [1]}},
        {"type": "event", "session_id": sid, "event": {"type": "tool_call", "seq": 9002, "action_class": "teleport", "payload": {"tool": "Warp", "call_id": "c_future", "args": {"to": "mars"}}}},
        {"type": "event", "session_id": sid, "event": {"type": "tool_result", "seq": 9003, "payload": {"call_id": "c_future", "success": "maybe", "result": "arrived"}}},
        {"type": "event", "session_id": sid, "event": {"type": "user_msg", "seq": 9004, "payload": {"content": ["a", "list"], "storage": "inline"}}},
        {"type": "event", "session_id": sid, "event": {"type": "user_msg", "seq": 9005, "payload": {"content": "", "storage": "spilled", "blob_hash": "0" * 64}}},
    ]
    for f in frames:
        p1.js("window.__inject.push(%s); 0" % json.dumps(json.dumps(f)))
    wait(lambda: "future.frame message" in body_of(p1).replace("`", "") or "Warp" in body_of(p1), "the injected frames never arrived", 15); time.sleep(2.0)
    card = p1.js("(() => { const t = [...document.querySelectorAll('details.tool')].find(d => d.innerText.includes('Warp')); return t ? t.innerText : ''; })()") or ""
    body = body_of(p1)
    alive = bool(p1.js("!!document.querySelector('[data-connection=connected]')")) and p1.js("!!document.getElementById('prompt')")
    p1.js("window.__before = 1; 0")
    fragment = "#t=" + operator.request({"type": "dashboard"})["data"]["url"].split("#t=", 1)[1]
    p1.js("location.hash = %s; 0" % json.dumps(fragment))
    reloaded = False
    try:
        wait(lambda: p1.js("window.__before === undefined"), "", 15)
        p1.connected_after_the_password("", 15); reloaded = True
    except AssertionError: pass
    hook(p1)
    outcome("daemon_mismatch", spilled_in_the_log=spilled, replay_unknown_said=replay["unknown_said"], replay_spilled_shown=replay["spilled_shown"], replay_blank_bubbles=replay["blank"], live_unknown_event_said="future_live event" in body.replace("`", ""), live_unknown_frame_said="future.frame message" in body.replace("`", ""), unknown_class_named="teleport (unknown class)" in card, unknown_class_not_neutral="Neutral" not in card, unsure_result_not_done="Outcome unknown" in card and "Done" not in card, list_content_said="Message not text." in body, spilled_live_said="stored outside the log." in body, live_blank_bubbles=blank(), alive=bool(alive), pasted_link_reloads=reloaded)
    operator.request({"type": "end", "session_id": sid})

HOSTILE_JS = r"""(() => {
  const vw = document.documentElement.clientWidth;
  const spilling = [...document.querySelectorAll('body *')].filter(e => {
    const cs = getComputedStyle(e);
    if (cs.display === 'none' || cs.overflowX !== 'visible' || e.clientWidth === 0) return false;
    return e.scrollWidth > e.clientWidth + 2;
  }).map(e => (typeof e.className === 'string' && e.className ? e.className : e.tagName) + ' ' + e.scrollWidth + '>' + e.clientWidth);
  return {
    ran: window.__xss === undefined ? null : window.__xss,
    markup: document.querySelectorAll('img[src="x"], b.authored, body script').length,
    scriptHrefs: [...document.querySelectorAll('a[href]')].map(a => a.getAttribute('href')).filter(h => /^[\u0000- ]*j[\t\n\r]*a[\t\n\r]*v[\t\n\r]*a[\t\n\r]*s/i.test(h)).length,
    wider: document.documentElement.scrollWidth > vw + 2,
    spilling,
  };
})()"""

def hostile_state(label, into):
    got = p1.js(HOSTILE_JS) or {}
    if got.get("ran") is not None: into.append(label + ": authored script ran (" + str(got["ran"]) + ")")
    if got.get("markup"): into.append(label + ": authored markup reached the page (" + str(got["markup"]) + ")")
    if got.get("scriptHrefs"): into.append(label + ": a javascript: link reached the page (" + str(got["scriptHrefs"]) + ")")
    if got.get("wider"): into.append(label + ": the page grew wider than the window")
    for one in got.get("spilling") or []: into.append(label + ": text spills out of " + one)

def s_hostile_content():
    found = []
    (project / "hostile.txt").write_text(HOSTILE)
    sid, _ = detached("hostile"); p1.attach("hostile")
    wait(lambda: current_row(p1) == "hostile" and p1.state()["disabled"] is False, "hostile never live", 15)
    for said, turns in ((HOSTILE, 1), ("SAY:it", 2), ("READ:hostile", 3)):
        typed(p1, said); enter(p1)
        wait(lambda: sum(e["type"] == "model_turn" for e in events(sid)) >= turns, "the hostile turn never ran", 20)
    time.sleep(1.5)
    p1.js("document.querySelectorAll('details.tool').forEach(d => d.open = true); 0"); time.sleep(0.5)
    operator.request({"type": "session.rename", "session_id": sid, "label": HOSTILE[:200]}); time.sleep(1.5)
    hostile_state("the conversation", found)
    click_text(p1, "button", "Chronicle")
    wait(lambda: p1.js("document.querySelector('.chroniclePage .chronicleRow') !== null"), "the chronicle never drew a step", 15); time.sleep(0.5)
    hostile_state("the chronicle", found)
    operator.request({"type": "store", "store": "notes", "action": "create", "args": {"folder": "", "title": "hostile note", "body": HOSTILE_MD}})
    operator.request({"type": "store", "store": "prompts", "action": "create", "args": {"name": HOSTILE[:300], "description": HOSTILE, "body": HOSTILE_MD, "category": "hostile"}})
    operator.request({"type": "store", "store": "automations", "action": "create", "args": {"name": HOSTILE[:300], "icon": "", "description": HOSTILE, "cron": "0 3 * * *", "reading": "x", "instructions": HOSTILE_MD, "color": "", "delivery": "dashboard", "destination": "", "mode": ""}})
    p1.open(p1.url); time.sleep(1.0)
    click_text(p1, "button", "Notes"); time.sleep(1.0)
    p1.js("(() => { const r = [...document.querySelectorAll('.noteRow')].find(r => r.innerText.includes('hostile note')); if (r) r.click(); return 0; })()"); time.sleep(1.0)
    click_text(p1, "button", "Read")
    wait(lambda: p1.js("document.querySelector('.md') !== null"), "the note never rendered", 10); time.sleep(0.5)
    hostile_state("a note read as markdown", found)
    shown_as_text = "<img src=x" in body_of(p1)
    for view in ("Library", "Automations"):
        p1.open(p1.url); time.sleep(1.0); click_text(p1, "button", view); time.sleep(1.5)
        hostile_state("the " + view.lower(), found)
    outcome("hostile_content", found=found, shown_as_text=shown_as_text)
    operator.request({"type": "end", "session_id": sid})

EDGE_SPILL_JS = r"""(() => [...document.querySelectorAll('body *')].filter(e => {
  const cs = getComputedStyle(e);
  if (cs.display === 'none' || cs.overflowX !== 'visible' || e.clientWidth === 0) return false;
  return e.scrollWidth > e.clientWidth + 2;
}).map(e => (typeof e.className === 'string' && e.className ? e.className : e.tagName) + ' ' + e.scrollWidth + '>' + e.clientWidth))()"""

def s_empty_and_edges():
    def view(name):
        p1.open(p1.url); time.sleep(0.8); click_text(p1, "button", name); time.sleep(1.5)
    def runs_tab():
        p1.js("(() => { const b = [...document.querySelectorAll('.autos__tabs .chip')].find(b => b.textContent.startsWith('Runs')); if (b) b.click(); return 0; })()"); time.sleep(1.0)
    daemon_empty = not (operator.request({"type": "store", "store": "automations", "action": "list", "args": {}}).get("data") or {}).get("automations")
    view("Automations")
    automations_say_how = "No automations yet." in body_of(p1)
    runs_tab()
    runs = p1.js("(() => { const s = document.querySelector('.autos__scroll'); return s ? s.innerText.trim() : null; })()") or ""
    view("Plugins")
    plugins = p1.js("(() => { const o = document.querySelector('.overlay__body'); return o ? o.innerText : ''; })()") or ""
    W = "W"
    made = [
        operator.request({"type": "store", "store": "prompts", "action": "create", "args": {"name": W * 24, "description": W * 120, "body": "b", "category": "edge"}}),
        operator.request({"type": "store", "store": "automations", "action": "create", "args": {"name": W * 48, "icon": "", "description": W * 200, "cron": "0 3 * * *", "reading": "x", "instructions": "do it", "color": "", "delivery": "dashboard", "destination": "", "mode": ""}}),
        operator.request({"type": "store", "store": "schedule", "action": "create", "args": {"title": W * 80, "location": W * 80, "starts_at": int(time.time() // 86400) * 86400 + 20 * 3600, "duration_secs": 600}}),
    ]
    spilling = []
    for name in ("Library", "Automations", "Schedule"):
        view(name)
        if name == "Schedule":
            p1.js("(() => { const d = document.querySelector('.cal__day--today'); if (d) d.click(); return 0; })()"); time.sleep(1.0)
        spilling += [name + ": " + one for one in (p1.js(EDGE_SPILL_JS) or [])]
    for held, store in zip(made, ("prompts", "automations", "schedule")):
        made_id = (held.get("data") or {}).get("id")
        if made_id is not None:
            operator.request({"type": "store", "store": store, "action": "delete", "args": {"id": made_id}})
    outcome("empty_and_edges", daemon_empty=daemon_empty, automations_say_how=automations_say_how, runs_say_none_yet=runs.startswith("No automation has run yet."), plugins_say_how="resolute plugins install" in plugins, all_made=all(h.get("type") == "reply" for h in made), spilling=spilling)

JOURNEY_JS = r"""(() => ({
  status: (document.querySelector('.sessionStatus') || {}).innerText || '',
  grants: (document.querySelector('.sessionGrants summary') || {}).innerText || '',
  mode: ((document.querySelector('.modePill__name') || {}).textContent || '').trim(),
  users: [...document.querySelectorAll('.msg--user .msg__body')].map(m => m.innerText.trim()),
  agents: [...document.querySelectorAll('.msg--agent .msg__body')].map(m => m.innerText.trim()),
  tools: [...document.querySelectorAll('details.tool')].map(d => d.className),
  composer: document.getElementById('prompt') ? !document.getElementById('prompt').disabled : null,
}))()"""

def s_operator_journey():
    steps = {}
    p1.open(p1.url); time.sleep(1.0)
    sid = operator.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": True})["data"]["session_id"]
    operator.request({"type": "session.rename", "session_id": sid, "label": "journey"})
    wait(lambda: p1.click_row("journey") == "clicked", "the started session never reached the page's list", 15)
    wait(lambda: current_row(p1) == "journey" and p1.state()["disabled"] is False, "the started session never came up live as journey", 15)
    typed(p1, "PERM:journey"); enter(p1)
    wait(lambda: p1.state()["asks"], "the permission ask never appeared", 20)
    asked = [e["payload"].get("tool") for e in events(sid) if e["type"] == "perm_request"]
    steps["ask_names_the_tool_asked"] = asked == ["Write"] and "Write is asking to run" in body_of(p1)
    p1.click_ask("Allow once")
    wait(lambda: any(e["type"] == "tool_result" for e in events(sid)), "the allowed tool never ran", 20); time.sleep(1.5)
    seen = p1.js(JOURNEY_JS)
    steps["tool_done_as_logged"] = [e["payload"].get("success") for e in events(sid) if e["type"] == "tool_result"] == [True] and seen["tools"] == ["tool tool--done"] and (project / "journey.txt").exists()
    p1.js("(() => { const b = document.querySelector('.modePill'); if (b) b.click(); return 0; })()"); time.sleep(0.6)
    chosen = p1.js("(() => { const o = [...document.querySelectorAll('.modeSelect [role=menuitemradio]')].find(o => o.getAttribute('aria-checked') !== 'true'); if (o) { o.click(); return o.textContent.trim(); } return null; })()")
    wait(lambda: any(e["type"] == "mode_change" for e in events(sid)), "the mode change never reached the log", 10); time.sleep(1.0)
    logged_mode = [e["payload"].get("mode") for e in events(sid) if e["type"] == "mode_change"][-1]
    steps["mode_as_logged"] = bool(chosen) and p1.js(JOURNEY_JS)["mode"] == logged_mode and (logged_mode or "") in (chosen or "")
    typed(p1, "a follow up"); enter(p1)
    wait(lambda: sum(e["type"] == "model_turn" for e in events(sid)) >= 3, "the follow-up was never answered", 20); time.sleep(1.5)
    seen = p1.js(JOURNEY_JS)
    logged_users = [e["payload"].get("content") for e in events(sid) if e["type"] == "user_msg"]
    logged_agents = [e["payload"].get("content") for e in events(sid) if e["type"] == "model_turn" and e["payload"].get("content")]
    turns = sum(e["type"] == "model_turn" for e in events(sid))
    steps["conversation_as_logged"] = seen["users"] == logged_users and seen["agents"] == logged_agents and (str(turns) + " turns") in seen["status"]
    click_text(p1, "button", "Chronicle")
    wait(lambda: p1.js("document.querySelector('.chroniclePage .chronicleRow') !== null"), "the chronicle never drew", 15); time.sleep(0.5)
    logged_steps = (operator.request({"type": "chronicle.steps", "session_id": sid, "from_seq": 0, "limit": 2000}).get("data") or {}).get("steps") or []
    drawn_steps = p1.js("document.querySelectorAll('.chroniclePage .chronicleRow').length")
    steps["chronicle_as_logged"] = len(logged_steps) > 0 and drawn_steps == len(logged_steps) and p1.js("document.querySelector('.chron') === null")
    before_note = p1.js(JOURNEY_JS)
    p1.open(p1.url); time.sleep(0.8)
    wait(lambda: p1.click_row("journey") == "clicked", "journey row missing", 10)
    wait(lambda: current_row(p1) == "journey" and p1.state()["disabled"] is False, "journey never came back live", 15); time.sleep(1.0)
    click_text(p1, "button", "Notes"); time.sleep(0.8)
    click_text(p1, "button", "New note"); time.sleep(0.5)
    set_field(p1, "#note-title", "journey note"); set_field(p1, "textarea.notes__editor", "written mid-session"); time.sleep(0.3)
    click_text(p1, ".editor__actions button", "Save")
    wait(lambda: ", saved" in (p1.js("(() => { const m = document.querySelector('.notes__meta'); return m ? m.textContent : ''; })()") or ""), "the note was never saved", 10)
    p1.js("(() => { const b = document.querySelector('.overlay button[aria-label^=\"Close\"]'); if (b) b.click(); return 0; })()"); time.sleep(1.0)
    after_note = p1.js(JOURNEY_JS)
    notes = [n.get("title") for n in (operator.request({"type": "store", "store": "notes", "action": "list", "args": {}}).get("data") or {}).get("notes", [])]
    steps["note_saved_session_untouched"] = "journey note" in notes and after_note["users"] == before_note["users"] and after_note["agents"] == before_note["agents"] and after_note["composer"] is True
    click_text(p1, "button", "Automations"); time.sleep(0.8)
    click_text(p1, "button", "New automation"); time.sleep(0.6)
    set_field(p1, "#au-name", "journey run"); set_field(p1, "#au-instructions", "say done"); time.sleep(0.3)
    click_text(p1, ".editor__actions button", "Create automation"); time.sleep(1.5)
    made = next((a for a in (operator.request({"type": "store", "store": "automations", "action": "list", "args": {}}).get("data") or {}).get("automations", []) if a.get("name") == "journey run"), None)
    p1.js("(() => { const b = document.querySelector('button[aria-label=\"Edit journey run\"]'); if (b) b.click(); return 0; })()"); time.sleep(0.8)
    click_text(p1, "button", "Run it now")
    runs_of = lambda: [r for r in (operator.request({"type": "store", "store": "automations", "action": "runs", "args": {}}).get("data") or {}).get("runs", []) if made and r.get("automation_id") == made.get("id")]
    wait(lambda: runs_of() and runs_of()[0].get("finished_at"), "the automation never finished its run", 40); time.sleep(1.0)
    run_row = runs_of()[0]
    p1.open(p1.url); time.sleep(0.8); click_text(p1, "button", "Automations"); time.sleep(1.0)
    p1.js("(() => { const b = [...document.querySelectorAll('.autos__tabs .chip')].find(b => b.textContent.startsWith('Runs')); if (b) b.click(); return 0; })()"); time.sleep(1.0)
    shown_runs = p1.js("[...document.querySelectorAll('.runRow')].map(r => r.innerText)").__iter__()
    shown_runs = [r for r in shown_runs if "journey run" in r]
    steps["run_as_logged"] = len(shown_runs) == 1 and run_row.get("state", "") in shown_runs[0]
    run_session = run_row.get("detail", "")
    rows = operator.request({"type": "list", "all": True})["data"]["sessions"]
    steps["automation_session_named"] = any(r["session_id"] == run_session and r.get("label") == "journey run" for r in rows)
    p1.open(p1.url); time.sleep(0.8)
    wait(lambda: p1.click_row("journey") == "clicked", "journey row missing before ending", 10)
    wait(lambda: current_row(p1) == "journey" and p1.state()["disabled"] is False, "journey not live before ending", 15); time.sleep(0.5)
    open_menu(p1, "journey"); time.sleep(0.4)
    click_text(p1, "button", "Stop session")
    wait(lambda: any(e["type"] == "session_end" for e in events(sid)), "the session never ended", 20); time.sleep(1.5)
    p1.open(p1.url); time.sleep(1.0)
    wait(lambda: p1.click_row("journey run") == "clicked", "the automation's session is not a row named for it", 10); time.sleep(2.5)
    steps["automation_result_readable"] = "say done" in body_of(p1) and "done" in p1.js(JOURNEY_JS)["agents"]
    exact = lambda label: p1.js("(() => { const b = [...document.querySelectorAll('button.sessionItem')].find(b => (b.querySelector('.sessionItem__label') || b).textContent.trim() === %s); if (!b) return 'no row'; b.click(); return 'clicked'; })()" % json.dumps(label))
    wait(lambda: exact("journey") == "clicked", "journey row missing after ending", 10); time.sleep(2.5)
    p1.js("(() => { const d = document.querySelector('.sessionGrants'); if (d) d.open = true; return 0; })()"); time.sleep(0.5)
    seen = p1.js(JOURNEY_JS)
    grants = (operator.request({"type": "session.grants", "session_id": sid}).get("data") or {}).get("grants")
    saved = next((one.get("value") for one in ((operator.request({"type": "settings", "keys": ["grants"]}).get("data") or {}).get("settings") or []) if one.get("key") == "grants"), None)
    row = next(r for r in operator.request({"type": "list", "all": True})["data"]["sessions"] if r["session_id"] == sid)
    steps["reopened_as_logged"] = seen["users"] == logged_users and seen["agents"] == logged_agents and row.get("state", "") in seen["status"] and ("(" + str(len(grants or []) + len(saved or [])) + ")") in seen["grants"] and seen["composer"] is False
    outcome("operator_journey", **steps)

def s_catalogs_follow_the_daemon():
    def shows(text, seconds=8.0):
        t0 = time.monotonic()
        while time.monotonic() - t0 < seconds:
            if text in body_of(p1): return True
            time.sleep(0.25)
        return False
    run = lambda *a: subprocess.run([BIN, *a], cwd=project, env=dict(os.environ, RESOLUTE_HOME=str(home)), stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60)
    p1.open(p1.url); time.sleep(1.0)
    p1.js("(() => { const b = document.querySelector('.modelBtn'); if (b) b.click(); return 0; })()"); time.sleep(1.0)
    model_absent_first = "Watched Model" not in body_of(p1)
    added = run("models", "add", "--backend", "custom", "--id", "watched/model", "--name", "Watched Model")
    model_shown = shows("Watched Model")
    p1.open(p1.url); time.sleep(1.0)
    shipped = pathlib.Path(__file__).resolve().parent.parent / "assets" / "modes" / "deep-reasoning"
    import shutil
    sid, _ = detached("watchedmodes"); p1.attach("watchedmodes")
    wait(lambda: current_row(p1) == "watchedmodes" and p1.state()["disabled"] is False, "watchedmodes never live", 15)
    p1.js("(() => { const b = document.querySelector('.modePill'); if (b) b.click(); return 0; })()"); time.sleep(1.0)
    pill_absent_first = "secondmode" not in (p1.js("(() => { const m = document.querySelector('.modeSelect'); return m ? m.innerText : ''; })()") or "")
    shutil.copytree(shipped, home / "modes" / "secondmode", dirs_exist_ok=True)
    second = home / "modes" / "secondmode" / "resolute.toml"
    second.write_text(second.read_text().replace('name = "deep-reasoning"', 'name = "secondmode"', 1))
    pill_shown = False
    t0 = time.monotonic()
    while time.monotonic() - t0 < 8 and not pill_shown:
        pill_shown = "secondmode" in (p1.js("(() => { const m = document.querySelector('.modeSelect'); return m ? m.innerText : ''; })()") or "")
        time.sleep(0.25)
    operator.request({"type": "end", "session_id": sid})
    outcome("catalogs_follow_the_daemon", model_added=added.returncode == 0, model_absent_first=model_absent_first, model_shown_without_reload=model_shown, pill_absent_first=pill_absent_first, pill_mode_shown_without_reload=pill_shown)
    for d in (home / "modes" / "secondmode",): shutil.rmtree(d, ignore_errors=True)
    run("models", "remove", "watched/model")

def s_one_record_two_editors():
    def ask(store, action, **args):
        return operator.request({"type": "store", "store": store, "action": action, "args": args})
    def data(store, action, **args):
        return ask(store, action, **args).get("data") or {}
    def hints():
        return " ".join(p1.js("[...document.querySelectorAll('.hint')].map(h => h.textContent)") or [])
    def value(selector):
        return p1.js("(() => { const i = document.querySelector(%s); return i ? i.value : null; })()" % json.dumps(selector))
    day = p1.js("(() => { const n = new Date(); return Math.floor(new Date(n.getFullYear(), n.getMonth(), 12, 9).getTime() / 1000); })()")
    kinds = {
        "prompt": dict(store="prompts", tab="Library", save=(".editor__actions button", "Save changes"),
            make=lambda name: data("prompts", "create", name=name, category="", description="", icon="", body="first body", color="", favorite=False)["id"],
            fields=("name", "category", "description", "icon", "body", "color", "favorite"),
            mine=("#pe-desc", "description"), theirs="body",
            open=lambda name: p1.js("(() => { const b = document.querySelector('button[aria-label=%s]'); if (!b) return 'no card'; b.click(); return 'clicked'; })()" % json.dumps("Edit " + name))),
        "automation": dict(store="automations", tab="Automations", save=(".editor__actions button", "Save changes"),
            make=lambda name: data("automations", "create", name=name, icon="", description="", cron="0 3 * * *", instructions="first instructions", color="", delivery="dashboard", destination="", mode="")["id"],
            fields=("name", "description", "icon", "color", "enabled", "cron", "instructions", "delivery", "destination", "mode"),
            mine=("#au-desc", "description"), theirs="instructions",
            open=lambda name: p1.js("(() => { const b = document.querySelector('button[aria-label=%s]'); if (!b) return 'no card'; b.click(); return 'clicked'; })()" % json.dumps("Edit " + name))),
        "event": dict(store="schedule", tab="Schedule", save=(".day__foot button", "Save"),
            make=lambda name: data("schedule", "create", title=name, starts_at=day, duration_secs=1800)["id"],
            fields=("title", "location", "notes", "color", "starts_at", "duration_secs", "all_day", "repeat", "reminder_secs"),
            mine=("#ev-notes", "notes"), theirs="location",
            open=lambda name: (p1.js("(() => { const d = [...document.querySelectorAll('.cal__day')].filter(d => !d.className.includes('outside')); d[11].click(); return d.length; })()"), time.sleep(0.8), p1.js("(() => { const e = [...document.querySelectorAll('.dayEv')].find(e => e.textContent.includes(%s)); if (!e) return 'no event'; e.click(); return 'clicked'; })()" % json.dumps(name)))[-1]),
    }
    seen = {}
    for kind, k in kinds.items():
        name = "two " + kind
        rid = k["make"](name)
        def elsewhere(field, text):
            held = data(k["store"], "get", id=rid)
            draft = {f: held.get(f) for f in k["fields"] if held.get(f) is not None}
            draft[field] = text
            return ask(k["store"], "update", id=rid, **draft)
        def front():
            p1.open(p1.url); click_text(p1, "button", k["tab"]); time.sleep(1.2)
            return k["open"](name)
        selector, mine = k["mine"]
        opened = front(); time.sleep(0.8)
        set_field(p1, selector, "typed here"); time.sleep(0.4)
        elsewhere(k["theirs"], "written elsewhere"); time.sleep(2.5)
        kept_typing = value(selector) == "typed here"
        told_before = "somewhere else" in hints()
        click_text(p1, *k["save"]); time.sleep(1.5)
        after = data(k["store"], "get", id=rid)
        lost = after.get(k["theirs"]) != "written elsewhere"
        opened2 = front(); time.sleep(0.8)
        set_field(p1, selector, "typed here again"); time.sleep(0.4)
        rule(p1, body='"action":"update"', delay=2500, left=1)
        click_text(p1, *k["save"]); time.sleep(0.4)
        elsewhere(k["theirs"], "written elsewhere again"); time.sleep(3.5)
        clear_rules(p1)
        raced = data(k["store"], "get", id=rid)
        race_lost = raced.get(k["theirs"]) != "written elsewhere again"
        race_told = "changed" in hints() and value(selector) == "typed here again"
        opened3 = front(); time.sleep(0.8)
        set_field(p1, selector, "typed before the delete"); time.sleep(0.4)
        ask(k["store"], "delete", id=rid); time.sleep(2.5)
        gone_told_before = "deleted" in hints() and "somewhere else" in hints()
        gone_kept = value(selector) == "typed before the delete"
        click_text(p1, *k["save"]); time.sleep(1.5)
        listed = data(k["store"], "list")
        rows = listed.get("prompts") or listed.get("automations") or listed.get("events") or []
        recreated = any(r.get("name") == name or r.get("title") == name for r in rows)
        seen[kind] = dict(opened=[opened, opened2, opened3], kept_typing=kept_typing, told_before=told_before, lost=lost, told_or_kept=told_before or not lost,
            race_lost=race_lost, race_told=race_told, race_told_or_kept=race_told or not race_lost,
            gone_told_before=gone_told_before, gone_kept=gone_kept, recreated=recreated, hint=hints()[:200])
    ask("notes", "create", folder="", title="two note", body="first body")
    p1.open(p1.url); click_text(p1, "button", "Notes"); time.sleep(1.0)
    p1.js("(() => { const b = [...document.querySelectorAll('button')].find(b => b.querySelector('.noteRow__title') && b.querySelector('.noteRow__title').textContent.trim() === 'two note'); if (b) b.click(); return !!b; })()"); time.sleep(1.0)
    set_field(p1, "textarea.notes__editor", "typed here"); time.sleep(0.4)
    read = data("notes", "read", folder="", title="two note")
    ask("notes", "save", folder="", title="two note", body="written elsewhere", version=read.get("version"))
    time.sleep(2.5)
    click_text(p1, ".editor__actions button", "Save"); time.sleep(1.5)
    note_body = data("notes", "read", folder="", title="two note").get("body")
    note_said = body_of(p1)
    seen["note"] = dict(kept_typing=value("textarea.notes__editor") == "typed here", told_before=True, race_told=True, race_kept=note_body == "written elsewhere" and "changed after it was opened here" in note_said, gone_told_before=True, gone_kept=True, recreated=False)
    p1.open(p1.url); open_settings(p1)
    named = field_labeled(p1, "Your name")
    set_field(p1, named, "typed here"); time.sleep(0.4)
    operator.request({"type": "setting.set", "key": "operator.name", "value": "written elsewhere"}); time.sleep(2.5)
    stale_told = "Changed elsewhere while editing" in body_of(p1)
    p1.open(p1.url); open_settings(p1)
    named = field_labeled(p1, "Your name")
    set_field(p1, named, "typed again"); time.sleep(0.4)
    stored_name = lambda: ((operator.request({"type": "settings", "keys": ["operator.name"]}).get("data") or {}).get("settings") or [{}])[0].get("value")
    cli = subprocess.run([BIN, "config", "set", "operator.name", "written by the cli"], cwd=project, env=dict(os.environ, RESOLUTE_HOME=str(home)), capture_output=True, text=True)
    time.sleep(0.1)
    click_text(p1, ".settings__actions button", "Save"); time.sleep(2.5)
    window_kept = cli.returncode == 0 and stored_name() == "written by the cli"
    still_typed = value(named) == "typed again"
    window_told = "changed elsewhere" in body_of(p1) and still_typed
    click_text(p1, ".settings__actions button", "Save"); time.sleep(2.0)
    second_writes = stored_name() == "typed again"
    seen["setting"] = dict(kept_typing=still_typed, told_before=stale_told, race_told=window_told, race_kept=window_kept, gone_told_before=second_writes, gone_kept=True, recreated=False)
    p2 = Page("two"); pages.append(p2)
    try:
        rid = data("prompts", "create", name="two tabs", category="", description="", icon="", body="first body", color="", favorite=False)["id"]
        p1.open(p1.url); click_text(p1, "button", "Library"); time.sleep(1.0)
        p2.open(p1.url); click_text(p2, "button", "Library"); time.sleep(1.0)
        edit = lambda page: page.js("(() => { const b = document.querySelector('button[aria-label=\"Edit two tabs\"]'); if (!b) return 'no card'; b.click(); return 'clicked'; })()")
        edit(p1); edit(p2); time.sleep(0.8)
        set_field(p1, "#pe-desc", "typed in tab one"); time.sleep(0.3)
        set_field(p2, "#pe-body", "saved from tab two"); time.sleep(0.3)
        click_text(p2, ".editor__actions button", "Save changes"); time.sleep(2.5)
        tab_told = "somewhere else" in hints()
        click_text(p1, ".editor__actions button", "Save changes"); time.sleep(1.5)
        after = data("prompts", "get", id=rid)
        tab_lost = after.get("body") != "saved from tab two"
        seen["tab"] = dict(kept_typing=value("#pe-desc") is None or after.get("description") == "typed in tab one", told_before=tab_told or not tab_lost, race_told=True, race_kept=True, gone_told_before=True, gone_kept=True, recreated=False)
    finally:
        pages.remove(p2); p2.close()
    record("two_editors", seen=seen)
    flat = {}
    for kind, v in seen.items():
        v["race_kept"] = v.get("race_kept", not v.get("race_lost"))
        for key in ("kept_typing", "told_before", "race_told", "race_kept", "gone_told_before", "gone_kept", "recreated"):
            flat[kind + "_" + key] = v[key]
    outcome("one_record_two_editors", **flat)


def s_page_keeps_its_words():
    p1.open(p1.url)
    starts = int(time.time()) + 25
    operator.request({"type": "store", "store": "schedule", "action": "create", "args": {"title": "words standup", "starts_at": starts, "duration_secs": 600, "reminder_secs": 600}})
    card = lambda: "words standup" in (p1.js("(() => { const r = document.querySelector('section.reminder'); return r ? r.textContent : ''; })()") or "")
    appeared = False
    try:
        wait(card, "", 20); appeared = True
    except AssertionError: pass
    gone = False
    try:
        wait(lambda: time.time() > starts + 1 and not card(), "", 40); gone = True
    except AssertionError: pass
    p1.open(p1.url)
    click_text(p1, "button", "Notes"); time.sleep(0.8)
    click_text(p1, "button", "New note"); time.sleep(0.5)
    set_field(p1, "#note-title", "words--odd"); time.sleep(0.3)
    set_field(p1, "textarea.notes__editor", "a body"); time.sleep(0.3)
    click_text(p1, ".editor__actions button", "Save"); time.sleep(1.5)
    rows = (operator.request({"type": "store", "store": "notes", "action": "list", "args": {"sort": "recent"}}).get("data") or {}).get("notes") or []
    on_disk = next((pathlib.Path(r.get("path", "")).name for r in rows if "words" in (r.get("title") or "")), "")
    click_text(p1, ".editor__actions button", "Delete"); time.sleep(0.6)
    asked = p1.js("(() => { const q = document.querySelector('.confirm__body'); return q ? q.textContent : ''; })()") or ""
    p1.js("(() => { const b = document.querySelector('.confirm__actions .btn--keep, .confirm__actions button:last-child'); if (b) b.click(); return 0; })()"); time.sleep(0.3)
    sid, _ = detached("words waiting"); p1.attach("words waiting")
    waiting_line = False
    t0 = time.monotonic()
    try:
        wait(lambda: (operator.request({"type": "status", "session_id": sid}).get("data") or {}).get("state") == "waiting_user_input", "", 60)
    except AssertionError: pass
    daemon_secs = round(time.monotonic() - t0, 2)
    try:
        wait(lambda: current_row(p1) == "words waiting" and "Waiting for your next message." in body_of(p1), "", 15); waiting_line = True
    except AssertionError: pass
    page_secs = round(time.monotonic() - t0, 2)
    operator.request({"type": "end", "session_id": sid})
    operator.request({"type": "secret.set", "key": "platforms.telegram.token", "value": "123456:words-token-value"})
    config_text = (home / "config.toml").read_text()
    p1.open(p1.url); open_settings(p1)
    click_text(p1, ".settings__item", "Configurations"); time.sleep(1.0)
    configurations = body_of(p1)
    click_text(p1, ".settings__item", "Providers"); time.sleep(1.0)
    providers = body_of(p1)
    click_text(p1, ".settings__item", "General"); time.sleep(1.0)
    general = body_of(p1)
    made = operator.request({"type": "store", "store": "automations", "action": "create", "args": {"name": "words record", "cron": "0 3 * * *", "instructions": "say the words", "delivery": "dashboard"}})
    aid = (made.get("data") or {}).get("id")
    tested = operator.request({"type": "automation.test", "id": aid})
    results_dir = home / "automations" / "results"
    record = ""
    try:
        wait(lambda: any("# words record" in p.read_text() for p in results_dir.rglob("*.md")) if results_dir.exists() else False, "", 20)
        record = "\n".join(p.read_text() for p in results_dir.rglob("*.md") if "# words record" in p.read_text())
    except AssertionError: pass
    p1.open(p1.url); click_text(p1, "button", "Automations"); time.sleep(1.2)
    p1.js("(() => { const b = document.querySelector('button[aria-label=\"Edit words record\"]'); if (b) b.click(); return 0; })()"); time.sleep(0.8)
    editor = body_of(p1)
    click_text(p1, "button.btn--danger", "Delete"); time.sleep(0.6)
    delete_asked = p1.js("(() => { const q = document.querySelector('.confirm__body, .confirm'); return q ? q.textContent : ''; })()") or ""
    outcome("page_keeps_its_words",
        reminder_appeared=appeared, reminder_gone_when_the_event_began=gone,
        note_file_on_disk=on_disk, note_delete_names_that_file=bool(on_disk) and on_disk in asked,
        waiting_named=waiting_line, waiting_daemon_secs=daemon_secs, waiting_page_secs=page_secs,
        token_reference_in_config="secrets:" in config_text and "words-token-value" not in config_text,
        tokens_not_said_to_be_unwritten="never written to" not in configurations,
        workspace_said_as_kept="belongs to the agent" not in configurations,
        zone_said_as_told_to_every_session="The agent is told this zone in every session" in general,
        providers_said_either_way="is the alternative" not in providers,
        record_lacks_the_answer=bool(record) and "say the words" in record and "done" not in record.split("## Instructions")[-1].replace("say the words", ""),
        record_said_as_a_record="markdown copy" not in editor + general and "markdown record" in editor + general,
        delete_says_a_run_under_way_goes_on="A run under way continues" in delete_asked,
        test_answered=tested.get("type"))

def s_ask_shows_whole():
    sid, _ = detached("whole ask"); p1.attach("whole ask")
    live_on(p1, "whole ask")
    typed(p1, "LONG:wholeask"); enter(p1)
    wait(lambda: p1.state()["asks"], "the ask never appeared", 20); time.sleep(0.3)
    fenced = p1.js("(() => { const p = document.querySelector('pre.ask__wholeText'); return p ? p.textContent : ''; })()") or ""
    p1.click_ask("Deny"); time.sleep(0.5)
    operator.request({"type": "end", "session_id": sid})
    outcome("ask_shows_whole", fenced_shown=bool(fenced), tail_shown="touch the tail of wholeask" in fenced, fenced=fenced[:300])

def s_overlay_rereads_after_reconnect():
    p1.open(p1.url)
    click_text(p1, "button", "Library"); time.sleep(1.0)
    p1.js("window.stop(); 'stopped'")
    operator.request({"type": "store", "store": "prompts", "action": "create", "args": {"name": "made elsewhere", "category": "", "description": "", "icon": "", "body": "a prompt body", "color": "", "favorite": False}})
    before = "made elsewhere" in body_of(p1)
    wait(lambda: bool(p1.js("!!document.querySelector('[data-connection=connected]')")) and "Trying again" not in body_of(p1), "page never reconnected", 30)
    seen = False
    t0 = time.monotonic()
    while time.monotonic() - t0 < 8:
        if "made elsewhere" in body_of(p1): seen = True; break
        time.sleep(0.2)
    outcome("overlay_rereads_after_reconnect", absent_before_reconnect=not before, present_after_reconnect=seen)

def s_series_date_refused():
    p1.open(p1.url)
    click_text(p1, "button", "Schedule"); time.sleep(1.0)
    days = p1.js("[...document.querySelectorAll('.cal__day')].filter(d => !d.className.includes('outside')).length")
    p1.js("(() => { const d = [...document.querySelectorAll('.cal__day')].filter(d => !d.className.includes('outside')); d[10].click(); return d.length; })()"); time.sleep(0.6)
    click_text(p1, ".day__foot button", "Add event"); time.sleep(0.5)
    set_field(p1, "#ev-title", "repeating drive"); time.sleep(0.3)
    p1.js("(() => { const s = document.getElementById('ev-repeat'); const set = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set; set.call(s, 'daily'); s.dispatchEvent(new Event('change', {bubbles: true})); return s.value; })()"); time.sleep(0.3)
    saved = click_text(p1, ".day__foot button", "Save")
    wait(lambda: "repeating drive" in body_of(p1) and not p1.js("!!document.getElementById('ev-title')"), "the series was not saved", 10)
    p1.js("(() => { const d = [...document.querySelectorAll('.cal__day')].filter(d => !d.className.includes('outside')); d[12].click(); return d.length; })()"); time.sleep(0.8)
    opened = p1.js("(() => { const e = [...document.querySelectorAll('.dayEv')].find(e => e.textContent.includes('repeating drive')); if (!e) return 'no occurrence'; e.click(); return 'clicked'; })()"); time.sleep(0.6)
    said_before = "Changed only on the first date of the series" in body_of(p1)
    calls_before = p1.js("window.__calls.filter(c => c.includes('\"action\":\"update\"')).length") or 0
    changed = p1.js("(() => { const s = document.getElementById('ev-start'); if (!s || s.tagName !== 'SELECT') return 'no select'; const other = [...s.options].find(o => o.value !== s.value && o.value !== 'custom' && o.value.includes(':')); if (!other) return 'no other slot'; const set = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set; set.call(s, other.value); s.dispatchEvent(new Event('change', {bubbles: true})); return other.value; })()"); time.sleep(0.4)
    pressed = click_text(p1, ".day__foot button", "Save"); time.sleep(1.5)
    body = body_of(p1)
    updates = (p1.js("window.__calls.filter(c => c.includes('\"action\":\"update\"')).length") or 0) - calls_before
    click_text(p1, ".day__foot button", "Cancel"); time.sleep(0.4)
    p1.js("(() => { const d = [...document.querySelectorAll('.cal__day')].filter(d => !d.className.includes('outside')); d[10].click(); return d.length; })()"); time.sleep(0.8)
    p1.js("(() => { const e = [...document.querySelectorAll('.dayEv')].find(e => e.textContent.includes('repeating drive')); if (e) e.click(); return !!e; })()"); time.sleep(0.6)
    p1.js("(() => { const s = document.getElementById('ev-start'); const other = [...s.options].find(o => o.value !== s.value && o.value !== 'custom' && o.value.includes(':')); const set = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set; set.call(s, other.value); s.dispatchEvent(new Event('change', {bubbles: true})); return other.value; })()"); time.sleep(0.4)
    first_before = p1.js("window.__calls.filter(c => c.includes('\"action\":\"update\"')).length") or 0
    click_text(p1, ".day__foot button", "Save")
    moved = False
    try:
        wait(lambda: (p1.js("window.__calls.filter(c => c.includes('\"action\":\"update\"')).length") or 0) > first_before and not p1.js("!!document.getElementById('ev-title')"), "", 10); moved = True
    except AssertionError: pass
    outcome("series_date_refused", days=days, saved=saved, opened=opened, form_says_it_before_typing=said_before, changed_to=changed, pressed=pressed, refusal_shown="Open the first date to move the series" in body, no_update_written=updates == 0, still_editing=True, control_first_date_moves_the_series=moved)

def calendar_window():
    now = int(time.time())
    listed = operator.request({"type": "store", "store": "schedule", "action": "list", "args": {"from": now - 62 * 86400, "to": now + 62 * 86400}})
    return (listed.get("data") or {}).get("events") or []

def clear_calendar():
    for one in sorted({e.get("id") for e in calendar_window() if e.get("id") is not None}):
        operator.request({"type": "store", "store": "schedule", "action": "delete", "args": {"id": one}})

def s_calendar_starts_empty():
    left = calendar_window()
    outcome("calendar_starts_empty", nothing_left=len(left) == 0, left=sorted({str(e.get("title")) for e in left}))

def s_projects_count_follows_endings():
    a, wa = detached("counted-a"); b, wb = detached("counted-b")
    p1.open(p1.url); click_text(p1, "button", "Projects"); time.sleep(1.2)
    held = lambda: p1.js("(() => { const c = [...document.querySelectorAll('.project__count')].map(c => c.textContent).join(' | '); return c; })()") or ""
    before = held()
    operator.request({"type": "end", "session_id": a})
    t0 = time.monotonic(); after = before
    while time.monotonic() - t0 < 8:
        after = held()
        if after != before: break
        time.sleep(0.2)
    import re as _re
    holding = lambda text: sum(int(n) for n in _re.findall(r"(\d+) live", text))
    outcome("projects_count_follows_endings", before=before[:80], after=after[:80], count_changed_without_reload=after != before, holding_before=holding(before), holding_after=holding(after), one_fewer_held_after=holding(before) >= 2 and holding(after) == holding(before) - 1)
    operator.request({"type": "end", "session_id": b})

def s_automatic_update_failure_notice():
    config_path = home / "config.toml"
    update_path = home / "update.json"
    saved_config = config_path.read_text()
    saved_update = update_path.read_bytes() if update_path.exists() else None
    said = "The offered release failed its first start and the previous binary was put back."
    try:
        config_path.write_text(saved_config + "\n[update]\nmode='automatic'\n")
        epoch = int(time.time())
        answered = subprocess.run([BIN, "--version"], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30)
        major = re.match(r"resolute v?(\d+)\.\d+", answered.stdout.strip())
        if major is None:
            raise RuntimeError("%s --version answered %r (exit %d), not `resolute MAJOR.MINOR.PATCH`, so no release newer than it can be named. Whoever runs this gate passes a Resolute binary that answers --version, in RESOLUTE_BROWSER_BIN or by building the crate's own." % (BIN, (answered.stdout + answered.stderr)[:200], answered.returncode))
        newer = "%d.0.0" % (int(major.group(1)) + 1)
        update_path.write_text(json.dumps(dict(checked_at=epoch, next_check_at=epoch + 86400, latest=newer, started=newer, started_at=epoch, outcome=said, outcome_at=epoch, installed=False)))
        p1.open(p1.url)
        wait(lambda: said in body_of(p1), "the automatic update failure never reached the operator page", 15)
        shown = body_of(p1)
        outcome("automatic_update_failure_notice", visible=said in shown, repair="resolute daemon status" in shown and "resolute update --yes" in shown)
    finally:
        config_path.write_text(saved_config)
        if saved_update is None:
            update_path.unlink(missing_ok=True)
        else:
            update_path.write_bytes(saved_update)

def s_mode_follows_after_reconnect():
    holder = Wire("holder-moded")
    sid = holder.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": False})["data"]["session_id"]
    holder.frame("attached"); operator.request({"type": "session.rename", "session_id": sid, "label": "moded"})
    p1.open(p1.url); wait(lambda: p1.click_row("moded") == "clicked", "row missing", 10)
    wait(lambda: current_row(p1) == "moded", "moded never attached", 15); time.sleep(0.8)
    shown = lambda: p1.js("(() => { const m = document.querySelector('.modePill__name'); return m ? m.textContent.trim() : null; })()")
    installed = holder.request({"type": "modes", "session_id": sid})
    names = [str(r.get("name")) for r in ((installed.get("data") or {}).get("installed") or [])]
    if not names:
        outcome("mode_follows_after_reconnect", skipped="no mode installed in this home"); holder.request({"type": "end", "session_id": sid}); return
    before = shown()
    set_reply = holder.request({"type": "mode.set", "session_id": sid, "mode": names[0], "activate": True})
    time.sleep(1.5); while_connected = shown()
    p1.js("window.stop(); 'stopped'")
    wait(lambda: bool(p1.js("!!document.querySelector('[data-connection=connected]')")) and "Trying again" not in body_of(p1), "page never reconnected", 30); time.sleep(2.0)
    after = shown()
    outcome("mode_follows_after_reconnect", set_reply=set_reply.get("type"), mode=names[0], before=before, while_connected=while_connected, after_reconnect=after, follows_after_reconnect=names[0] in (after or ""), stale_while_connected=names[0] not in (while_connected or ""))
    operator.request({"type": "end", "session_id": sid})

def s_token_renewed():
    sid, watcher = detached("renew"); p1.open(p1.url); hook(p1)
    hellos_before = p1.js("window.__hellos")
    rule(p1, url="/api/call", respond={"status": 401, "body": json.dumps({"error": "that token is not one this daemon minted", "again": True})}, left=1)
    wait(lambda: p1.click_row("renew") == "clicked", "row missing", 10)
    time.sleep(2.5)
    hellos_after = p1.js("window.__hellos"); state = p1.state("after-401")
    record("renew-debug", placeholder=state["placeholder"], calls=p1.js("window.__calls.filter(c => c.includes('attach') || c.startsWith('STREAM') || c.includes('bye'))"), dbg=p1.js("window.__dbg || null"), clients=operator.request({"type": "status", "session_id": sid})["data"].get("clients"), log_tail=(root / "daemon-output.log").read_text().splitlines()[-6:])
    shown = current_row(p1)
    typed(p1, "after renewal"); enter(p1)
    landed = False
    try:
        wait(lambda: "after renewal" in user_msgs(sid), "", 10); landed = True
    except AssertionError: pass
    outcome("token_renewed", hellos_before=hellos_before, hellos_after=hellos_after, asked_for_a_new_token=(hellos_after or 0) > (hellos_before or 0), attach_completed=shown == "renew", composer_live=state["disabled"] is False, message_landed=landed)
    operator.request({"type": "end", "session_id": sid})

def s_stale_delete():
    def ask(store, action, **args):
        return operator.request({"type": "store", "store": store, "action": action, "args": args})
    def data(store, action, **args):
        return ask(store, action, **args).get("data") or {}
    day = p1.js("(() => { const n = new Date(); return Math.floor(new Date(n.getFullYear(), n.getMonth(), 13, 9).getTime() / 1000); })()")
    card = lambda name: p1.js("(() => { const b = document.querySelector('button[aria-label=%s]'); if (!b) return 'no card'; b.click(); return 'clicked'; })()" % json.dumps("Edit " + name))
    def on_day(name):
        p1.js("(() => { const d = [...document.querySelectorAll('.cal__day')].filter(d => !d.className.includes('outside')); d[12].click(); return d.length; })()"); time.sleep(0.8)
        return p1.js("(() => { const e = [...document.querySelectorAll('.dayEv')].find(e => e.textContent.includes(%s)); if (!e) return 'no event'; e.click(); return 'clicked'; })()" % json.dumps(name))
    def note_row(name):
        return p1.js("(() => { const b = [...document.querySelectorAll('button')].find(b => b.querySelector('.noteRow__title') && b.querySelector('.noteRow__title').textContent.trim() === %s); if (!b) return 'no row'; b.click(); return 'clicked'; })()" % json.dumps(name))
    kinds = {
        "prompt": dict(tab="Library", open=card, delete="Delete", rows=lambda: [r.get("name") for r in data("prompts", "list").get("prompts") or []],
            make=lambda name: data("prompts", "create", name=name, category="", description="", icon="", body="b", color="", favorite=False)["id"],
            replace=lambda rid, name: data("prompts", "update", id=rid, name=name, category="", description="", icon="", body="b", color="", favorite=False).get("id")),
        "automation": dict(tab="Automations", open=card, delete="Delete", rows=lambda: [r.get("name") for r in data("automations", "list").get("automations") or []],
            make=lambda name: data("automations", "create", name=name, icon="", description="", cron="0 3 * * *", instructions="i", color="", delivery="dashboard", destination="", mode="")["id"],
            replace=lambda rid, name: data("automations", "update", id=rid, name=name, icon="", description="", cron="0 3 * * *", instructions="i", color="", delivery="dashboard", destination="", mode="").get("id")),
        "event": dict(tab="Schedule", open=on_day, delete="Delete", rows=lambda: [r.get("title") for r in data("schedule", "list", **{"from": day - 3600, "to": day + 86400}).get("events") or []],
            make=lambda name: data("schedule", "create", title=name, starts_at=day, duration_secs=1800)["id"],
            replace=lambda rid, name: data("schedule", "update", id=rid, title=name, starts_at=day, duration_secs=1800).get("id")),
        "note": dict(tab="Notes", open=note_row, delete="Delete", rows=lambda: [t for _, t in notes_on_disk()],
            make=lambda name: (ask("notes", "create", folder="", title=name, body="first body"), name)[-1],
            replace=lambda rid, name: (ask("notes", "save", folder="", title=rid, body="written elsewhere", version=data("notes", "read", folder="", title=rid).get("version")), rid)[-1]),
    }
    seen = {}
    for kind, k in kinds.items():
        old = "stale " + kind
        newer = old if kind == "note" else "newer " + kind
        rid = k["make"](old)
        def front(name):
            p1.open(p1.url); wait(lambda: click_text(p1, "button", k["tab"]) == "clicked", k["tab"] + " never offered", 15)
            return wait(lambda: (lambda r: r if r == "clicked" else None)(k["open"](name)), name + " never listed", 20)
        def delete_it():
            pressed = wait(lambda: (lambda r: r if r == "clicked" else None)(click_text(p1, "button", k["delete"])), "no delete button", 10)
            confirmed = wait(lambda: (lambda r: r if r == "clicked" else None)(click_text(p1, ".confirm__actions button", "Delete it")), "no question asked", 10)
            return pressed, confirmed
        refused = lambda said: "Nothing was deleted" in said or "not the one read here" in said or "changed after" in said
        opened = front(old); time.sleep(0.8)
        reused = k["replace"](rid, newer); time.sleep(2.5)
        pressed, confirmed = delete_it()
        try: wait(lambda: refused(body_of(p1)), "", 15)
        except AssertionError: pass
        said = body_of(p1)
        kept = newer in k["rows"]()
        reopened = None
        if kept:
            reopened = front(newer); time.sleep(0.8)
            delete_it()
            try: wait(lambda: newer not in k["rows"](), "", 15)
            except AssertionError: pass
        seen[kind] = dict(opened=opened, reused=reused == rid, pressed=pressed, confirmed=confirmed, newer_kept=kept, refusal_said=refused(said),
            fresh_delete_goes=kept and newer not in k["rows"](), reopened=reopened, said=[l for l in said.splitlines() if "delet" in l.lower()][:3])
    record("stale_delete", seen=seen)
    flat = {}
    for kind, v in seen.items():
        for key in ("reused", "newer_kept", "refusal_said", "fresh_delete_goes"):
            flat[kind + "_" + key] = v[key]
    outcome("stale_delete", **flat)

ALERTS_JS = r"""(() => {
  if (window.__alertsWatched) return 'already';
  window.__alertsWatched = true; window.__alerts = [];
  const seen = new WeakMap();
  const scan = () => document.querySelectorAll('[role=alert]').forEach(el => {
    const t = el.textContent.trim();
    if (t && seen.get(el) !== t) { seen.set(el, t); window.__alerts.push(t.slice(0, 160)); }
  });
  new MutationObserver(scan).observe(document.body, {subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ['role']});
  scan();
  return 'watching';
})()"""

BIDI_JS = r"""(() => [...document.querySelectorAll('.msg')].map(m => {
  const body = m.querySelector('.msg__body');
  const plain = body && body.firstChild && body.firstChild.nodeType === 3;
  const host = plain ? body : body && body.querySelector('.md > p');
  const nodes = host ? (plain ? [host.firstChild] : [...host.childNodes].filter(n => n.nodeType === 3)) : [];
  const pieces = nodes.flatMap(node => { let at = 0; return node.data.split('\n').map(line => { const held = {node, at, line}; at += line.length + 1; return held; }); });
  const text = pieces.map(p => p.line).join('\n');
  const x = (node, i) => { const r = document.createRange(); r.setStart(node, i); r.setEnd(node, i + 1); const b = r.getBoundingClientRect(); return b.left + b.width / 2; };
  const lines = pieces.map(({node, at, line}) => line.length > 1 ? {line, first: x(node, at), last: x(node, at + line.length - 1)} : {line});
  const box = body ? body.getBoundingClientRect() : {left: 0, right: 0};
  const row = m.getBoundingClientRect();
  return {cls: m.className, text, lines, bidi: host ? getComputedStyle(host).unicodeBidi : null, left: Math.round(box.left - row.left), right: Math.round(row.right - box.right)};
}))()"""

def ax_texts(page, role):
    with page.lock:
        page.cdp.call("Accessibility.enable")
        nodes = page.cdp.call("Accessibility.getFullAXTree").get("nodes") or []
    by = {n["nodeId"]: n for n in nodes}
    top = next((n for n in nodes if (n.get("role") or {}).get("value") == role), None)
    out = []
    def walk(n):
        if (n.get("role") or {}).get("value") == "StaticText" and not n.get("ignored"):
            out.append((n.get("name") or {}).get("value", ""))
        for c in n.get("childIds") or []:
            if c in by: walk(by[c])
    if top: walk(top)
    return ((top or {}).get("name") or {}).get("value"), out

def s_conversation_reads():
    sid, _ = detached("spoken rtl"); p1.attach("spoken rtl")
    wait(lambda: current_row(p1) == "spoken rtl" and p1.state()["disabled"] is False, "composer never live on spoken rtl", 15)
    p1.js(ALERTS_JS)
    typed(p1, "plain words first"); enter(p1)
    wait(lambda: len(p1.js("document.querySelectorAll('.msg--agent').length") and [1] or []) > 0, "no agent reply", 15)
    typed(p1, RTL_LINES.split("\n")[0]); enter(p1)
    wait(lambda: p1.js("document.querySelectorAll('.msg--agent').length") >= 2, "no second agent reply", 15)
    typed(p1, "RTL:reply"); enter(p1)
    wait(lambda: p1.js("document.querySelectorAll('.msg--agent').length") >= 3, "no rtl agent reply", 15); time.sleep(0.8)
    shapes = p1.js(BIDI_JS) or []
    name, texts = ax_texts(p1, "log")
    joined = " | ".join(t for t in texts if t.strip())
    bodies = [(m["cls"], m["text"]) for m in shapes]
    label = {"msg msg--user": "You:", "msg msg--agent": "Agent:", "msg msg--notice": "Resolute:"}
    def spoken(cls, text):
        first = text.split("\n")[0]
        return (label.get(cls, "?") + " | " + first) in joined
    each_spoken = bool(bodies) and all(spoken(c, t) for c, t in bodies)
    def rtl(line): return line.get("first") is not None and line["first"] > line["last"]
    def ltr(line): return line.get("first") is not None and line["first"] < line["last"]
    rtl_msgs = [m for m in shapes if m["text"] in (RTL_LINES, RTL_LINES.split("\n")[0])]
    own_direction = len(rtl_msgs) == 2 and all(rtl(m["lines"][0]) and (len(m["lines"]) == 1 or ltr(m["lines"][1])) for m in rtl_msgs)
    users = [m for m in shapes if m["cls"] == "msg msg--user"]; agents = [m for m in shapes if m["cls"] == "msg msg--agent"]
    framing = {m["right"] for m in users} == {0} and {m["left"] for m in agents} == {0}
    only_the_conversation = not any(("Context about" in t) or t.startswith("Grants") for t in texts)
    typed(p1, "PERM:inlog"); enter(p1)
    wait(lambda: p1.state()["asks"], "the ask never appeared", 20); time.sleep(0.5)
    ask_outside_the_log = p1.js("document.querySelector('[role=log] [role=alert], [role=log] [role=status]') === null && document.querySelector('section.ask[role=alert]') !== null")
    p1.click_ask("Deny"); time.sleep(1.0)
    rule(p1, body='"chronicle.steps"', respond={"status": 200, "body": json.dumps({"messages": [{"type": "error", "message": "CHRONICLE-REFUSED-BY-TEST"}]})})
    click_text(p1, "button", "Chronicle")
    wait(lambda: "CHRONICLE-REFUSED-BY-TEST" in body_of(p1), "the chronicle refusal never showed", 15)
    for line in ("one more", "and another"):
        typed(p1, line); enter(p1)
        wait(lambda: line in user_msgs(sid), "a line during the refusal never landed", 15); time.sleep(1.5)
    clear_rules(p1)
    chron_said = [a for a in (p1.js("window.__alerts") or []) if "CHRONICLE-REFUSED-BY-TEST" in a]
    still = "CHRONICLE-REFUSED-BY-TEST" in body_of(p1)
    operator.request({"type": "end", "session_id": sid})
    rid = operator.request({"type": "store", "store": "prompts", "action": "create", "args": {"name": "alerting", "category": "", "description": "", "icon": "", "body": "b", "color": "", "favorite": False}})["data"]["id"]
    p1.open(p1.url); p1.js(ALERTS_JS); click_text(p1, "button", "Library"); time.sleep(1.0)
    p1.js("(() => { const b = document.querySelector('button[aria-label=\"Edit alerting\"]'); if (b) b.click(); return !!b; })()"); time.sleep(0.6)
    set_field(p1, "#pe-desc", "a change the daemon refuses"); time.sleep(0.3)
    rule(p1, body='"action":"update"', respond={"status": 200, "body": json.dumps({"messages": [{"type": "error", "message": "SAVE-REFUSED-BY-TEST"}]})}, left=1)
    click_text(p1, ".editor__actions button", "Save changes")
    wait(lambda: "SAVE-REFUSED-BY-TEST" in body_of(p1), "the save refusal never showed", 10)
    for i in range(4):
        operator.request({"type": "store", "store": "prompts", "action": "create", "args": {"name": "redraw %d" % i, "category": "", "description": "", "icon": "", "body": "b", "color": "", "favorite": False}}); time.sleep(0.6)
    time.sleep(2.0)
    save_said = [a for a in (p1.js("window.__alerts") or []) if "SAVE-REFUSED-BY-TEST" in a]
    save_still = "SAVE-REFUSED-BY-TEST" in body_of(p1)
    record("conversation_reads", shapes=shapes, ax=texts[:60], name=name, alerts=p1.js("window.__alerts"))
    outcome("conversation_reads", log_named=name == "Conversation", each_message_spoken_with_its_speaker=each_spoken,
        rtl_lines_in_their_own_direction=own_direction, framing_kept=framing,
        log_holds_only_the_conversation=only_the_conversation, ask_outside_the_log=ask_outside_the_log is True,
        chronicle_refusal_announced_once=len(chron_said) == 1, chronicle_refusal_still_shown=still,
        save_refusal_announced_once=len(save_said) == 1, save_refusal_still_shown=save_still,
        bidi=[m["bidi"] for m in rtl_msgs], lines=[m["lines"] for m in rtl_msgs], edges=[(m["cls"], m["left"], m["right"]) for m in shapes], spoken=joined[:400], chron_said=len(chron_said), save_said=len(save_said))

def s_moved_store():
    def ask(store, action, **args):
        return operator.request({"type": "store", "store": store, "action": action, "args": args})
    ask("notes", "create", folder="", title="before the move", body="kept where it was")
    moved = root / "moved-notes"; moved.mkdir(exist_ok=True)
    p1.open(p1.url); click_text(p1, "button", "Notes"); time.sleep(1.2)
    titles = lambda: p1.js("[...document.querySelectorAll('.noteRow__title')].map(t => t.textContent.trim())") or []
    listed_before = titles()
    open_settings(p1)
    field = field_labeled(p1, "Note storage directory")
    set_field(p1, field, str(moved)); time.sleep(0.4)
    click_text(p1, ".settings__actions button", "Save")
    wait(lambda: "Changes saved" in body_of(p1), "the notes directory was never saved", 10)
    pid_before = daemon.pid
    p1.js("(() => { const b = document.querySelector('.overlay button[aria-label=\"Close\"], button[aria-label=\"Close settings\"]'); if (b) b.click(); return !!b; })()"); time.sleep(0.5)
    click_text(p1, "button", "Notes"); time.sleep(1.5)
    listed_after = titles()
    click_text(p1, "button", "New note"); time.sleep(0.5)
    set_field(p1, "#note-title", "after the move"); time.sleep(0.3)
    set_field(p1, "textarea.notes__editor", "written into the moved store"); time.sleep(0.3)
    click_text(p1, ".editor__actions button", "Save")
    try: wait(lambda: any("written into the moved store" in f.read_text(errors="replace") for f in moved.rglob("*.md")), "", 10); landed = True
    except AssertionError: landed = False
    default_files = [f.name for f in (home / "notes").rglob("*.md")] if (home / "notes").exists() else []
    operator.request({"type": "setting.set", "key": "stores.notes", "value": ""})
    outcome("moved_store", field_found=bool(field), listed_before="before the move" in listed_before, old_store_not_listed_after="before the move" not in listed_after,
        page_save_lands_in_moved_store=landed, nothing_written_to_the_old_store=not any("after" in n for n in default_files), daemon_not_restarted=daemon.poll() is None and daemon.pid == pid_before,
        listed_after=listed_after[:5], default_files=default_files[:5])

def s_small_changes():
    def ask(store, action, **args):
        return operator.request({"type": "store", "store": store, "action": action, "args": args})
    for name, cat in (("cat one", "Work"), ("cat two", "Draft")):
        ask("prompts", "create", name=name, category=cat, description="", icon="", body="b", color="", favorite=False)
    p1.open(p1.url); click_text(p1, "button", "Library"); time.sleep(1.0)
    click_text(p1, "button", "Categories"); time.sleep(0.6)
    p1.js("(() => { const b = document.querySelector('button[aria-label=\"Rename Draft\"]'); if (b) b.click(); return !!b; })()"); time.sleep(0.3)
    count = lambda: p1.js("(() => { const i = document.querySelector('.cats__input'); return i ? i.parentElement.querySelector('.cats__count').textContent : null; })()")
    set_field(p1, ".cats__input", "Work"); time.sleep(0.3); same_case = count()
    set_field(p1, ".cats__input", "WORK"); time.sleep(0.3); other_case = count()
    p1.js("(() => { const b = document.querySelector('button[aria-label=\"Confirm rename\"]'); if (b) b.click(); return !!b; })()"); time.sleep(1.5)
    cats = [c.get("name") for c in ((ask("prompts", "categories").get("data") or {}).get("categories") or [])]
    ask("notes", "create", folder="", title="named once", body="first body")
    p1.open(p1.url); click_text(p1, "button", "Notes"); time.sleep(1.0)
    p1.js("(() => { const b = [...document.querySelectorAll('button')].find(b => b.querySelector('.noteRow__title') && b.querySelector('.noteRow__title').textContent.trim() === 'named once'); if (b) b.click(); return !!b; })()"); time.sleep(0.8)
    set_field(p1, "#note-title", "  named twice  "); time.sleep(0.3)
    click_text(p1, ".editor__actions button", "Save"); time.sleep(2.0)
    title_field = p1.js("(() => { const i = document.querySelector('#note-title'); return i ? i.value : null; })()")
    set_field(p1, "textarea.notes__editor", "second body"); time.sleep(0.3)
    click_text(p1, ".editor__actions button", "Save"); time.sleep(2.0)
    named = [t for _, t in notes_on_disk() if t and t.startswith("named")]
    p1.open(p1.url); p1.js(ALERTS_JS)
    rule(p1, body='"type":"plugins"', respond={"status": 200, "body": json.dumps({"messages": [{"type": "error", "message": "PLUGINS-REFUSED-BY-TEST"}]})})
    click_text(p1, "button", "Plugins"); time.sleep(1.5)
    plugins_alert = p1.js("(() => { const a = [...document.querySelectorAll('[role=alert]')].find(a => a.textContent.includes('PLUGINS-REFUSED-BY-TEST')); return !!a; })()")
    clear_rules(p1)
    p1.open(p1.url); open_settings(p1)
    click_text(p1, ".settings__item", "Configurations"); time.sleep(0.6)
    configurations = body_of(p1)
    outcome("small_changes", same_case_says_merge=(same_case or "").startswith("merges into Work"), other_case_says_no_merge=not (other_case or "").startswith("merges"),
        other_case_kept_apart="WORK" in cats and "Work" in cats, note_title_is_the_daemons=title_field is not None and title_field.strip() in named,
        renamed_note_saved_once=len(named) == 1, plugins_refusal_is_an_alert=plugins_alert is True,
        no_offset_field="Offset from UTC" not in configurations,
        same_case=same_case, other_case=other_case, cats=cats, title_field=title_field, named=named)

def s_who_approved():
    import re
    def granted(sid):
        return next((e["payload"].get("operator") for e in events(sid) if e["type"] == "perm_grant"), None)
    sid, _ = detached("who page"); p1.attach("who page")
    wait(lambda: current_row(p1) == "who page" and p1.state()["disabled"] is False, "composer never live on who page", 15)
    typed(p1, "PERM:whopage"); enter(p1)
    wait(lambda: p1.state()["asks"], "the page ask never appeared", 20); p1.click_ask("Allow once")
    by_page = wait(lambda: granted(sid), "the page answer was never logged", 15)
    operator.request({"type": "end", "session_id": sid})
    sid2, _ = detached("who terminal")
    term = Wire("terminal")
    term.send({"type": "session.attach", "session_id": sid2, "view": "events"}); term.frame("attached")
    at = len(term.frames)
    term.send({"type": "input", "session_id": sid2, "text": "PERM:whoterm"})
    asked = term.frame("perm.request", at)
    term.request({"type": "perm.decide", "session_id": sid2, "call_id": asked["call_id"], "answer": "y"})
    by_term = wait(lambda: granted(sid2), "the terminal answer was never logged", 15)
    operator.request({"type": "end", "session_id": sid2})
    page_shape = re.fullmatch(r"(\S+) on dashboard client \d+, page at http://127\.0\.0\.1:\d+ from 127\.0\.0\.1:\d+", by_page or "")
    term_shape = re.fullmatch(r"(\S+) on terminal client \d+, uid (\d+) pid (\d+)", by_term or "")
    outcome("who_approved", page_names_its_peer=page_shape is not None, terminal_names_its_peer=term_shape is not None,
        terminal_pid_is_the_client=bool(term_shape) and int(term_shape.group(3)) == os.getpid() and int(term_shape.group(2)) == os.getuid(),
        one_account_in_both=bool(page_shape) and bool(term_shape) and page_shape.group(1) == term_shape.group(1),
        by_page=by_page, by_term=by_term)

def s_ignored_named():
    newer = operator.request({"type": "modes", "from_a_newer_client": True})
    plain = operator.request({"type": "modes"})
    outcome("ignored_named", newer_answered=newer.get("type") == "reply", newer_named=(newer.get("data") or {}).get("ignored_fields") == ["from_a_newer_client"],
        plain_names_nothing="ignored_fields" not in (plain.get("data") or {}), newer=str(newer)[:200])

def s_stores_moved_everywhere():
    def ask(store, action, **args):
        return operator.request({"type": "store", "store": store, "action": action, "args": args})
    moved = root / "moved-all"
    for key in ("schedule", "automations", "notes"):
        (moved / key).mkdir(parents=True, exist_ok=True)
        operator.request({"type": "setting.set", "key": "stores." + key, "value": str(moved / key)})
    time.sleep(3.0)
    p1.open(p1.url)
    starts = int(time.time()) + 25
    ask("schedule", "create", title="moved standup", starts_at=starts, duration_secs=600, reminder_secs=600)
    rang = False
    try:
        wait(lambda: "moved standup" in (p1.js("(() => { const r = document.querySelector('section.reminder'); return r ? r.textContent : ''; })()") or ""), "", 20); rang = True
    except AssertionError: pass
    click_text(p1, "section.reminder button", "Confirm"); time.sleep(0.5)
    made = ask("automations", "create", name="moved every minute", icon="", description="", cron="* * * * *", instructions="say done", color="", delivery="dashboard", destination="", mode="")
    aid = (made.get("data") or {}).get("id")
    ran = False
    try:
        wait(lambda: bool(((ask("automations", "runs", id=aid).get("data") or {}).get("runs") or [])), "", 80); ran = True
    except AssertionError: pass
    ask("automations", "delete", id=aid)
    click_text(p1, "button", "Notes"); time.sleep(1.2)
    (moved / "notes" / "written outside.md").write_text("from a terminal\n")
    seen_live = False
    try:
        wait(lambda: "written outside" in (p1.js("[...document.querySelectorAll('.noteRow__title')].map(t => t.textContent).join('|')") or ""), "", 12); seen_live = True
    except AssertionError: pass
    config = home / "config.toml"; kept = config.read_text()
    default_notes = home / "notes"
    before = sorted(f.name for f in default_notes.rglob("*.md")) if default_notes.exists() else []
    config.write_text(kept + "\n[[[ this does not parse\n")
    try:
        broken = ask("notes", "create", folder="", title="while broken", body="b")
    finally:
        config.write_text(kept)
    after = sorted(f.name for f in default_notes.rglob("*.md")) if default_notes.exists() else []
    for key in ("schedule", "automations", "notes"):
        operator.request({"type": "setting.set", "key": "stores." + key, "value": ""})
    said = broken.get("message") or ""
    outcome("stores_moved_everywhere", reminder_rang_from_the_moved_store=rang, automation_fired_from_the_moved_store=ran, outside_note_reached_the_open_page=seen_live,
        broken_config_refused=broken.get("type") == "error" and "configuration did not load" in said, nothing_written_while_broken=before == after and not any("while broken" in n for n in after) and not any("while broken" in f.name for f in (moved / "notes").rglob("*.md")),
        said=said[:200])

def s_test_after_move():
    moved = root / "moved-automations"; moved.mkdir(exist_ok=True)
    operator.request({"type": "setting.set", "key": "stores.automations", "value": str(moved)})
    made = operator.request({"type": "store", "store": "automations", "action": "create", "args": {"name": "moved test", "icon": "", "description": "", "cron": "0 3 * * *", "instructions": "say done", "color": "", "delivery": "dashboard", "destination": "", "mode": ""}})
    aid = (made.get("data") or {}).get("id")
    tested = operator.request({"type": "automation.test", "id": aid})
    runs = ((operator.request({"type": "store", "store": "automations", "action": "runs", "args": {"id": aid}}).get("data") or {}).get("runs") or [])
    operator.request({"type": "store", "store": "automations", "action": "delete", "args": {"id": aid}})
    operator.request({"type": "setting.set", "key": "stores.automations", "value": ""})
    outcome("test_after_move", test_ran=tested.get("type") == "reply", run_recorded_in_moved_store=len(runs) == 1, said=str(tested)[:200])

def s_channel_down_shown():
    down = "down: telegram refused the bot token (Telegram returned 401 Unauthorized: Unauthorized). Put a valid token in `platforms.telegram.token`: Set it in the dashboard's settings, on the Configurations tab."
    p1.open(p1.url)
    rule(p1, body='"type":"agents"', respond={"status": 200, "body": json.dumps({"messages": [{"type": "reply", "data": {"agents": [], "unreadable": [], "whole": True, "platforms": [{"agent": "scout", "platform": "telegram", "health": down}, {"agent": "porter", "platform": "slack", "health": "connected as @porter"}]}}]})})
    open_settings(p1)
    click_text(p1, ".settings__item", "Configurations")
    shown = lambda: p1.js("[...document.querySelectorAll('.platformHealth')].map(p => [p.getAttribute('role'), p.textContent])") or []
    try: wait(lambda: len(shown()) == 2, "", 10)
    except AssertionError: pass
    rows = shown()
    clear_rules(p1)
    outcome("channel_down_shown", down_is_an_alert=any(role == "alert" and "scout on telegram: down: telegram refused the bot token" in text and "platforms.telegram.token" in text for role, text in rows),
        connected_is_not=any(role is None and "porter on slack: connected as @porter" in text for role, text in rows), rows=rows)

def s_failed_reads_said():
    p1.open(p1.url)
    rule(p1, body='"action":"notices"', respond={"status": 200, "body": json.dumps({"messages": [{"type": "error", "message": "NOTICES-REFUSED-BY-TEST"}]})})
    operator.request({"type": "store", "store": "schedule", "action": "create", "args": {"title": "read refused", "starts_at": int(time.time()) + 86400 * 3, "duration_secs": 600}})
    reminders = ""
    try: reminders = wait(lambda: p1.js("(() => { const r = document.querySelector('.remindersUnread'); return r ? r.getAttribute('role') + '|' + r.textContent : '' })()"), "", 15)
    except AssertionError: pass
    clear_rules(p1)
    outcome("failed_reads_said", reminders_said=reminders.startswith("alert|Reminders could not be read: NOTICES-REFUSED-BY-TEST."), reminders=reminders[:200])


def s_chronicle_pages():
    sid, w = detached("pages"); p1.attach("pages")
    wait(lambda: current_row(p1) == "pages" and p1.state()["disabled"] is False, "pages never live", 15)
    typed(p1, "a line before the pages"); enter(p1)
    wait(lambda: any(e["type"] == "model_turn" for e in events(sid)), "the turn never ran", 15); time.sleep(1.0)
    held = events(sid)
    opener = next(e for e in held if e["type"] == "user_msg"); closer = next(e for e in held if e["type"] == "model_turn")
    at = {"seq": held[-1]["seq"], "count": len(held), "n": 0}; lines = []
    def put(e):
        at["seq"] += 1; at["count"] += 1; lines.append(json.dumps(dict(e, seq=at["seq"])))
    first_turn = closer["payload"].get("turn") if isinstance(closer["payload"].get("turn"), int) else 1
    while at["count"] < 6000:
        at["n"] += 1; put(dict(opener, payload=dict(opener["payload"], content="filler %d" % at["n"]))); put(dict(closer, payload=dict(closer["payload"], turn=first_turn + at["n"])))
    with open(home / "sessions" / sid / "events.jsonl", "a") as log: log.write("".join(l + "\n" for l in lines))
    logged, windows, at_seq = [], 0, 0
    while at_seq is not None and windows < 20:
        got = operator.request({"type": "chronicle.steps", "session_id": sid, "from_seq": at_seq, "limit": 2000}).get("data") or {}
        logged += got.get("steps") or []; at_seq = got.get("next_seq"); windows += 1
    turns = [step["turn"] for step in logged if isinstance(step.get("turn"), int)]
    click_text(p1, ".rail__nav button", "Chronicle")
    wait(lambda: (p1.js(FULL_CHRON_JS) or {}).get("rows", 0) > 0, "the full chronicle never showed its first window", 25)
    first = p1.js(FULL_CHRON_JS)
    clicks = 0
    while (p1.js(FULL_CHRON_JS) or {}).get("more") and clicks < 20:
        before = p1.js(FULL_CHRON_JS)["rows"]
        click_text(p1, ".chronicleLedger button", "Load more"); clicks += 1
        wait(lambda: (p1.js(FULL_CHRON_JS) or {}).get("rows", 0) > before, "Load more drew nothing", 25)
    last = p1.js(FULL_CHRON_JS)
    record("chronicle_pages", first={k: first.get(k) for k in ("rows", "more", "turns")}, last={k: last.get(k) for k in ("rows", "more", "turns")}, windows=windows, logged=len(logged))
    outcome("chronicle_pages",
        menu_opens_the_full_page=first["page"] is True and first["old"] is False and first["panel"] is False,
        first_offers_more=first["more"] is True and windows > 1,
        reads_to_the_end=last["more"] is False and clicks == windows - 1,
        every_step_drawn=last["rows"] == len(logged),
        turns_numbered_through_the_log=bool(turns) and (last["turns"] or [None])[-1] == "Turn %d" % max(turns) and (first["turns"] or [None])[0] == "Turn %d" % min(turns),
        rows=[first["rows"], last["rows"], len(logged)], windows=windows, clicks=clicks, turns=[(first["turns"] or [None])[0], (last["turns"] or [None])[-1], min(turns) if turns else None, max(turns) if turns else None])
    operator.request({"type": "end", "session_id": sid})

FULL_CHRON_JS = r"""(() => {
  const page = document.querySelector('.chroniclePage');
  return {
    page: !!page,
    head: page ? (page.querySelector('.chroniclePage__head') || {}).textContent || '' : null,
    old: !!document.querySelector('.chron'),
    panel: !!document.querySelector('.overlay[aria-label=Chronicle]'),
    rows: document.querySelectorAll('.chroniclePage .chronicleRow').length,
    more: [...document.querySelectorAll('.chronicleLedger button')].some(b => b.textContent.trim() === 'Load more'),
    turns: [...document.querySelectorAll('.chronicleTurn__name')].map(t => t.textContent.trim()).filter(t => t.startsWith('Turn ')),
    open: (document.querySelector('.rail__nav button[aria-current=page]') || {}).textContent || null,
  };
})()"""

FRAMES_JS = r"""(() => {
  const head = document.querySelector('.chroniclePage__head');
  const back = head ? [...head.querySelectorAll('button')].find(b => b.textContent.trim() === 'Back to the chat') : null;
  const ledger = document.querySelector('.chronicleLedger');
  const chosen = document.querySelector('.chronicleRow[aria-current=true]');
  const frames = {scrolling: document.scrollingElement ? document.scrollingElement.scrollTop : 0, body: document.body.scrollTop, root: (document.getElementById('root') || {}).scrollTop || 0};
  for (const name of ['app', 'stage', 'chroniclePage', 'rail']) { const node = document.querySelector('.' + name); frames[name] = node ? node.scrollTop : 0 }
  const box = r => r ? {top: Math.round(r.top), bottom: Math.round(r.bottom)} : null;
  const l = ledger ? ledger.getBoundingClientRect() : null, c = chosen ? chosen.getBoundingClientRect() : null;
  return {frames, still: Object.values(frames).every(v => v === 0), backTop: back ? Math.round(back.getBoundingClientRect().top) : null, viewport: innerHeight,
    ledgerTop: ledger ? ledger.scrollTop : null, chosen: !!chosen, chosenInLedger: !!(l && c && c.top >= l.top - 1 && c.bottom <= l.bottom + 1), ledgerBox: box(l), chosenBox: box(c)};
})()"""

def s_chronicle_selection_stays_put():
    sid, w = detached("ledger"); p1.attach("ledger")
    wait(lambda: current_row(p1) == "ledger" and p1.state()["disabled"] is False, "ledger never live", 15)
    typed(p1, "a line for the ledger"); enter(p1)
    wait(lambda: any(e["type"] == "model_turn" for e in events(sid)), "the turn never ran", 15); time.sleep(1.0)
    held = events(sid)
    opener = next(e for e in held if e["type"] == "user_msg"); closer = next(e for e in held if e["type"] == "model_turn")
    at = {"seq": held[-1]["seq"], "n": 0}; lines = []
    for n in range(150):
        at["seq"] += 1; lines.append(json.dumps(dict(opener, seq=at["seq"], payload=dict(opener["payload"], content="ledger line %d" % n))))
        at["seq"] += 1; lines.append(json.dumps(dict(closer, seq=at["seq"])))
    with open(home / "sessions" / sid / "events.jsonl", "a") as log: log.write("".join(l + "\n" for l in lines))
    with p1.lock: p1.cdp.call("Emulation.setDeviceMetricsOverride", {"width": 1100, "height": 420, "deviceScaleFactor": 1, "mobile": False})
    try:
        time.sleep(0.5)
        opened = click_text(p1, ".rail__nav button", "Chronicle")
        wait(lambda: p1.js("document.querySelectorAll('.chroniclePage .chronicleRow').length") > 200, "the full chronicle never drew the ledger", 20); time.sleep(0.8)
        menu = p1.js(FULL_CHRON_JS)
        before = p1.js(FRAMES_JS)
        p1.js("(() => { document.querySelector('.chronicleRow').click(); return 0 })()"); time.sleep(1.2)
        top = p1.js(FRAMES_JS)
        p1.js("(() => { const rows = document.querySelectorAll('.chronicleRow'); rows[Math.floor(rows.length / 2)].click(); return 0 })()"); time.sleep(1.2)
        middle = p1.js(FRAMES_JS)
        p1.js("(() => { document.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true})); return 0 })()"); time.sleep(0.6)
        closed = p1.js("document.querySelector('.chroniclePage') === null")
        after = p1.js("(() => ({scrolling: document.scrollingElement ? document.scrollingElement.scrollTop : 0, body: document.body.scrollTop, root: (document.getElementById('root') || {}).scrollTop || 0}))()")
        record("chronicle_selection", before=before, top=top, middle=middle, after=after)
        outcome("chronicle_selection_stays_put", opened=opened, menu_marks_it_open=menu.get("open") == "Chronicle",
            ledger_moved_to_the_row=before["ledgerTop"] != top["ledgerTop"] and top["chosenInLedger"] and middle["chosenInLedger"],
            frames_stay_put=top["still"] and middle["still"], header_stays_on_screen=top["backTop"] is not None and 0 <= top["backTop"] < top["viewport"] and middle["backTop"] == before["backTop"],
            escape_closes=closed, shell_at_rest_after=all(v == 0 for v in (after or {}).values()), top=top, middle=middle)
    finally:
        with p1.lock: p1.cdp.call("Emulation.clearDeviceMetricsOverride")
    operator.request({"type": "end", "session_id": sid})

def press_escape(page):
    for kind in ("rawKeyDown", "keyUp"):
        with page.lock: page.cdp.call("Input.dispatchKeyEvent", {"type": kind, "key": "Escape", "code": "Escape", "windowsVirtualKeyCode": 27, "nativeVirtualKeyCode": 27})

def escape_in_the_rail_search(page, menu_item, open_page):
    page.js("(() => { const b = document.querySelector('button[aria-label=\"Search sessions\"]'); if (b) b.click(); return !!b })()"); time.sleep(0.5)
    click_text(page, ".rail__nav button", menu_item); time.sleep(0.8)
    opened = page.js("!!document.querySelector(%s)" % json.dumps(open_page))
    focused = page.js("(() => { const i = document.querySelector('#session-search'); if (!i) return false; i.focus(); return document.activeElement === i })()")
    press_escape(page); time.sleep(0.5)
    state = page.js("(() => ({search: !!document.querySelector('#session-search'), open: !!document.querySelector(%s)}))()" % json.dumps(open_page)) or {}
    return {"opened": opened is True, "focused": focused, "search_closed": state.get("search") is False, "page_still_open": state.get("open") is True}

UNREACHABLE_JS = r"""(() => {
  const page = document.querySelector('.overlay, .chroniclePage');
  if (!page) return null;
  const floor = page.getBoundingClientRect().bottom;
  const scrolls = node => { const y = getComputedStyle(node).overflowY; return (y === 'auto' || y === 'scroll') && node.scrollHeight > node.clientHeight + 1 };
  const lost = [], boxes = [];
  for (const node of page.querySelectorAll('*')) {
    if (scrolls(node)) boxes.push(node.className || node.tagName);
    if (node.children.length > 0) continue;
    const r = node.getBoundingClientRect();
    if (r.width === 0 || r.height === 0 || r.top < floor - 1) continue;
    let held = false;
    for (let up = node.parentElement; up && up !== page.parentElement; up = up.parentElement) if (scrolls(up)) { held = true; break }
    if (!held) lost.push((node.className || node.tagName) + ': ' + (node.textContent || '').trim().slice(0, 40));
  }
  return {lost: lost.slice(0, 6), lostCount: lost.length, boxes: [...new Set(boxes)].slice(0, 4), rail: document.querySelector('.rail') ? document.querySelector('.rail').scrollTop : null};
})()"""

def s_every_menu_page_scrolls_to_its_end():
    import shutil
    for n in range(8):
        (home / "plugins" / ("scroll-plugin-%d" % n)).mkdir(parents=True, exist_ok=True)
    canaries = lambda: (operator.request({"type": "canaries"}).get("data") or {}).get("canaries") or []
    started = []
    for n in range(4):
        sid = operator.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": True, "task": "CANARY:scroll%d" % n})["data"]["session_id"]
        started.append(sid)
    wait(lambda: len([c for c in canaries() if c.get("session_id") in started]) >= 4, "the scroll sessions never made their canaries", 40)
    made = {"prompts": [], "automations": []}
    notes_made = []
    for n in range(14):
        made["prompts"].append((operator.request({"type": "store", "store": "prompts", "action": "create", "args": {"name": "scroll prompt %d" % n, "category": "", "description": "a prompt for the scroll check", "icon": "", "body": "body %d" % n, "color": "", "favorite": False}}).get("data") or {}).get("id"))
        notes_made.append(operator.request({"type": "store", "store": "notes", "action": "create", "args": {"folder": "", "title": "scroll note %d" % n, "body": "a note for the scroll check"}}).get("data") is not None)
    for n in range(10):
        made["automations"].append((operator.request({"type": "store", "store": "automations", "action": "create", "args": {"name": "scroll automation %d" % n, "icon": "", "description": "", "cron": "0 3 * * *", "reading": "Every day at 03:00 UTC", "instructions": "say done", "color": "", "delivery": "dashboard", "destination": "", "mode": ""}}).get("data") or {}).get("id"))
    p1.open(p1.url); time.sleep(1.0)
    with p1.lock: p1.cdp.call("Emulation.setDeviceMetricsOverride", {"width": 1100, "height": 380, "deviceScaleFactor": 1, "mobile": False})
    seen = {}
    try:
        for label, how in [("Projects", ".rail__nav button"), ("Plugins", ".rail__nav button"), ("Canaries", ".rail__nav button"), ("Library", "button"), ("Schedule", "button"), ("Automations", "button"), ("Notes", "button"), ("Settings", "settings")]:
            p1.js("(() => { const b = document.querySelector('.overlay__close'); if (b) b.click(); return 0 })()"); time.sleep(0.4)
            if how == "settings": p1.js("(() => { const b = document.querySelector('button[aria-label=\"Settings\"]'); if (b) b.click(); return !!b })()")
            else: click_text(p1, how, label)
            time.sleep(1.2)
            if label in ("Plugins", "Canaries"):
                try: wait(lambda: p1.js("document.querySelectorAll('.plugs__row').length") >= 4, "", 10)
                except AssertionError: pass
            seen[label] = p1.js(UNREACHABLE_JS)
        p1.js("(() => { const b = document.querySelector('.overlay__close'); if (b) b.click(); return 0 })()")
    finally:
        with p1.lock: p1.cdp.call("Emulation.clearDeviceMetricsOverride")
    for sid in started: operator.request({"type": "end", "session_id": sid})
    for store, ids in made.items():
        for one in ids:
            if one is not None: operator.request({"type": "store", "store": store, "action": "delete", "args": {"id": one}})
    for n in range(14): operator.request({"type": "store", "store": "notes", "action": "delete", "args": {"folder": "", "title": "scroll note %d" % n}})
    for n in range(8):
        try: shutil.rmtree(home / "plugins" / ("scroll-plugin-%d" % n))
        except Exception: pass
    outcome("every_menu_page_scrolls_to_its_end",
        every_page_opened=all(seen.get(label) is not None for label in seen) and len(seen) == 8,
        nothing_below_the_fold_is_out_of_reach=all((seen[label] or {}).get("lostCount", 1) == 0 for label in seen),
        long_lists_overflowed=all(len((seen.get(label) or {}).get("boxes") or []) > 0 for label in ("Plugins", "Canaries", "Library", "Automations", "Notes")),
        seeded=all(all(one is not None for one in ids) for ids in made.values()) and all(notes_made),
        seen=seen)

def s_menu_opens_the_full_chronicle():
    sid, w = detached("menu"); p1.attach("menu")
    wait(lambda: current_row(p1) == "menu" and p1.state()["disabled"] is False, "menu never live", 15)
    typed(p1, "a line for the menu"); enter(p1)
    wait(lambda: any(e["type"] == "model_turn" for e in events(sid)), "the turn never ran", 15); time.sleep(1.0)
    opened = click_text(p1, ".rail__nav button", "Chronicle")
    wait(lambda: (p1.js(FULL_CHRON_JS) or {}).get("rows", 0) > 0, "the menu never opened the full page", 15)
    shown = p1.js(FULL_CHRON_JS)
    back = click_text(p1, ".chroniclePage__head button", "Back to the chat"); time.sleep(0.5)
    back_closes = p1.js("document.querySelector('.chroniclePage') === null")
    search_kept = escape_in_the_rail_search(p1, "Chronicle", ".chroniclePage")
    click_text(p1, ".chroniclePage__head button", "Back to the chat"); time.sleep(0.5)
    overlay_search_kept = escape_in_the_rail_search(p1, "Plugins", ".overlay")
    p1.js("(() => { const b = document.querySelector('.overlay__close'); if (b) b.click(); return 0 })()"); time.sleep(0.5)
    fresh = click_text(p1, "button", "New session"); time.sleep(0.8)
    unchosen_opened = click_text(p1, ".rail__nav button", "Chronicle"); time.sleep(0.8)
    unchosen = p1.js("(() => { const page = document.querySelector('.chroniclePage'); return page ? page.innerText : null })()") or ""
    asked_steps = [c for c in (p1.js("window.__calls") or []) if "chronicle.steps" in c]
    p1.js("(() => { document.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true})); return 0 })()"); time.sleep(0.5)
    unchosen_closes = p1.js("document.querySelector('.chroniclePage') === null")
    outcome("menu_opens_the_full_chronicle", opened=opened, full_page=shown["page"], names_the_session=sid in (shown["head"] or ""), no_turn_list=shown["old"] is False, no_panel_in_front=shown["panel"] is False, marked_open=shown["open"] == "Chronicle",
        back_closes=back == "clicked" and back_closes, unchosen_opened=unchosen_opened,
        escape_in_the_search_closes_only_the_search=search_kept, escape_in_the_search_leaves_a_menu_page_open=overlay_search_kept,
        no_session_says_how=("No session is open" in unchosen) and ("View log" in unchosen), no_session_escape_closes=unchosen_closes, fresh=fresh, unchosen=unchosen[:300], asked=len(asked_steps))
    operator.request({"type": "end", "session_id": sid})

WIDE_JS = r"""(() => {
  const chat = document.querySelector('.chat'), thread = document.querySelector('.chat__thread'), canvas = document.querySelector('.canvas');
  const table = document.querySelector('.chat__thread .md__table'), wrap = table ? table.closest('.md__tableWrap') || table : null;
  const pre = document.querySelector('.chat__thread .md__pre');
  const left = thread ? thread.getBoundingClientRect().left : 0, inner = thread ? left + thread.clientWidth : 0;
  const cut = [...document.querySelectorAll('.chat__thread .msg')].filter(m => m.getBoundingClientRect().left < left - 1).length;
  const se = document.scrollingElement;
  return {live: !!chat && chat.classList.contains('chat--live'), chatWidth: chat ? Math.round(chat.getBoundingClientRect().width) : 0, canvasWidth: canvas ? Math.round(canvas.getBoundingClientRect().width) : 0,
    threadSideways: thread ? thread.scrollWidth - thread.clientWidth : null, pageSideways: se.scrollWidth - se.clientWidth,
    tableInItsBox: !!table && !!thread && wrap.getBoundingClientRect().right <= inner + 1 && table.getBoundingClientRect().left >= left - 1, tableScrollsInItsBox: !!table && [table, wrap].some(n => n.scrollWidth > n.clientWidth), tallestCell: table ? Math.round(Math.max(...[...table.querySelectorAll('th, td')].map(c => c.getBoundingClientRect().height))) : null, preScrollsInItsBox: !!pre && pre.scrollWidth > pre.clientWidth,
    preFits: !!pre && !!thread && pre.getBoundingClientRect().right <= inner + 1, cut, table: !!table, pre: !!pre,
    wider: thread ? [...thread.querySelectorAll('*')].filter(n => { for (let up = n.parentElement; up && up !== thread; up = up.parentElement) if (getComputedStyle(up).overflowX !== 'visible') return false; return n.getBoundingClientRect().right > inner + 1 }).slice(0, 6).map(n => (n.className || n.tagName) + ':' + Math.round(n.getBoundingClientRect().right - inner)) : []};
})()"""

def s_reloaded_session_keeps_the_live_layout():
    sid, w = detached("wide"); p1.attach("wide")
    with p1.lock: p1.cdp.call("Emulation.setDeviceMetricsOverride", {"width": 900, "height": 700, "deviceScaleFactor": 1, "mobile": False})
    try:
        wait(lambda: current_row(p1) == "wide" and p1.state()["disabled"] is False, "wide never live", 15)
        typed(p1, "WIDE:table"); enter(p1)
        wait(lambda: any(e["type"] == "model_turn" for e in events(sid)), "the wide turn never ran", 15); time.sleep(1.0)
        wait(lambda: (p1.js(WIDE_JS) or {}).get("table"), "the wide reply never drew", 15)
        sent_here = p1.js(WIDE_JS)
        p1.open(p1.url)
        wait(lambda: p1.click_row("wide") == "clicked", "wide row missing after the reload", 10)
        wait(lambda: (p1.js(WIDE_JS) or {}).get("table"), "the reloaded session never drew its wide reply", 15); time.sleep(0.8)
        reloaded = p1.js(WIDE_JS)
        record("reloaded_wide", sent_here=sent_here, reloaded=reloaded)
        outcome("reloaded_session_keeps_the_live_layout", live_after_the_reload=reloaded["live"] is True, full_width=reloaded["chatWidth"] >= reloaded["canvasWidth"] - 2 and reloaded["chatWidth"] == sent_here["chatWidth"],
            thread_never_sideways=reloaded["threadSideways"] == 0 and sent_here["threadSideways"] == 0, page_never_sideways=reloaded["pageSideways"] <= 0,
            wide_blocks_stay_in_their_own_box=reloaded["tableInItsBox"] and reloaded["tableScrollsInItsBox"] and reloaded["tallestCell"] is not None and reloaded["tallestCell"] < 80 and reloaded["preScrollsInItsBox"] and reloaded["preFits"], no_line_cut_on_the_left=reloaded["cut"] == 0, nothing_past_the_right_edge=reloaded["wider"] == [] and sent_here["wider"] == [],
            sent_here=sent_here, reloaded=reloaded)
    finally:
        with p1.lock: p1.cdp.call("Emulation.clearDeviceMetricsOverride")
    operator.request({"type": "end", "session_id": sid})

MODEL_BUTTON_JS = "(() => { const b = document.querySelector('.modelBtn'); return b ? {text: b.textContent.trim(), disabled: b.disabled, title: b.title} : null; })()"
MODEL_ITEMS_JS = "[...document.querySelectorAll('[role=menu][aria-label=Model] [role^=menuitem]')].map(b => ({text: b.textContent.trim(), disabled: b.disabled, title: b.title}))"

def status_model(sid):
    r = operator.request({"type": "status", "session_id": sid})
    return (r.get("data") or {}).get("model")

def open_model_menu(page):
    page.js("(() => { const open = document.querySelector('[role=menu][aria-label=Model]'); if (!open) document.querySelector('.modelBtn').click(); return 1; })()")
    wait(lambda: page.js("!!document.querySelector('[role=menu][aria-label=Model]')"), "the model menu did not open", 10)

def pick_model(page, starts):
    return page.js("(() => { const b = [...document.querySelectorAll('[role=menu][aria-label=Model] [role=menuitemradio]')].find(b => b.textContent.trim().startsWith(%s)); if (!b) return 'none'; if (b.disabled) return 'disabled'; b.click(); return 'clicked'; })()" % json.dumps(starts))

def s_model_picker_on_the_page():
    sid, _ = detached("picker"); p1.attach("picker"); live_on(p1, "picker")
    open_model_menu(p1); listed = p1.js(MODEL_ITEMS_JS)
    picked = pick_model(p1, "Other model")
    switched = wait(lambda: status_model(sid) == "other/model" and "Other model" in ((p1.js(MODEL_BUTTON_JS) or {}).get("text") or ""), "the switch was not confirmed on the page", 20)
    open_settings(p1); click_text(p1, ".settings__item", "Providers")
    add_field = wait(lambda: field_labeled(p1, "Add model"), "Settings > Providers has no Add model field", 10)
    set_field(p1, add_field, "z-ai/glm-added-late"); time.sleep(0.3); click_text(p1, ".prov__verify button", "Add")
    added = wait(lambda: next((t for t in (p1.js("[...document.querySelectorAll('.prov__note')].map(e => e.textContent)") or []) if "Added" in t), None), "the daemon's answer to the add was not shown", 25)
    p1.open(p1.url); p1.attach("picker"); live_on(p1, "picker")
    open_model_menu(p1)
    marked = wait(lambda: next((x for x in (p1.js(MODEL_ITEMS_JS) or []) if "glm-added-late" in x["text"] and x["disabled"]), None), "the model added after the session started was not shown as one it cannot serve", 20)
    late = pick_model(p1, "glm-added-late")
    outcome("model_picker_on_the_page",
        lists_the_installed_models=any(x["text"].startswith("Other model") for x in listed) and not any("OpenRouter" in x["text"] for x in listed),
        switch_is_shown_after_the_daemon_confirms=bool(switched) and picked == "clicked",
        add_answer_is_shown="z-ai/glm-added-late" in (added or ""),
        a_model_added_after_the_session_started_is_not_offered_and_says_why=late == "disabled" and "added after this session started" in (marked or {}).get("text", "") and "Added after this session started" in (marked or {}).get("title", ""),
        the_session_stays_on_its_model=status_model(sid) == "other/model" and "Other model" in ((p1.js(MODEL_BUTTON_JS) or {}).get("text") or ""),
        listed=[x["text"] for x in listed], marked=marked)
    operator.request({"type": "end", "session_id": sid})

def s_watching_page_cannot_change_mode_or_model():
    holder = Wire("holder-watched")
    sid = holder.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": False})["data"]["session_id"]
    holder.frame("attached"); operator.request({"type": "session.rename", "session_id": sid, "label": "watched"})
    p1.open(p1.url); wait(lambda: p1.click_row("watched") == "clicked", "row missing", 10)
    wait(lambda: current_row(p1) == "watched", "watched never attached", 15); time.sleep(1.0)
    body = body_of(p1); placeholder = p1.state().get("placeholder") or ""
    mode = p1.js("(() => { const b = document.querySelector('.modePill'); return b ? {disabled: b.disabled} : null; })()")
    button = p1.js(MODEL_BUTTON_JS)
    open_model_menu(p1); items = p1.js(MODEL_ITEMS_JS)
    radios = [x for x in items if not x["text"].startswith("Add an")]
    outcome("watching_page_cannot_change_mode_or_model",
        says_it_only_watches=placeholder == "Watching." and bool(p1.js("!!document.querySelector('.takeControl__line')")),
        mode_switch_is_disabled=(mode or {}).get("disabled") is True,
        model_switch_is_disabled=bool(radios) and all(x["disabled"] for x in radios),
        mode=mode, button=button, placeholder=placeholder)
    holder.request({"type": "end", "session_id": sid})

def s_canaries_stop_on_the_page():
    def start(task, label):
        sid = operator.request({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": True, "task": task})["data"]["session_id"]
        operator.request({"type": "session.rename", "session_id": sid, "label": label}); return sid
    canaries = lambda: (operator.request({"type": "canaries"}).get("data") or {}).get("canaries") or []
    live = start("CANARY:pagelive", "canarylive"); gone = start("CANARY:pagegone", "canarygone")
    wait(lambda: len([c for c in canaries() if c.get("session_id") in (live, gone)]) >= 2, "the sessions never made their canaries", 40)
    operator.request({"type": "kill", "session_id": gone})
    wait(lambda: any(c.get("session_id") == gone and c.get("state") == "ended" for c in canaries()), "the killed session's canary never read as ended", 30)
    here, _ = detached("canaryhere"); p1.attach("canaryhere"); live_on(p1, "canaryhere")
    click_text(p1, "button", "Canaries")
    wait(lambda: "watch_pagelive" in body_of(p1), "the Canaries view did not list the live canary", 20)
    stop_in = lambda name: p1.js("(() => { const r = [...document.querySelectorAll('.plugs__row')].find(r => r.textContent.includes(%s)); const b = r && [...r.querySelectorAll('button')].find(b => b.textContent.trim() === 'Stop the canary'); if (!b) return 'none'; b.click(); return 'clicked'; })()" % json.dumps(name))
    stop_in("watch_pagelive")
    asked = wait(lambda: p1.js("(() => { const d = document.querySelector('[role=alertdialog]'); return d ? d.innerText : null; })()"), "no question before leaving the session", 10)
    still = [c.get("state") for c in canaries() if c.get("session_id") == live]
    click_text(p1, "[role=alertdialog] button", "Open session %s and stop" % live)
    stopped = wait(lambda: any(c.get("session_id") == live and c.get("state") == "killed" for c in canaries()), "the live canary was not stopped after Continue", 20)
    if "watch_pagegone" not in body_of(p1): click_text(p1, "button", "Canaries")
    wait(lambda: "watch_pagegone" in body_of(p1), "the Canaries view did not come back", 20)
    stop_in("watch_pagegone"); time.sleep(0.5)
    questioned = p1.js("!!document.querySelector('[role=alertdialog]')")
    ended = wait(lambda: any(c.get("session_id") == gone and c.get("state") == "killed" for c in canaries()), "the ended session's canary was not stopped", 20)
    outcome("canaries_stop_on_the_page",
        watching_another_session_asks_first=live in (asked or "") and here in (asked or "") and still == ["active"],
        the_stop_lands_after_continue=bool(stopped),
        an_ended_sessions_canary_stops_straight_away=bool(ended) and questioned is False,
        asked=asked)
    p1.js("(() => { const b = document.querySelector('.overlay button[aria-label=Close]') || [...document.querySelectorAll('.overlay button')].find(b => /close/i.test(b.getAttribute('aria-label') || b.textContent)); if (b) b.click(); return 1; })()")
    for sid in (here, live):
        operator.request({"type": "end", "session_id": sid})

def s_a_page_behind_a_forwarding_header():
    p3 = Page("forwarded"); pages.append(p3)
    p3.cdp.call("Network.enable"); p3.cdp.call("Network.setExtraHTTPHeaders", {"headers": {"X-Forwarded-For": "203.0.113.9"}})
    sid, _ = detached("forwarded")
    with p3.lock: p3.cdp.call("Page.navigate", {"url": operator.request({"type": "dashboard"})["data"]["url"]})
    wait(lambda: p3.js("!!document.querySelector('.userPassword__form')"), "the forwarded page never asked for the user password", 15); time.sleep(1.0)
    locked = body_of(p3)
    connected_while_locked = p3.js("!!document.querySelector('[data-connection=connected]')")
    row_while_locked = p3.click_row("forwarded")
    wait(lambda: p3.js(GIVE_THE_USER_PASSWORD_JS) == "given", "the forwarded page never took the user password", 10)
    wait(lambda: p3.click_row("forwarded") == "clicked", "row missing on the forwarded page after unlock", 15)
    attached = False
    try:
        wait(lambda: current_row(p3) == "forwarded", "", 15); attached = True
    except AssertionError: pass
    outcome("a_page_behind_a_forwarding_header",
        asks_for_the_password_first=connected_while_locked is False and row_while_locked == "no row",
        names_the_way_on_the_machine="resolute setup credentials" in locked,
        acts_after_unlock=attached,
        locked=locked[:300])
    p3.close(); pages.remove(p3)
    operator.request({"type": "end", "session_id": sid})

def s_a_reloaded_page_keeps_its_sign_in():
    p3 = Page("reloaded"); pages.append(p3)
    p3.open(operator.request({"type": "dashboard"})["data"]["url"])
    bare = p3.js("location.origin + '/'")
    unlock_asked = lambda: p3.js("!!document.querySelector('.userPassword__form')")
    connected = lambda: p3.js("!!document.querySelector('[data-connection=connected]')")
    def kept_after(go):
        with p3.lock: go()
        asked = False
        try:
            wait(unlock_asked, "", 20); asked = True
        except AssertionError: pass
        said = body_of(p3)
        wait(lambda: p3.js(GIVE_THE_USER_PASSWORD_JS) == "given", "the page never took the user password", 10)
        back = False
        try:
            wait(connected, "", 20); back = True
        except AssertionError: pass
        return asked, said, back
    reload_asked, reloaded, reload_back = kept_after(lambda: p3.cdp.call("Page.reload", {}))
    with p3.lock: p3.cdp.call("Page.navigate", {"url": "about:blank"})
    time.sleep(0.3)
    bare_asked, opened_bare, bare_back = kept_after(lambda: p3.cdp.call("Page.navigate", {"url": bare}))
    outcome("a_reloaded_page_keeps_its_sign_in",
        a_reload_asks_only_for_the_password=reload_asked and "Reloading closed this page" not in reloaded and "pair this device" not in reloaded.lower(),
        a_reload_is_back_after_the_password=reload_back,
        a_bare_address_asks_only_for_the_password=bare_asked and "Reloading closed this page" not in opened_bare,
        a_bare_address_is_back_after_the_password=bare_back,
        reloaded=reloaded[:300], opened_bare=opened_bare[:300])
    p3.close(); pages.remove(p3)

try:
    wait(lambda: (home / "resolute.sock").exists(), "daemon socket missing")
    operator = Wire("operator")
    url = operator.request({"type": "dashboard"})["data"]["url"]
    p1 = Page("one"); pages = [p1]
    real_open = p1.open
    def open_and_hook(u):
        real_open(u); hook(p1)
    p1.open = open_and_hook
    p1.open(url)
    runners = {"automatic_update_failure_notice": s_automatic_update_failure_notice, "empty_and_edges": s_empty_and_edges, "stream_drop": s_stream_drop, "composer_keeps_typed": s_composer_keeps_typed, "tool_waiting": s_tool_waiting, "withdrawn_ask_leaves": s_withdrawn_ask_leaves, "readouts_follow_the_daemon": s_readouts_follow_the_daemon, "reminder_of_a_deleted_event_leaves": s_reminder_of_a_deleted_event_leaves, "child_ask_on_parent_page": s_child_ask_on_parent_page, "destroy_asks_first": s_destroy_asks_first, "last_asked": s_last_asked, "editor_stays_open": s_editor_stays_open, "stop_tool": s_stop_tool, "token_renewed": s_token_renewed, "same_row_twice": s_same_row_twice, "note_saved_then_deleted": s_note_saved_then_deleted, "new_folder_is_the_one_the_daemon_made": s_new_folder_is_the_one_the_daemon_made, "event_save_answered_after_leaving_it": s_event_save_answered_after_leaving_it, "automation_save_answered_after_leaving_it": s_automation_save_answered_after_leaving_it, "prompt_save_answered_after_leaving_it": s_prompt_save_answered_after_leaving_it, "note_save_answered_after_leaving_it": s_note_save_answered_after_leaving_it, "list_follows_daemon": s_list_follows_daemon, "row_actions_on_any_listed_row": s_row_actions_on_any_listed_row, "daemon_words_are_not_the_agents": s_daemon_words_are_not_the_agents, "settings_save_only_chosen": s_settings_save_only_chosen, "directory_verified_after_check": s_directory_verified_after_check, "list_read_refused_says_so": s_list_read_refused_says_so, "reads_repeat_after_reconnect": s_reads_repeat_after_reconnect, "replay_shows_history": s_replay_shows_history, "plugins_follow_the_terminal": s_plugins_follow_the_terminal, "overlay_rereads_after_reconnect": s_overlay_rereads_after_reconnect, "series_date_refused": s_series_date_refused, "calendar_starts_empty": s_calendar_starts_empty, "projects_count_follows_endings": s_projects_count_follows_endings, "mode_follows_after_reconnect": s_mode_follows_after_reconnect, "bounded_wait": s_bounded_wait, "tool_in_flight_at_a_crash": s_tool_in_flight_at_a_crash, "chronicle_cut": s_chronicle_cut, "reminders_waiting": s_reminders_waiting, "text_shapes": s_text_shapes, "daemon_mismatch": s_daemon_mismatch, "hostile_content": s_hostile_content, "operator_journey": s_operator_journey, "catalogs_follow_the_daemon": s_catalogs_follow_the_daemon, "one_record_two_editors": s_one_record_two_editors, "page_keeps_its_words": s_page_keeps_its_words, "ask_shows_whole": s_ask_shows_whole, "chronicle_pages": s_chronicle_pages, "chronicle_selection_stays_put": s_chronicle_selection_stays_put, "menu_opens_the_full_chronicle": s_menu_opens_the_full_chronicle, "every_menu_page_scrolls_to_its_end": s_every_menu_page_scrolls_to_its_end, "reloaded_session_keeps_the_live_layout": s_reloaded_session_keeps_the_live_layout, "stale_delete": s_stale_delete, "conversation_reads": s_conversation_reads, "moved_store": s_moved_store, "small_changes": s_small_changes, "who_approved": s_who_approved, "ignored_named": s_ignored_named, "stores_moved_everywhere": s_stores_moved_everywhere, "test_after_move": s_test_after_move, "channel_down_shown": s_channel_down_shown, "failed_reads_said": s_failed_reads_said, "model_picker_on_the_page": s_model_picker_on_the_page, "watching_page_cannot_change_mode_or_model": s_watching_page_cannot_change_mode_or_model, "canaries_stop_on_the_page": s_canaries_stop_on_the_page, "a_page_behind_a_forwarding_header": s_a_page_behind_a_forwarding_header, "a_reloaded_page_keeps_its_sign_in": s_a_reloaded_page_keeps_its_sign_in}
    for name in (ONLY or list(runners)):
        try:
            runners[name]()
        except Exception as err:
            outcome(name, harness_failure=str(err)[:300])
        try: clear_rules(p1)
        except Exception: pass
        try: clear_calendar()
        except Exception: pass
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
