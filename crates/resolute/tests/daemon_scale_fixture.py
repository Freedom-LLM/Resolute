import hashlib, http.server, json, os, pathlib, shutil, socket, sqlite3, statistics, subprocess, sys, tempfile, threading, time
BIN = sys.argv[1]
ONLY = sys.argv[2].split(",") if len(sys.argv) > 2 else None
SCALE = float(os.environ.get("SCALE", "1"))
TREE = pathlib.Path(__file__).resolve().parents[3]
root = pathlib.Path(tempfile.mkdtemp(prefix="daemon-scale-", dir=os.environ.get("RESOLUTE_GATE_SCRATCH")))
home = root / "home"; project = root / "project"; home.mkdir(); project.mkdir()

def n(count):
    return max(1, int(count * SCALE))

def wait(pred, what, seconds=15):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        v = pred()
        if v: return v
        time.sleep(0.02)
    raise AssertionError(what)

class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        body = json.dumps({"data": [{"id": "test/model"}]}).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def do_POST(self):
        self.rfile.read(int(self.headers["Content-Length"]))
        body = json.dumps({"choices": [{"message": {"role": "assistant", "content": "done"}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 1, "completion_tokens": 1}}).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider); threading.Thread(target=server.serve_forever, daemon=True).start()
(home / "config.toml").write_text('[dashboard]\nenabled=true\n[daemon]\nshutdown_grace_secs=1\n[model]\nbackend="custom"\nid="test/model"\nbase_url="http://127.0.0.1:%d/v1"\napi_key="test-key-unique-token"\n' % server.server_port)
out = open(root / "daemon-output.log", "w")
daemon = None
def start_daemon():
    global daemon
    t0 = time.monotonic()
    daemon = subprocess.Popen([BIN, "daemon", "start"], cwd=project, env=dict(os.environ, RESOLUTE_HOME=str(home)), stdin=subprocess.DEVNULL, stdout=out, stderr=out)
    wait(lambda: (home / "resolute.sock").exists(), "no socket", 120)
    w = Wire()
    w.request({"type": "version"})
    return w, round(time.monotonic() - t0, 3)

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
    def request(self, m, seconds=300):
        at = len(self.frames); self.send(m)
        return wait(lambda: next((f for f in self.frames[at:] if f.get("type") in ["reply", "error"]), None), "no answer to " + m["type"], seconds)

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
    shipped = TREE / "crates/resolute/assets/modes/deep-reasoning"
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

results = {}

def median_call(op, m, reps=3):
    took = []; answer = None
    for _ in range(reps):
        t0 = time.monotonic(); answer = op.request(m); took.append(time.monotonic() - t0)
    return statistics.median(took), answer

def rows_of(answer):
    return sorted(json.dumps(row, sort_keys=True) for row in (answer.get("data") or {}).get("sessions") or [])

def s_list_cache(op):
    out = {}
    for name, m in (("list_all", {"type": "list", "all": True}), ("projects", {"type": "projects"})):
        restart()
        op = OP[0]
        t0 = time.monotonic(); op.request(m); cold = time.monotonic() - t0
        warm, _ = median_call(op, m)
        out[name] = dict(cold_secs=round(cold, 3), warm_secs=round(warm, 3), ratio=round(warm / cold, 3))
    op = OP[0]
    m = {"type": "list", "all": True}
    before = {r["session_id"]: r for r in (op.request(m).get("data") or {}).get("sessions") or []}
    target = "s_" + hashlib.md5(b"scale%d" % 7).hexdigest()
    gone = "s_" + hashlib.md5(b"scale%d" % 8).hexdigest()
    fresh = "s_" + hashlib.md5(b"scale-new").hexdigest()
    log = home / "sessions" / target / "events.jsonl"
    lines = log.read_text().splitlines()
    last = json.loads(lines[-1])["seq"]
    more = turn(target, last + 1, NOW + 5, "appended after the first read") + closing(target, last + 8, NOW + 5)
    with open(log, "a") as f:
        for e in more: f.write(json.dumps(e) + "\n")
    shutil.rmtree(home / "sessions" / gone)
    write_session(fresh, opening(fresh, NOW + 9, projects[9]) + turn(fresh, 3, NOW + 9, "new") + closing(fresh, 10, NOW + 9))
    after = {r["session_id"]: r for r in (op.request(m).get("data") or {}).get("sessions") or []}
    out["appended_turns_seen"] = after.get(target, {}).get("turns") == before.get(target, {}).get("turns", -9) + 2
    out["appended_activity_seen"] = after.get(target, {}).get("last_activity") == iso(NOW + 5)
    out["removed_gone"] = gone in before and gone not in after
    out["added_seen"] = fresh in after and fresh not in before
    warm_rows = rows_of(op.request(m))
    restart()
    out["warm_equals_a_fresh_read"] = warm_rows == rows_of(OP[0].request(m))
    out["sessions_listed"] = len(warm_rows)
    results["list_cache"] = out

