import importlib.util
import copy
from pathlib import Path

spec = importlib.util.spec_from_file_location('conformance', Path(__file__).with_name('failure-conformance.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
cases = [
    ('topics: 0\nstore: /tmp/resolute-failure-conformance-abc/memory', False),
    ('No plugins installed. They live in /tmp/resolute-failure-conformance-abc/plugins.', False),
    ('Error: the model failed and no fallback chain is configured', True),
    ('No session `missing`. Run the sessions command.', True),
    ('Permission denied (os error 13)', True),
    ('No model `missing` is configured', True),
    ('10 skill(s) installed', False),
]
for text, expected in cases:
    actual = module.screen_failed(text)
    assert actual == expected, (text, expected, actual)
    print(f'PASS screen_failed={actual} text={text!r}')

rows = [dict(case=condition, args=list(argv), ok=False, screen_failed='screen' not in legs, exit=0 if 'exit' in legs else 1, store_ok='store' not in legs) for condition, argv, legs, _ in module.OUTSTANDING]
assert not module.ratchet(rows)
plant = dict(case='missing-config', args=['--config', '/fixture/missing.toml', 'version'], ok=False, screen_failed=True, exit=0, store_ok=None)
assert any('NEW missing-config' in issue for issue in module.ratchet([*rows, plant]))
restored = copy.deepcopy(rows)
restored[0]['ok'] = True
restored[0].update(screen_failed=True, exit=1, store_ok=None)
assert any(f"STALE {rows[0]['case']}" in issue for issue in module.ratchet(restored))
assert any(f"STALE {rows[0]['case']}" in issue for issue in module.ratchet(rows[1:]))
unmeasured = copy.deepcopy(rows)
unmeasured[0]['induced'] = False
assert any('NEW measurement failure' in issue for issue in module.ratchet(unmeasured))
timed_out = copy.deepcopy(rows)
timed_out[0]['timeout'] = True
assert any('NEW measurement failure' in issue for issue in module.ratchet(timed_out))
assert not module.ratchet(rows)
print('PASS ratchet new defect, resolved cell and lost coverage detected; restored green')

def synthetic(case, legs):
    return dict(case=case, args=['probe'], ok=False, screen_failed='screen' not in legs, exit=0 if 'exit' in legs else 1, store_ok='store' not in legs)


for leg, field, bad, good in [('screen', 'screen_failed', False, True), ('exit', 'exit', 0, 1), ('store', 'store_ok', False, True)]:
    other = 'exit' if leg != 'exit' else 'screen'
    fixture = dict(case='additional-leg-control', args=['probe'], ok=False, screen_failed=other != 'screen', exit=0 if other == 'exit' else 1, store_ok=True)
    known = [('additional-leg-control', ('probe',), (other,), 'Synthetic control retains one disagreement while another appears')]
    assert not module.ratchet([fixture], known)
    added = copy.deepcopy(fixture)
    added[field] = bad
    issues = module.ratchet([added], known)
    assert any(issue.startswith('NEW additional-leg-control ') and f'legs=["{leg}"]' in issue for issue in issues), (leg, issues)
    both = (leg, other)
    paired = [('partial-repair-control', ('probe',), both, 'Synthetic control fails on two legs so one can be repaired')]
    still_failing = synthetic('partial-repair-control', both)
    assert not module.ratchet([still_failing], paired), (leg, module.ratchet([still_failing], paired))
    repaired = copy.deepcopy(still_failing)
    repaired[field] = good
    issues = module.ratchet([repaired], paired)
    assert any(issue.startswith('STALE partial-repair-control ') and f'legs=["{leg}"]' in issue for issue in issues), (leg, issues)
    print(f'PASS {leg}: additional disagreement is NEW and partial repair is STALE while the cell still fails')

traded = [('leg-trade-control', ('probe',), ('exit',), 'Synthetic control trades one failing leg for another')]
swapped = synthetic('leg-trade-control', ('store',))
issues = module.ratchet([swapped], traded)
assert any(issue.startswith('NEW leg-trade-control') and 'legs=["store"]' in issue for issue in issues), issues
assert any(issue.startswith('STALE leg-trade-control') and 'legs=["exit"]' in issue for issue in issues), issues
print('PASS replacing exit disagreement with store disagreement reports both NEW and STALE')
forged = synthetic('leg-trade-control', ('store',))
forged['ok'] = True
assert any(issue.startswith('NEW leg-trade-control') and 'legs=["store"]' in issue for issue in module.ratchet([forged], traded))
print('PASS aggregate ok cannot hide a newly failing store leg')
for legs in [(), ('unknown',), ('exit', 'exit')]:
    try:
        module.ratchet([], [('invalid-entry', ('probe',), legs, 'Invalid leg declaration control')])
    except RuntimeError:
        pass
    else:
        raise AssertionError(f'Invalid outstanding legs {legs!r} were accepted; reject malformed suppressions')
print('PASS empty, unknown and duplicate outstanding legs are rejected')
assert not module.ratchet(rows)
print('PASS restored invariant baseline')
