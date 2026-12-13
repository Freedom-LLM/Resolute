const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { running, newer } = require('./versions.cjs')
const offered = newer()
const afterThat = newer(offered)
const { react, jsx, nodes, textOf, button, mount } = require('./render.cjs')

const reachedNow = { times: 0 }

function page(status, { refuse = null, later = null, sequence = null } = {}) {
  const sent = []
  const watchers = []
  const timers = []
  const timeouts = new Map()
  let timeoutId = 0
  let asked = 0
  let reloads = 0
  const daemon = {
    reply: async request => {
      sent.push(request)
      if (request.type === 'update.status') { asked += 1; const answer = sequence !== null ? sequence[Math.min(asked - 1, sequence.length - 1)] : asked > 1 && later !== null ? later : status; if (answer instanceof Error) throw answer; return answer }
      if (request.type === 'update.install') {
        if (refuse !== null) throw new Error(refuse)
        return { installing: status.available }
      }
      return {}
    },
    watch: fn => { watchers.push(fn); return () => {} },
  }
  const module = harness.load(path.join(harness.src, 'components/UpdateAlert.tsx'), {
    level: 'admin',
    globals: {
      window: { location: { reload: () => { reloads += 1 } } }, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, Error,
      setInterval: fn => { timers.push(fn); return timers.length }, clearInterval: () => {},
      setTimeout: fn => { timeouts.set(++timeoutId, fn); return timeoutId }, clearTimeout: id => timeouts.delete(id),
    },
    imports: {
      react, 'react/jsx-runtime': jsx, '../daemon': daemon,
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      '../reachable': { useTimesReached: () => reachedNow.times },
    },
  })
  const mounted = mount(module.default, {})
  return { settle: mounted.settle, sent, watchers, reloads: () => reloads, timeoutTick: () => { for (const [id, fn] of [...timeouts]) { timeouts.delete(id); fn() } }, tick: () => timers.forEach(fn => fn()) }
}

async function asks() {
  const shown = page({ mode: 'prompted', current: running, available: offered, checked_at: 1 })
  let tree = await shown.settle()
  const alert = nodes(tree).find(node => node.props?.role === 'alert')
  assert.ok(alert, 'A prompted owner with a newer release known is not asked')
  assert.equal(textOf(alert).startsWith(`An update is available. Install it now? (${offered})`), true, textOf(alert))
  button(alert, 'Yes').props.onClick()
  tree = await shown.settle()
  assert.deepEqual(shown.sent.map(one => one.type), ['update.status', 'update.install'], 'Yes did not ask the daemon to install')
  assert.ok(textOf(tree).startsWith(`Installing ${offered}.`), 'The page does not say the update is being installed: ' + textOf(tree))
  console.log('PASS asks: a prompted page asks once a newer release is known, and Yes sends update.install')
}

async function gives_up_saying_so() {
  const shown = page({ mode: 'prompted', available: offered })
  let tree = await shown.settle()
  button(tree, 'Yes').props.onClick()
  tree = await shown.settle()
  assert.ok(textOf(tree).startsWith(`Installing ${offered}.`), 'the control failed: Yes did not say it is installing: ' + textOf(tree))
  shown.timeoutTick()
  tree = await shown.settle()
  assert.ok(!textOf(tree).includes(`Installing ${offered}`), 'The page still says it is installing after it stopped looking for the outcome: ' + textOf(tree))
  assert.match(textOf(tree), /The install outcome was not reported within 3 minutes/, 'The page stopped looking for the outcome without saying so')
  console.log('PASS gives_up_saying_so: when no outcome comes within its wait, the page says the result is not known rather than that it is installing')
}

async function only_when_prompted() {
  for (const status of [
    { mode: 'automatic', available: offered },
    { mode: 'off', available: offered },
    { mode: null, available: offered },
    { mode: 'prompted', available: null },
  ]) {
    const shown = page(status)
    const tree = await shown.settle()
    assert.ok(!nodes(tree).some(node => node.props?.role === 'alert'), 'The page asked when it should not: ' + JSON.stringify(status))
  }
  const later = page({ mode: 'prompted', available: null })
  await later.settle()
  later.watchers.forEach(fn => fn({ type: 'update.available', version: afterThat, current: offered }))
  const tree = await later.settle()
  assert.ok(nodes(tree).some(node => node.props?.role === 'alert' && textOf(node).includes(`(${afterThat})`)), 'update.available does not raise the question')
  console.log('PASS only_when_prompted: automatic, off, unchosen and nothing newer ask nothing; update.available asks')
}

