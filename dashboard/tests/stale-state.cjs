const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, button, mount } = require('./render.cjs')

const failure = 'The daemon did not answer the list request.'
const ask = { callId: 'c_pending', tool: 'Bash', whole: 'printf ready', grantScope: 'Bash printf *', facts: [], details: [], kind: 'single', confirm: false }

function devicesPage(initialFailed = false) {
  const state = { failed: initialFailed }
  const timers = []
  const sent = []
  const levels = []
  const book = { paired: [{ id: 'd_other', label: 'Other device', level: 'read', paired_at: 1, last_seen: 1, last_action: null, enrolled: true, suspended: false }], waiting: [{ label: 'Waiting device', from: 'home', expires_in: 20 }], locked_down: true, home_device: '', this_page: { device: 'd_here', level: 'admin', locked_to_write: false } }
  const daemon = harness.placeholders(path.join(harness.src, 'daemon.ts'), {
    devices: async fields => {
      sent.push(fields)
      if (fields.action === 'list') {
        if (state.failed) throw new Error(failure)
        const copy = JSON.parse(JSON.stringify(book))
        if (state.defer) {
          state.defer = false
          return new Promise(resolve => { state.release = () => resolve(copy) })
        }
        return copy
      }
      state.failed = true
      if (fields.action === 'lockdown') return { locked_down: true }
      if (fields.action === 'revoke') return { revoked: 'Other device' }
      if (fields.action === 'level') return { changed: 'Other device' }
      throw new Error('Unexpected device action ' + fields.action)
    }, NeedsThePin: class extends Error {}, thisDevice: () => 'd_here',
  })
  const module = harness.load(path.join(harness.src, 'components/SettingsDevices.tsx'), {
    level: 'admin',
    globals: { window: { setInterval: fn => { timers.push(fn); return timers.length }, clearInterval() {}, localStorage: { getItem: () => null }, crypto: {} }, setTimeout, TextEncoder },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': daemon,
      '../reachable': { useTimesReached: () => 0 }, './Reading': { Reading: () => null },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  const page = mount(module.default, {})
  return { ...page, state, timers, sent, levels, book }
}
const rowOf = tree => nodes(tree).find(node => node.props?.['aria-label'] === 'Other device')
const enabled = tree => nodes(tree).filter(node => node.type === 'button' && !node.props.disabled)

async function deviceFailure() {
  const page = devicesPage()
  let tree = await page.settle()
  assert.ok(rowOf(tree), 'The healthy device list never rendered')
  assert.ok(enabled(rowOf(tree)).length > 0, 'The healthy row control is not enabled')
  page.state.failed = true
  page.timers.forEach(fn => fn())
  tree = await page.settle()
  assert.ok(textOf(tree).includes(failure), 'The failed list was not said')
  assert.deepEqual(enabled(rowOf(tree)).map(textOf), ['Remove'], 'A stale row must offer only its access-reducing revoke')
  assert.match(textOf(tree), /last known/i, 'The old lockdown is still stated as current')
  page.state.failed = false
  page.book.locked_down = false
  page.timers.forEach(fn => fn())
  tree = await page.settle()
  assert.ok(enabled(rowOf(tree)).length > 0, 'A recovered list never restores the row controls')
  assert.ok(!textOf(tree).includes(failure), 'Recovery leaves the old list failure on screen')
  console.log('PASS deviceFailure: stale controls and authority stop, lockdown is last known, recovery restores current state')
}

async function deviceRevoke() {
  const page = devicesPage()
  let tree = await page.settle()
  await button(rowOf(tree), 'Remove').props.onClick()
  tree = await page.settle()
  assert.equal(rowOf(tree), undefined, 'A successful revoke with a failed reread keeps the revoked row')
  assert.match(textOf(tree), /Other device is removed/, 'Removing the row also removed the confirmed revoke message')
  console.log('PASS deviceRevoke: a completed revoke removes its row before the failed reread')
}

async function deviceLateRead() {
  const page = devicesPage()
  let tree = await page.settle()
  page.state.defer = true
  page.timers.forEach(fn => fn())
  await page.settle()
  assert.equal(typeof page.state.release, 'function', 'The old list read was not held')
  await button(rowOf(tree), 'Remove').props.onClick()
  tree = await page.settle()
  assert.equal(rowOf(tree), undefined, 'The confirmed revoke was not applied')
  page.state.release()
  tree = await page.settle()
  assert.equal(rowOf(tree), undefined, 'An older list response reintroduced the revoked device as current')
  assert.ok(textOf(tree).includes(failure), 'An older response erased the newer reread failure')
  console.log('PASS deviceLateRead: a delayed older list cannot undo the confirmed reply or erase its reread failure')
}

function askPage(pending, child = false) {
  const state = { failed: false, pending }
  const timers = []
  const sent = []
  let resolve
  const waiting = new Promise(give => { resolve = give })
  const row = { session_id: 's_work', label: 'Work session', project: '', live: true, state: 'waiting_permission', parent_session: 's_parent' }
  const daemon = harness.placeholders(path.join(harness.src, 'daemon.ts'), {
    reply: async fields => {
      sent.push(fields)
      if (fields.type === 'list') {
        if (state.failed) throw new Error(failure)
        return state.pending ? waiting : { sessions: [row] }
      }
      return {}
    }, ok: async fields => { sent.push(fields) }, devices: async () => ({ this_page: { level: 'admin' } }), thisDevice: () => '', DaemonError: Error,
  })
  const module = harness.load(path.join(harness.src, child ? 'components/ChildAsking.tsx' : 'components/ElsewhereAsks.tsx'), {
    level: 'admin',
    globals: { window: { setInterval: fn => { timers.push(fn); return timers.length }, clearInterval() {} }, setTimeout, TextEncoder },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': daemon, '../reachable': { useTimesReached: () => 0 }, '../changes': { useTimesChanged: () => 0 },
      '../submitOnce': { useSubmitOnce: () => work => () => work() }, '../sessionName': { sessionName: label => label, firstWordsSaid: row => typeof row?.first_words === 'string' ? row.first_words.trim() : '' },
    },
  })
  const page = mount(module.default, child ? { id: 's_work', parent: 's_parent', ask, onAnswering() {}, onOpenSession() {} } : { asking: [{ id: 's_work', ask }], onAnswering() {}, onOpenSession() {} })
  return { ...page, state, timers, sent, resolve: () => { state.pending = false; resolve({ sessions: [row] }) } }
}
async function askPending() {
  const page = askPage(true)
  let tree = await page.settle()
  const answers = nodes(tree).filter(node => node.type === 'button' && ['Allow once', 'Deny'].includes(textOf(node)))
  assert.ok(answers.length > 0, 'The unknown ask has no visible checking card')
  assert.ok(answers.every(node => node.props.disabled), 'An unconfirmed initial ask is already answerable')
  assert.match(textOf(tree), /checking/i, 'The first paint claims a current wait before the list answers')
  await answers[0].props.onClick()
  assert.equal(page.sent.filter(one => one.type === 'perm.decide').length, 0, 'The disabled checking handler sent a decision')
  page.resolve()
  tree = await page.settle()
  assert.ok(enabled(tree).some(node => textOf(node) === 'Allow once'), 'A confirmed ask never becomes answerable')
  console.log('PASS askPending: the first paint checks and disables, a confirming list enables the answer')
}
async function askFailure() {
  const page = askPage(false)
  let tree = await page.settle()
  assert.ok(enabled(tree).some(node => textOf(node) === 'Allow once'), 'The healthy ask control never enables')
  page.state.failed = true
  page.timers.forEach(fn => fn())
  tree = await page.settle()
  assert.ok(textOf(tree).includes(failure), 'A failed check is hidden behind the old session label')
  const answers = nodes(tree).filter(node => node.type === 'button' && ['Allow once', 'Deny'].includes(textOf(node)))
  assert.ok(answers.length > 0 && answers.every(node => node.props.disabled), 'The old ask remains answerable after its check failed')
  await answers[0].props.onClick()
  assert.equal(page.sent.filter(one => one.type === 'perm.decide').length, 0, 'A disabled stale handler sent a decision')
  page.state.failed = false
  page.timers.forEach(fn => fn())
  tree = await page.settle()
  assert.ok(enabled(tree).some(node => textOf(node) === 'Allow once'), 'A recovered check never reenables the ask')
  console.log('PASS askFailure: a failed check remains visible, disables old answers and recovers')
}
async function childFailure() {
  const page = askPage(false, true)
  let tree = await page.settle()
  assert.match(textOf(tree), /Sub-agent .* asks:/, 'The healthy child fixture did not render its question')
  page.state.failed = true
  page.timers.forEach(fn => fn())
  tree = await page.settle()
  assert.ok(textOf(tree).includes(failure), 'The child keeps stating a current wait after its check failed')
  assert.ok(!textOf(tree).includes('asks:'), 'The stale child wait is still stated as fact')
  assert.ok(!enabled(tree).some(node => textOf(node) === 'Allow once'), 'A child question whose check failed can still be allowed')
  console.log('PASS childFailure: the child says its check failed without claiming a current wait')
}

async function deviceEmergency() {
  const page = devicesPage()
  let tree = await page.settle()
  page.state.failed = true
  page.timers.forEach(fn => fn())
  tree = await page.settle()
  await button(tree, 'Lock down').props.onClick()
  tree = await page.settle()
  assert.ok(page.sent.some(one => one.action === 'lockdown'), 'A stale book prevented emergency lockdown')
  assert.ok(textOf(tree).includes(failure), 'Emergency lockdown concealed the failed list')
  await button(rowOf(tree), 'Remove').props.onClick()
  tree = await page.settle()
  assert.ok(page.sent.some(one => one.action === 'revoke' && one.id === 'd_other'), 'A stale book prevented revoking a known device')
  assert.equal(rowOf(tree), undefined, 'The confirmed emergency revoke kept its stale row')
  console.log('PASS deviceEmergency: emergency lockdown and known-device revoke remain available through list failures')
}
async function deviceInitialEmergency() {
  const page = devicesPage(true)
  let tree = await page.settle()
  assert.ok(textOf(tree).includes(failure), 'The initial failed list was not visible')
  await button(tree, 'Lock down').props.onClick()
  tree = await page.settle()
  assert.ok(page.sent.some(one => one.action === 'lockdown'), 'An initial unreadable list prevented lockdown')
  assert.ok(!enabled(tree).some(one => textOf(one) === 'Approve'), 'The missing list permits an access grant')
  console.log('PASS deviceInitialEmergency: lockdown needs no successful book read')
}
async function askRecheck() {
  const page = askPage(false)
  let tree = await page.settle()
  assert.ok(enabled(tree).some(node => textOf(node) === 'Allow once'), 'The healthy ask never confirms')
  page.state.pending = true
  page.timers.forEach(fn => fn())
  tree = await page.settle()
  const answer = button(tree, 'Allow once')
  await answer.props.onClick()
  assert.ok(page.sent.some(one => one.type === 'perm.decide'), 'A periodic pending recheck silently dropped the confirmed answer')
  page.resolve()
  await page.settle()
  console.log('PASS askRecheck: a routine pending recheck retains confirmed controls and accepts the click')
}

const cases = { deviceEmergency, deviceInitialEmergency, askRecheck, childFailure, deviceLateRead, deviceFailure, deviceRevoke, askPending, askFailure }
Promise.resolve().then(() => cases[process.argv[2]]()).catch(error => { console.error(error); process.exitCode = 1 })
