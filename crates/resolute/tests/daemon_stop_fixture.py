import http.server, json, os, pathlib, shutil, socket, subprocess, sys, tempfile, threading, time
BIN = sys.argv[1]
root = pathlib.Path(tempfile.mkdtemp(prefix="daemon-stop-", dir=os.environ.get("RESOLUTE_GATE_SCRATCH")))
home = root / "home"; project = root / "project"; home.mkdir(); project.mkdir()
child_asked = threading.Event(); release = threading.Event()

def wait(pred, what, seconds=30):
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
        texts = json.dumps(req.get("messages", []))
        if "HOLD CHILD" in texts and not any(m.get("role") == "tool" for m in req.get("messages", [])) and "spawn_1" not in texts:
            child_asked.set(); release.wait(90)
            message = {"role": "assistant", "content": "child done"}
        elif "spawn_1" in texts:
            message = {"role": "assistant", "content": "parent done"}
        else:
            message = {"role": "assistant", "tool_calls": [{"id": "spawn_1", "type": "function", "function": {"name": "Spawn", "arguments": json.dumps({"goal": "HOLD CHILD", "wait": False, "canary": {"expected_sec": 60}})}}]}
        finish = "tool_calls" if "tool_calls" in message else "stop"
        if req.get("stream"):
            delta = dict(message)
            if "tool_calls" in delta:
                delta["tool_calls"] = [dict(c, index=i) for i, c in enumerate(delta["tool_calls"])]
            body = ("data: " + json.dumps({"choices": [{"index": 0, "delta": delta}]}) + "\n\ndata: " + json.dumps({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]}) + "\n\ndata: [DONE]\n\n").encode()
            try:
                self.send_response(200); self.send_header("Content-Type", "text/event-stream"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError): pass
        else:
            self.answer({"choices": [{"message": message, "finish_reason": finish}], "usage": {"prompt_tokens": 1, "completion_tokens": 1}})

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider); threading.Thread(target=server.serve_forever, daemon=True).start()
(home / "config.toml").write_text('[daemon]\nshutdown_grace_secs=1\n[model]\nbackend="custom"\nid="test/model"\nbase_url="http://127.0.0.1:%d/v1"\napi_key="test-key-unique-token"\n[[grants]]\ntool="Spawn"\nscope="neutral:**"\n' % server.server_port)
env = dict(os.environ, RESOLUTE_HOME=str(home))
out = open(root / "daemon-output.log", "w")
daemon = subprocess.Popen([BIN, "daemon", "start"], cwd=project, env=env, stdin=subprocess.DEVNULL, stdout=out, stderr=out)
result = {}
try:
    wait(lambda: (home / "resolute.sock").exists(), "no socket")
    sock = socket.socket(socket.AF_UNIX); sock.connect(str(home / "resolute.sock")); f = sock.makefile()
    def ask(m):
        sock.sendall((json.dumps(m) + "\n").encode())
        while True:
            r = json.loads(f.readline())
            if r.get("type") in ("reply", "error"): return r
    parent = ask({"type": "session.start", "project_path": str(project), "model": "test/model", "detach": True})["data"]["session_id"]
    sock.sendall((json.dumps({"type": "session.attach", "session_id": parent, "view": "rendered", "cols": 80, "rows": 24}) + "\n").encode()); time.sleep(1.0)
    sock.sendall((json.dumps({"type": "input", "session_id": parent, "text": "go"}) + "\n").encode())
    result["child_asked"] = child_asked.wait(60)
    time.sleep(1.0)
    stopped = subprocess.run([BIN, "daemon", "stop"], cwd=project, env=env, capture_output=True, text=True, timeout=120)
    result["stop_code"] = stopped.returncode
    try: daemon.wait(timeout=60)
    except subprocess.TimeoutExpired: pass
    release.set()
    inbox = home / "sessions" / parent / "subagent_inbox"
    files = sorted(inbox.glob("*.json")) if inbox.exists() else []
    result["inbox_files"] = len(files)
    said = [json.loads(p.read_text()) for p in files]
    result["said"] = json.dumps(said)[:600]
    text = json.dumps(said)
    result["reports_the_child_stopped"] = any(entry.get("success") is False and (entry.get("subagent_result") or {}).get("failure_reason") == "killed" for entry in said)
except Exception as err:
    result["harness_failure"] = str(err)[:300]
finally:
    release.set()
    print(json.dumps(result, indent=1)); print("root", root)
    if daemon.poll() is None:
        daemon.kill()
    server.shutdown(); out.close()
    if not os.environ.get("KEEP"): shutil.rmtree(root, ignore_errors=True)