def s_tail(op):
    big = results["seed"]["big"]
    m = {"type": "session.events", "session_id": big}
    restart()
    op = OP[0]
    t0 = time.monotonic(); op.request(m); cold = time.monotonic() - t0
    warm, kept = median_call(op, m)
    log = home / "sessions" / big / "events.jsonl"
    last = json.loads(log.read_text().splitlines()[-1])["seq"]
    with open(log, "a") as f:
        for e in turn(big, last + 1, NOW + 7, "asked after the first read") + closing(big, last + 8, NOW + 7): f.write(json.dumps(e) + "\n")
    grown = op.request(m).get("data") or {}
    restart()
    again = OP[0].request(m).get("data") or {}
    texts = [e.get("payload", {}).get("content") for e in grown.get("events") or []]
    results["tail"] = dict(cold_secs=round(cold, 3), warm_secs=round(warm, 3), ratio=round(warm / cold, 3), events=len((kept.get("data") or {}).get("events") or []), older=(kept.get("data") or {}).get("older"), appended_seen="asked after the first read" in texts, older_grew=grown.get("older", 0) > (kept.get("data") or {}).get("older", 0), equals_a_fresh_read=json.dumps(grown, sort_keys=True) == json.dumps(again, sort_keys=True))

def s_growing(op):
    big = results["seed"]["big"]
    m = {"type": "list", "all": True}
    restart()
    op = OP[0]
    t0 = time.monotonic(); op.request(m); cold = time.monotonic() - t0
    log = home / "sessions" / big / "events.jsonl"
    took = []
    for k in range(6):
        last = json.loads(log.read_text().splitlines()[-1])["seq"]
        with open(log, "a") as f:
            for e in turn(big, last + 1, NOW + 100 + k, "grown %d" % k) + closing(big, last + 8, NOW + 100 + k): f.write(json.dumps(e) + "\n")
        t0 = time.monotonic(); answer = op.request(m); took.append(time.monotonic() - t0)
    grown_rows = rows_of(answer)
    grown = statistics.median(took[2:])
    restart()
    results["growing"] = dict(cold_secs=round(cold, 3), grown_secs=round(grown, 3), ratio=round(grown / cold, 3), took=[round(t, 3) for t in took], equals_a_fresh_read=grown_rows == rows_of(OP[0].request(m)), sessions_listed=len(grown_rows))

def restart():
    if daemon is not None and daemon.poll() is None:
        daemon.terminate(); daemon.wait(timeout=30)
    time.sleep(0.5)
    OP[0], _ = start_daemon()

OP = [None]
runners = {"list_cache": s_list_cache, "tail": s_tail, "growing": s_growing}
try:
    OP[0], _ = start_daemon()
    results["seed"] = seed(OP[0])
    for name in (ONLY or list(runners)):
        try: runners[name](OP[0])
        except Exception as err: results[name] = dict(harness_failure=str(err)[:400])
except Exception as err:
    results["harness_failure"] = str(err)[:400]
finally:
    print(json.dumps(results, indent=1)); print("root", root)
    if daemon is not None and daemon.poll() is None:
        daemon.terminate()
        try: daemon.wait(timeout=15)
        except subprocess.TimeoutExpired: daemon.kill()
    server.shutdown(); out.close()
    if not os.environ.get("KEEP"): shutil.rmtree(root, ignore_errors=True)
