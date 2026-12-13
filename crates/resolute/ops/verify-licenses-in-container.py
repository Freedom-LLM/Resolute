import argparse
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile


OUTSTANDING = {
    'deb': {'FAIL installed third-party notices /usr/share/doc/resolute/THIRD-PARTY-LICENSES missing; preserve the claimed notice path': 'Stock slim installer excludes this duplicate documentation path; complete attribution remains verified in copyright'},
    'rpm': {},
}


def ratchet(kind, findings):
    known = OUTSTANDING[kind]
    actual = set(findings)
    problems = [f'NEW {kind}: {line}' for line in sorted(actual - known.keys())]
    problems += [f'STALE {kind}: {line}; remove the resolved entry' for line in sorted(known.keys() - actual)]
    for line in sorted(actual & known.keys()):
        print(f'OUTSTANDING {kind}: {line}; reason={known[line]}')
    for problem in problems:
        print(problem)
    return problems


def prove_ratchet():
    for kind, known in OUTSTANDING.items():
        assert not ratchet(kind, known)
        assert ratchet(kind, [*known, 'FAIL planted new installed notice loss'])
        if known:
            assert ratchet(kind, [])
        assert not ratchet(kind, known)
    print('PASS installed ratchet new and stale findings rejected; restored green')


def run(command, expected=None, capture=False, env=None):
    print('$ ' + shlex.join(map(str, command)), flush=True)
    result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=240, env=env)
    print(result.stdout, end='', flush=True)
    print('exit:', result.returncode, flush=True)
    if expected is not None and result.returncode != expected:
        raise RuntimeError(f'expected exit {expected}, got {result.returncode}')
    return result if capture else result.returncode


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--root', type=Path, required=True)
    parser.add_argument('--binary', type=Path, required=True)
    target = Path(os.environ.get('CARGO_TARGET_DIR', str(Path(__file__).resolve().parent.parent / 'target')))
    trusted_verifier = Path(os.environ.get('RESOLUTE_PACKAGE_VERIFIER', str(target / 'debug/resolute-release-verifier')))
    parser.add_argument('--verifier', type=Path, default=trusted_verifier)
    args = parser.parse_args()
    prove_ratchet()
    stage = Path(tempfile.mkdtemp(prefix='resolute-installed-license-'))
    crate = stage / 'crates/resolute'
    crate.mkdir(parents=True)
    source = args.root / 'crates/resolute'
    shutil.copytree(source / 'packaging', crate / 'packaging')
    for name in ('LICENSE', 'THIRD-PARTY-LICENSES', 'VERSION'):
        shutil.copy2(source / name, crate / name)
    shutil.copy2(Path(__file__).with_name('check-installed-licenses.sh'), stage / 'check.sh')
    version = (crate / 'VERSION').read_text().strip()
    dist = crate / 'dist'
    dist.mkdir()
    staged = dist / f'resolute-v{version}-x86_64-linux-musl'
    shutil.copy2(args.binary, staged)
    run(['sha256sum', str(args.binary)], 0)
    digest = subprocess.run(['sha256sum', staged.name], cwd=dist, stdout=subprocess.PIPE, text=True, check=True).stdout
    (dist / f'{staged.name}.sha256').write_text(digest)
    secret = stage / 'release.key'
    public = stage / 'release.pub'
    run(['minisign', '-G', '-W', '-f', '-s', str(secret), '-p', str(public)], 0)
    run(['minisign', '-S', '-s', str(secret), '-m', str(staged), '-x', str(dist / f'{staged.name}.minisig'), '-t', 'Installed license check'], 0)
    verifier = stage / 'release-verifier'
    shutil.copy2(args.verifier, verifier)
    package_env = os.environ.copy()
    for variable in ('RESOLUTE_MINISIGN_PREVIOUS_PUBKEYS', 'RESOLUTE_MINISIGN_NEXT_PUBKEY'):
        package_env.pop(variable, None)
    package_env['RESOLUTE_MINISIGN_PUBKEY'] = public.read_text().splitlines()[1]
    package_env['RESOLUTE_PACKAGE_VERIFIER'] = str(verifier)
    package_env['RESOLUTE_HOME'] = str(stage / 'verifier-home')
    run(['sh', str(crate / 'packaging/build-deb.sh')], 0, env=package_env)
    run(['sh', str(crate / 'packaging/build-rpm.sh')], 0, env=package_env)
    failures = 0
    for kind, image in [('deb', 'docker.io/library/debian:stable-slim'), ('rpm', 'docker.io/library/fedora:latest')]:
        artifact = next(dist.glob('*.' + kind))
        inside = '/t/' + str(artifact.relative_to(stage))
        install = f'dpkg -i {shlex.quote(inside)}' if kind == 'deb' else f"rpm --define '_pkgverify_level digest' -i {shlex.quote(inside)}"
        notice = '/usr/share/doc/resolute/copyright' if kind == 'deb' else '/usr/share/licenses/resolute/LICENSE'
        check = f'sh /t/check.sh {kind} /t/crates/resolute'
        script = f'''set -eu
id
{install}
printf 'BASELINE_BEGIN\\n'
set +e
{check}
baseline=$?
set -e
printf 'DEFAULT_POLICY_EXIT=%s\\n' "$baseline"
printf 'BASELINE_END\\n'
'''
        if kind == 'deb':
            script += f'''printf 'path-include=/usr/share/doc/resolute/*\\n' > /etc/dpkg/dpkg.cfg.d/zz-license-probe
{install}
'''
        script += f'''printf 'CONTROL_BEGIN\\n'
{check}
printf 'CONTROL_END\\n'
cp {notice} /tmp/license.snapshot
sha256sum {notice} /tmp/license.snapshot
rm {notice}
printf 'MUTATION_BEGIN\\n'
set +e
{check}
mutation=$?
set -e
printf 'MUTATION_EXIT=%s\\n' "$mutation"
printf 'MUTATION_END\\n'
[ "$mutation" -eq 1 ]
cp /tmp/license.snapshot {notice}
[ "$(sha256sum {notice} | cut -d ' ' -f 1)" = "$(sha256sum /tmp/license.snapshot | cut -d ' ' -f 1)" ]
{check}
printf 'RESTORED_BYTE_IDENTICAL=1\\n'
exit 0
'''
        result = run(['podman', 'run', '--rm', '--log-driver=k8s-file', '--user', '0', '-v', f'{stage}:/t:ro', image, 'sh', '-c', script], capture=True)
        if result.returncode != 0 or 'RESTORED_BYTE_IDENTICAL=1' not in result.stdout:
            failures += 1
            print(f'FAIL {kind} installation or mutation verification did not complete')
            continue
        baseline = result.stdout.split('BASELINE_BEGIN\n', 1)[1].split('BASELINE_END\n', 1)[0]
        findings = [line for line in baseline.splitlines() if line.startswith('FAIL ')]
        expected_status = int(bool(findings))
        if f'DEFAULT_POLICY_EXIT={expected_status}\n' not in baseline:
            failures += 1
            print(f'FAIL {kind} baseline exit and findings disagree')
        failures += bool(ratchet(kind, findings))
        control = result.stdout.split('CONTROL_BEGIN\n', 1)[1].split('CONTROL_END\n', 1)[0]
        control_findings = [line for line in control.splitlines() if line.startswith('FAIL ')]
        control_problems = ratchet(kind, control_findings)
        if bool(control_problems) != bool(OUTSTANDING[kind]) or any(not line.startswith('STALE ') for line in control_problems):
            failures += 1
            print(f'FAIL {kind} actual restored duplicate path did not exercise stale detection')
        mutation = result.stdout.split('MUTATION_BEGIN\n', 1)[1].split('MUTATION_END\n', 1)[0]
        mutation_findings = [line for line in mutation.splitlines() if line.startswith('FAIL ')]
        if not any(line.startswith('NEW ') for line in ratchet(kind, mutation_findings)):
            failures += 1
            print(f'FAIL {kind} actual installed notice deletion escaped the ratchet')
        print(f'PASS {kind} actual filesystem controls exercised the ratchet')
    print(f'SUMMARY installed package policies failed={failures}; retained evidence stage={stage}')
    return int(bool(failures))


if __name__ == '__main__':
    raise SystemExit(main())
