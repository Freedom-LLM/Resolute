import argparse
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import signal
import socket
import subprocess
import tempfile
import threading


MODEL_ARGV = ('run', '--no-setup', '--max-turns', '1', '--timeout', '15', 'Respond to this failure probe')
OUTSTANDING = [
    ('unreadable-store-with-readable-config', ('plugins', 'status'), ('exit',), 'Denied plugin access is said and still exits zero'),
    ('backend-503-json-True-without-fallback', ('--json', *MODEL_ARGV), ('store',), 'JSON HTTP 503 leaves detached metadata without a failed session_end'),
    ('backend-unreachable-json-True-without-fallback', ('--json', *MODEL_ARGV), ('store',), 'Unreachable backend leaves detached metadata without a failed session_end'),
]


def ratchet(rows, outstanding=OUTSTANDING):
    known = {(condition, argv): (frozenset(legs), reason) for condition, argv, legs, reason in outstanding}
    if len(known) != len(outstanding) or any(not reason.strip() or not legs or len(set(legs)) != len(legs) or not set(legs) <= {'screen', 'exit', 'store'} for _, _, legs, reason in outstanding):
        raise RuntimeError('outstanding cells must be unique and name distinct screen, exit or store legs with a nonempty reason')
    measured = {}
    for row in rows:
        key = (row['case'], tuple(row['args']))
        if key in measured:
            raise RuntimeError(f'duplicate measured cell {key}; preserve one observation per induced condition and argv')
        measured[key] = failed_legs(row) if row.get('induced', True) and not row.get('timeout', False) else frozenset()
    failed = {key: legs for key, legs in measured.items() if legs}
    problems = [f'NEW measurement failure {row["case"]} argv={json.dumps(row["args"])}; restore the failure induction or resolve the timeout' for row in rows if row.get('timeout', False) or not row['ok'] and not row.get('induced', True)]
    new = stale = retained = 0
    for condition, argv in sorted(failed.keys() | known.keys()):
        key = (condition, argv)
        actual = failed.get(key, frozenset())
        expected, reason = known.get(key, (frozenset(), ''))
        added, removed = actual - expected, expected - actual
        if added:
            new += 1
            problems.append(f'NEW {condition} argv={json.dumps(argv)} legs={json.dumps(sorted(added))}; correct the new invariant disagreement')
        if removed:
            stale += 1
            problems.append(f'STALE {condition} argv={json.dumps(argv)} legs={json.dumps(sorted(removed))}; remove resolved legs or restore missing measurement coverage')
        if actual & expected:
            retained += 1
            print(f'OUTSTANDING {condition} argv={json.dumps(argv)} legs={json.dumps(sorted(actual & expected))}; reason={reason}', flush=True)
    for problem in problems:
        print(problem, flush=True)
    print(f'RATCHET cells={len(rows)} outstanding={retained} new={new} stale={stale}', flush=True)
    return problems


def failed_legs(row):
    return frozenset(leg for leg, failed in (
        ('screen', not row['screen_failed']),
        ('exit', row['exit'] <= 0),
        ('store', row['store_ok'] is False),
    ) if failed)


def screen_failed(text):
    clean = re.sub(r'\x1b\[[0-9;]*[A-Za-z]', '', text).lower()
    clean = re.sub(r'/[^\s`"\']+', '<path>', clean)
    return bool(re.search(r'\berror\b|\bfailed\b|\bcannot\b|\bcould not\b|permission denied|not found|no such|does not exist|\bno (?:agent|model|team|memory|project|skill|session)\b|\bunknown\b|\binvalid\b|\brefused\b|unavailable|daemon not running|\busage:|is not (?:a|an) ', clean))


EVIDENCE_PREFIX = 'resolute-failure-conformance-'
EVIDENCE_ROOTS_KEPT = 1


def older_evidence_roots():
    found = [p for p in Path(tempfile.gettempdir()).glob(EVIDENCE_PREFIX + '*') if p.is_dir()]
    found.sort(key=lambda p: p.stat().st_mtime, reverse=True)
    return found[EVIDENCE_ROOTS_KEPT:]