async function no_and_refused() {
  const declined = page({ mode: 'prompted', available: offered })
  let tree = await declined.settle()
  button(tree, 'No').props.onClick()
  tree = await declined.settle()
  assert.ok(!nodes(tree).some(node => node.props?.role === 'alert'), 'No did not put the question away')
  assert.deepEqual(declined.sent.map(one => one.type), ['update.status'], 'No sent something to the daemon')
  const refused = page({ mode: 'prompted', available: offered }, { refuse: 'A restart now would cut off a turn in progress (s_1), so the update waits.' })
  tree = await refused.settle()
  button(tree, 'Yes').props.onClick()
  tree = await refused.settle()
  assert.match(textOf(tree), /A restart now would cut off a turn in progress/, 'A refusal is not said in the daemon\'s words')
  console.log('PASS no_and_refused: No sends nothing and a refusal is shown as the daemon said it')
}

async function a_refused_update_is_said() {
  const refusal = `Resolute ${offered} did not come alive (the new binary did not answer within 60 s), so ${running} was put back.`
  const shown = page({ mode: 'prompted', available: offered }, { later: { mode: 'prompted', available: offered, outcome: refusal, installed: false, outcome_at: 4102444800 } })
  let tree = await shown.settle()
  button(tree, 'Yes').props.onClick()
  tree = await shown.settle()
  assert.ok(textOf(tree).startsWith(`Installing ${offered}.`), 'Yes did not say it is installing: ' + textOf(tree))
  shown.tick()
  tree = await shown.settle()
  assert.ok(textOf(tree).includes(refusal), 'a refused or rolled-back update is not said on the page: ' + textOf(tree))
  assert.ok(nodes(tree).some(node => node.props?.role === 'alert' && textOf(node).includes('put back')), 'the refusal is not raised as an alert')
  console.log('PASS a_refused_update_is_said: after Yes the page asks again and says the outcome the updater recorded')
}

async function an_install_still_confirming_is_not_said_as_refused() {
  const confirming = { mode: 'prompted', available: offered, outcome: `Installing ${offered}; not yet confirmed.`, installed: false, pending: true, outcome_at: 4102444800 }
  const refusal = `Resolute ${offered} did not come alive (the new binary did not answer within 60 s), so ${running} was put back.`
  const settled = { mode: 'prompted', available: offered, outcome: refusal, installed: false, pending: false, outcome_at: 4102444801 }
  const shown = page({ mode: 'prompted', available: offered }, { sequence: [{ mode: 'prompted', available: offered }, confirming, settled] })
  let tree = await shown.settle()
  button(tree, 'Yes').props.onClick()
  tree = await shown.settle()
  assert.ok(textOf(tree).startsWith(`Installing ${offered}.`), 'the control failed: Yes did not say it is installing: ' + textOf(tree))
  shown.tick()
  tree = await shown.settle()
  assert.ok(textOf(tree).startsWith(`Installing ${offered}.`) && !textOf(tree).includes('not yet confirmed'), 'An install the updater is still confirming is said as its outcome: ' + textOf(tree))
  assert.ok(!nodes(tree).some(node => node.props?.role === 'alert'), 'An install the updater is still confirming is raised as a refusal: ' + textOf(tree))
  shown.tick()
  tree = await shown.settle()
  assert.ok(textOf(tree).includes(refusal), 'The page stopped waiting at the record of an install still confirming and never said the outcome: ' + textOf(tree))
  assert.ok(nodes(tree).some(node => node.props?.role === 'alert' && textOf(node).includes('put back')), 'the settled refusal is not raised as an alert')
  assert.equal(shown.sent.filter(one => one.type === 'update.status').length, 3, 'the page did not keep asking past the record of an install still confirming')
  console.log('PASS an_install_still_confirming_is_not_said_as_refused: the page keeps saying it is installing past a pending record and says the outcome that settles it')
}

async function an_offer_installed_elsewhere_goes_when_the_daemon_is_back() {
  const shown = page({ mode: 'prompted', current: running, available: offered, checked_at: 1 }, { later: { mode: 'prompted', current: offered, available: null, checked_at: 2 } })
  let tree = await shown.settle()
  assert.ok(nodes(tree).some(node => node.props?.role === 'alert' && textOf(node).includes(`(${offered})`)), 'the control failed: the offer is not shown')
  reachedNow.times += 1
  tree = await shown.settle()
  assert.equal(shown.sent.filter(one => one.type === 'update.status').length, 2, 'the page did not read the update status again when the daemon came back')
  assert.ok(!nodes(tree).some(node => node.props?.role === 'alert' && textOf(node).includes('Install it now?')), 'an update installed from elsewhere, so the daemon offers nothing, is still offered on this page: ' + textOf(tree))
  console.log('PASS an_offer_installed_elsewhere_goes_when_the_daemon_is_back: an offer the daemon no longer makes is taken off the page when it is read again')
}

