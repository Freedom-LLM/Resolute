import json, os, re, signal, subprocess, sys, time, urllib.parse, urllib.request

BROWSER_HALF = "the page in a real browser"
NOT_OURS = 4
LISTENING = re.compile(r"DevTools listening on (ws://127\.0\.0\.1:(\d+)(/devtools/browser/[^\s]+))")


def candidates():
    named = os.environ.get("RESOLUTE_BROWSER")
    if named:
        return [named]
    return [c for c in ["/snap/bin/chromium", "/usr/bin/chromium", "/usr/bin/chromium-browser"] if os.path.exists(c)]


def stand_down(tried, said):
    home = os.path.expanduser("~")
    if any("/snap/" in attempt for attempt in tried) or "snap" in said:
        hint = "Chromium on this host is a snap, and the snap refuses to set up its namespace for an account whose home is not under /home. Run this drive from such an account, or set RESOLUTE_BROWSER to a Chromium that is not a snap."
    else:
        hint = "No Chromium here started and showed a page. Read what it said above, or set RESOLUTE_BROWSER to a Chromium that runs from this account."
    print(json.dumps({"stood_down": {"half": BROWSER_HALF, "tried": tried, "said": said[-1200:], "home": home, "hint": hint}}))
    sys.stdout.flush()
    sys.exit(3)


def close(proc):
    try:
        os.killpg(proc.pid, signal.SIGTERM)
    except (ProcessLookupError, PermissionError):
        return
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass


def refuse(why):
    print(json.dumps({"browser_refused": why}))
    sys.stdout.flush()
    sys.exit(NOT_OURS)


def answer(port, path):
    with urllib.request.urlopen(f"http://127.0.0.1:{port}{path}", timeout=20) as r:
        return json.loads(r.read().decode())


def announced(log_path, offset, proc):
    for _ in range(90):
        try:
            with open(log_path, "rb") as log:
                log.seek(offset)
                said = log.read().decode(errors="replace")
        except OSError:
            said = ""
        found = LISTENING.search(said)
        if found:
            return int(found.group(2)), found.group(3)
        if proc.poll() is not None:
            return None
        time.sleep(0.5)
    return None


def ours(port, browser_path):
    try:
        said = answer(port, "/json/version")
    except Exception:
        return False
    return urllib.parse.urlparse(str(said.get("webSocketDebuggerUrl", ""))).path == browser_path


def page_of(port):
    for _ in range(60):
        try:
            page = next((t for t in answer(port, "/json") if t.get("type") == "page"), None)
        except Exception:
            page = None
        if page is not None:
            return page
        time.sleep(0.5)
    return None


def launch(profile, log_path):
    found = candidates()
    if not found:
        stand_down(["no Chromium at /snap/bin/chromium, /usr/bin/chromium or /usr/bin/chromium-browser"], "no browser binary was found")
    tried = []
    for binary in found:
        cmd = [binary, "--headless", "--disable-gpu", "--no-sandbox", "--disable-dev-shm-usage", "--window-size=1440,1200", "--remote-debugging-port=0", "--user-data-dir=%s" % profile, "about:blank"]
        tried.append(" ".join(cmd))
        offset = os.path.getsize(log_path) if os.path.exists(log_path) else 0
        log = open(log_path, "a")
        proc = subprocess.Popen(cmd, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        held = announced(log_path, offset, proc)
        if held is not None:
            port, browser_path = held
            if not ours(port, browser_path):
                close(proc)
                refuse(f"the browser this fixture started said it listens on port {port} as {browser_path}, and what answers there is not that browser, so nothing here drives it")
            page = page_of(port)
            if page is not None:
                return proc, page, port
        close(proc)
        log.close()
    said = open(log_path).read() if os.path.exists(log_path) else ""
    stand_down(tried, said)