class Harness:
    def __init__(self, binary, surface, selected=None, command=None):
        self.binary = str(binary.resolve())
        self.surface = surface
        self.selected = selected
        self.command = command
        for stale in older_evidence_roots():
            shutil.rmtree(stale, ignore_errors=True)
            print('KEPT_STALE_EVIDENCE_THIS_ACCOUNT_CANNOT_REMOVE' if stale.exists() else 'REMOVED_STALE_EVIDENCE', stale, flush=True)
        self.root = Path(tempfile.mkdtemp(prefix=EVIDENCE_PREFIX))
        self.root.chmod(0o755)
        executable = self.root / 'resolute'
        shutil.copy2(binary, executable)
        executable.chmod(0o755)
        self.binary = str(executable)
        self.rows = []
        self.servers = []
        self.refused_sockets = []
        self.homes = []
        self.project = self.root / 'project'
        self.project.mkdir(mode=0o777)
        self.project.chmod(0o777)
        print('BINARY_SHA256', hashlib.sha256(binary.read_bytes()).hexdigest(), flush=True)
        print('SURFACE', json.dumps(surface, sort_keys=True), flush=True)
        print('EVIDENCE_ROOT', self.root, flush=True)
        (self.root / 'surface.json').write_text(json.dumps(surface))

    def home(self, name):
        home = self.root / name
        home.mkdir(mode=0o777)
        home.chmod(0o777)
        self.homes.append(home)
        return home

    def execute(self, args, home, timeout=8, trace=False):
        command = [self.binary, *args]
        tracefile = home.parent / (home.name + '.strace')
        if trace:
            tracer = shutil.which('strace')
            if not tracer:
                raise RuntimeError('strace is required to prove the command accessed the unreadable store; install it and rerun')
            command = [tracer, '-f', '-qq', '-e', 'trace=%file', '-s', '512', '-o', str(tracefile), '--', *command]
        env = dict(os.environ)
        for key in list(env):
            if any(word in key for word in ('API_KEY', 'AUTH_TOKEN', 'ACCESS_TOKEN')):
                env.pop(key)
        env.update(RESOLUTE_HOME=str(home), NO_COLOR='1', TERM='dumb', RUST_BACKTRACE='0')
        print('$ ' + shlex.join(['env', f'RESOLUTE_HOME={home}', 'NO_COLOR=1', 'TERM=dumb', *command]), flush=True)
        process = subprocess.Popen(command, cwd=self.project, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, start_new_session=True)
        timed_out = False
        try:
            stdout, stderr = process.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            timed_out = True
            os.killpg(process.pid, signal.SIGKILL)
            stdout, stderr = process.communicate(timeout=3)
        finally:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        print('STDOUT\n' + stdout + 'STDERR\n' + stderr, flush=True)
        print(f'EXIT {process.returncode} TIMEOUT {timed_out}', flush=True)
        denied = []
        if trace:
            denied = [line for line in tracefile.read_text().splitlines() if 'EACCES' in line and str(home) in line]
            print('STORE_DENIAL_SYSCALLS\n' + '\n'.join(denied), flush=True)
        return {'args': args, 'exit': process.returncode, 'stdout': stdout, 'stderr': stderr, 'timeout': timed_out, 'denied_syscalls': denied}

    def record(self, label, result, store, store_ok=None, induced=True):
        screen = screen_failed(result['stdout'] + result['stderr'])
        ok = induced and screen and result['exit'] > 0 and not result['timeout'] and store_ok is not False
        row = dict(result, case=label, screen_failed=screen, store=store, store_ok=store_ok, induced=induced, ok=ok)
        self.rows.append(row)
        verdict = ('PASS_TRIPLE ' if store_ok is True else 'PASS_SCREEN_EXIT ') if ok else 'FAIL '
        print(verdict + label + ' ' + json.dumps({k: row[k] for k in ('args', 'exit', 'screen_failed', 'store', 'store_ok', 'induced', 'timeout')}, sort_keys=True), flush=True)
        if not ok:
            print('REPAIR make the command report the induced failure, exit nonzero and preserve failed state wherever a session exists', flush=True)

    def record_read(self, label, result):
        if result['denied_syscalls']:
            self.record(label, result, 'UNAVAILABLE: syscall evidence proves store access failed; no stored failure can be asserted in an inaccessible store')
        else:
            row = dict(result, case=label, ok=True, induced=False, screen_failed=screen_failed(result['stdout'] + result['stderr']), store='NOT_APPLICABLE: command did not access a denied path; this is coverage evidence, not a demonstrated store failure', store_ok=None)
            self.rows.append(row)
            print('NOT_INDUCED ' + label + ' ' + json.dumps({'args': result['args'], 'exit': result['exit'], 'store': row['store']}), flush=True)

    def preflight(self):
        home = self.home('preflight')
        missing = str(home / 'missing-config.toml')
        cases = [[command] for command in self.surface['commands']]
        cases += [[verb, sub] for verb, subs in self.surface['subcommands'] for sub in subs]
        for args in cases:
            if self.command and args != [self.command]:
                continue
            result = self.execute(['--config', missing, *args], home)
            self.record('missing-config', result, 'NOT_APPLICABLE: rejected before session creation; no command failure journal is declared')

    def reads(self):
        control = self.home('permission-control')
        control.chmod(0)
        try:
            try:
                os.listdir(control)
            except PermissionError as error:
                print(f'PASS permission control: listdir({control}) returned {error}', flush=True)
            else:
                raise RuntimeError('permission denial cannot be induced under this identity; run as an ordinary user or in a container with --cap-drop=ALL')
        finally:
            control.chmod(0o777)
        cases = {('sessions',), ('scoreboard',), ('list',), ('log', '__missing_resource__')}
        for verb, subs in self.surface['subcommands']:
            for sub in subs:
                if sub in ('list', 'show', 'status', 'summary', 'runs', 'messages', 'memory', 'get', 'inspect', 'info'):
                    args = (verb, sub)
                    if sub in ('get', 'inspect', 'info', 'messages', 'memory', 'runs') or sub == 'show' and verb not in ('config', 'scoreboard') or sub == 'status' and verb == 'agent':
                        args += ('__missing_resource__',)
                    cases.add(args)
        for index, args in enumerate(sorted(cases)):
            home = self.home(f'unreadable-{index}')
            home.chmod(0)
            try:
                result = self.execute(list(args), home, trace=True)
            finally:
                home.chmod(0o777)
            self.record_read('unreadable-data-root', result)
        for index, args in enumerate(sorted(cases)):
            home = self.home(f'unreadable-stores-{index}')
            (home / 'config.toml').write_text('[model]\nbackend = "custom"\nid = "test/model"\nbase_url = "http://127.0.0.1:1/v1"\napi_key = "synthetic-test-key"\n')
            (home / 'config.toml').chmod(0o644)
            stores = []
            for name in ('sessions', 'memory', 'agents', 'teams', 'tasks', 'projects', 'prompts', 'notes', 'automations', 'models', 'skills', 'plugins', 'modes'):
                store = home / name
                store.mkdir()
                store.chmod(0)
                stores.append(store)
            try:
                result = self.execute(list(args), home, trace=True)
            finally:
                for store in stores:
                    store.chmod(0o777)
            self.record_read('unreadable-store-with-readable-config', result)

    def backend(self, status):
        requests = []
        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_POST(self):
                body = self.rfile.read(int(self.headers.get('Content-Length', '0')))
                requests.append({'method': 'POST', 'path': self.path, 'body': body.decode(errors='replace'), 'response_status': status})
                data = json.dumps({'error': {'message': 'synthetic backend rejection', 'code': 'failure_probe'}}).encode()
                self.send_response(status)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                requests.append({'method': 'GET', 'path': self.path, 'response_status': 200})
                data = b'{"data":[{"id":"test/model","context_length":32768}]}'
                self.send_response(200)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                self.wfile.write(data)
        server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.servers.append((server, thread))
        return server.server_port, requests

    def model(self):
        for status, structured in ((400, False), (400, True), (401, True), (503, True), (0, True)):
            if status:
                port, requests = self.backend(status)
            else:
                refused = socket.socket()
                refused.bind(('127.0.0.1', 0))
                self.refused_sockets.append(refused)
                port, requests = refused.getsockname()[1], []
            home = self.home(f'model-{status}-{structured}')
            config = f'model_max_retries = 0\n[model]\nbackend = "custom"\nid = "test/model"\nbase_url = "http://127.0.0.1:{port}/v1"\napi_key = "synthetic-test-key"\n'
            (home / 'config.toml').write_text(config)
            (home / 'config.toml').chmod(0o644)
            print('CONFIG\n' + config, flush=True)
            args = ['run', '--no-setup', '--max-turns', '1', '--timeout', '15', 'Respond to this failure probe']
            if structured:
                args.insert(0, '--json')
            result = self.execute(args, home, timeout=25)
            print('BACKEND_REQUESTS ' + json.dumps(requests, sort_keys=True), flush=True)
            records = []
            states = []
            events = []
            sessions = home / 'sessions'
            if sessions.exists():
                for file in sorted(sessions.rglob('*')):
                    if file.is_file() and file.suffix in ('.json', '.jsonl'):
                        text = file.read_text()
                        records.append({'file': str(file.relative_to(home)), 'raw': text})
                        print('STORE_FILE ' + str(file) + '\n' + text, flush=True)
                        if file.name == 'meta.json':
                            states.append(json.loads(text).get('state'))
                        if file.suffix == '.jsonl':
                            events.extend(json.loads(line) for line in text.splitlines() if line.strip())
            ends = [e.get('payload', {}).get('final_state') for e in events if e.get('type', e.get('event_type')) == 'session_end']
            store_ok = bool(states) and all(state == 'failed' for state in states) and bool(ends) and all(state == 'failed' for state in ends)
            induced = any(r['method'] == 'POST' and r['response_status'] == status for r in requests)
            if not status:
                induced = 'connection refused' in (result['stdout'] + result['stderr']).lower() or bool(states)
                print(f'BACKEND_CONTROL bound but not listening at 127.0.0.1:{port}; TCP connection cannot be accepted', flush=True)
            self.record(f'backend-{status or "unreachable"}-json-{structured}-without-fallback', result, {'meta_states': states, 'event_final_states': ends, 'files': [r['file'] for r in records]}, store_ok, induced)

    def run(self):
        try:
            for name, fn in [('preflight', self.preflight), ('reads', self.reads), ('model', self.model)]:
                if not self.selected or self.selected == name:
                    fn()
        finally:
            for server, thread in self.servers:
                server.shutdown()
                server.server_close()
                thread.join(timeout=2)
            for refused in self.refused_sockets:
                refused.close()
            for home in self.homes:
                self.execute(['daemon', 'stop'], home, timeout=60)
        failed = sum(not row['ok'] for row in self.rows)
        (self.root / 'results.json').write_text(json.dumps(self.rows, indent=2))
        not_induced = sum(not row['induced'] for row in self.rows)
        problems = ratchet(self.rows)
        outcome = int(bool(problems) or not self.rows)
        if outcome == 0:
            shutil.rmtree(self.root, ignore_errors=True)
            print(f'SUMMARY cases={len(self.rows)} failed={failed} not_induced={not_induced} removed={self.root}', flush=True)
        else:
            print(f'SUMMARY cases={len(self.rows)} failed={failed} not_induced={not_induced} retained={self.root}', flush=True)
        return outcome


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--surface', required=True)
    parser.add_argument('--case', choices=['preflight', 'reads', 'model'])
    parser.add_argument('--command')
    args = parser.parse_args()
    surface = json.loads(args.surface)
    if not surface.get('commands') or not surface.get('subcommands'):
        raise RuntimeError('empty command surface; export GROUPS and SUBCOMMANDS from the compiled library')
    return Harness(args.binary, surface, args.case, args.command).run()


if __name__ == '__main__':
    raise SystemExit(main())