async function an_installed_update_reloads_once() {
  const shown = page({ mode: 'prompted', current: running, available: offered }, { later: { current: offered, installed: true, outcome: `Installed ${offered}.`, outcome_at: Math.floor(Date.now() / 1000) + 10 } })
  let tree = await shown.settle()
  assert.equal(shown.reloads(), 0, 'The initial status reloaded the page')
  button(tree, 'Yes').props.onClick()
  await shown.settle()
  shown.tick()
  await shown.settle()
  assert.equal(shown.reloads(), 1, 'The new installed version did not reload the old page')
  shown.tick()
  reachedNow.times += 1
  await shown.settle()
  assert.equal(shown.reloads(), 1, 'The installed outcome reloaded twice')
  console.log('PASS an_installed_update_reloads_once: a confirmed new version reloads once after the daemon answers')
}

async function an_external_update_reloads_and_old_or_refused_outcomes_do_not() {
  for (const [later, expected] of [
    [{ current: offered, installed: true, outcome: 'Installed.', outcome_at: 2 }, 1],
    [{ current: running, installed: true, outcome: 'An old install.', outcome_at: 1 }, 0],
    [{ current: running, installed: false, outcome: 'Rolled back.', outcome_at: 2 }, 0],
    [{ current: offered, installed: false, outcome: 'Not installed.', outcome_at: 2 }, 1],
  ]) {
    const shown = page({ current: running, installed: true, outcome: 'An old install.', outcome_at: 1 }, { later })
    await shown.settle()
    assert.equal(shown.reloads(), 0, 'A fresh page looped on a retained installed outcome')
    reachedNow.times += 1
    await shown.settle()
    assert.equal(shown.reloads(), expected, 'External update/old outcome/rollback reload decision: ' + JSON.stringify(later))
  }
  console.log('PASS an_external_update_reloads_and_old_or_refused_outcomes_do_not')
}

async function a_new_daemon_reloads_before_the_install_outcome_is_recorded() {
  const shown = page({}, { sequence: [
    { current: running, installed: false },
    { current: offered, installed: false },
    { current: offered, installed: true },
  ] })
  await shown.settle()
  reachedNow.times += 1
  await shown.settle()
  assert.equal(shown.reloads(), 1, 'A changed version waited for the updater to confirm installation')
  shown.timeoutTick()
  await shown.settle()
  assert.equal(shown.reloads(), 1, 'An old outcome check reloaded the already refreshed page again')
  console.log('PASS a_new_daemon_reloads_before_the_install_outcome_is_recorded')
}

async function a_changed_version_needs_no_later_status_to_reload() {
  const shown = page({}, { sequence: [
    { current: running, installed: false },
    { current: offered, installed: false },
    new Error('The daemon did not answer this status request.'),
    { current: offered, installed: true },
  ] })
  await shown.settle()
  reachedNow.times += 1
  await shown.settle()
  shown.timeoutTick()
  await shown.settle()
  assert.equal(shown.reloads(), 1, 'A changed running version waited for a later install-status request')
  shown.timeoutTick()
  await shown.settle()
  assert.equal(shown.reloads(), 1, 'A later status check reloaded the same version twice')
  assert.equal(shown.sent.filter(one => one.type === 'update.status').length, 2, 'The confirmed running version kept polling an updater outcome')
  console.log('PASS a_changed_version_needs_no_later_status_to_reload')
}

const cases = { an_install_still_confirming_is_not_said_as_refused, gives_up_saying_so, a_changed_version_needs_no_later_status_to_reload, a_new_daemon_reloads_before_the_install_outcome_is_recorded, an_installed_update_reloads_once, an_external_update_reloads_and_old_or_refused_outcomes_do_not, asks, only_when_prompted, no_and_refused, a_refused_update_is_said, an_offer_installed_elsewhere_goes_when_the_daemon_is_back }
Promise.resolve().then(async () => { for (const name of process.argv[2] ? [process.argv[2]] : Object.keys(cases)) await cases[name]() }).catch(error => { console.error(error); process.exitCode = 1 })
