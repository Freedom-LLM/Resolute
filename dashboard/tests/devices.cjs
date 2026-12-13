const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, classed, button, mount } = require('./render.cjs')

const nodeCrypto = require('node:crypto')
const { fakeIndexedDB } = require('./indexeddb.cjs')

const sent = []
const listTimers = []
process.on('exit', code => { if (code === 0 && !process.exitCode) for (const fields of sent) console.log('SENT ' + JSON.stringify(fields)) })

class StubDaemonError extends Error {
  constructor(message, again = false) {
    super(message)
    this.again = again
  }
}

async function settledWhen(shown, done) {
  let tree = await shown.settle()
  for (let waited = 0; waited < 200 && !done(tree); waited++) {
    await new Promise(resolve => setTimeout(resolve, 25))
    tree = await shown.settle()
  }
  return tree
}
const same = (actual, expected, message) => assert.equal(JSON.stringify(actual), JSON.stringify(expected), message)

const CRYPTO_GLOBALS = { setTimeout, TextEncoder, Uint8Array, Uint32Array, DataView, BigInt, parseInt }

function storage() {
  const held = new Map()
  return { held, getItem: key => (held.has(key) ? held.get(key) : null), setItem: (key, value) => held.set(key, String(value)), removeItem: key => held.delete(key) }
}

function panel({ refuse = {}, answers = {}, lockedDown = false, homeDevice = null, refusedLast = false, notice = undefined } = {}) {
  const asked = []
  let book = {
    paired: [
      { id: 'd1', label: 'Kitchen tablet', level: 'read', paired_at: 1790000000, last_seen: 0, last_action: refusedLast ? { action: 'input', at: new Date(600000).toISOString(), from: 'away', outcome: 'refused' } : null },
      { id: 'd2', label: 'Laptop', level: 'admin', paired_at: 1790000000, last_seen: 1790600000, last_action: { action: 'setting.set', at: new Date(0).toISOString(), from: 'away' } },
    ],
    waiting: [{ label: 'Phone', from: '192.0.2.40', expires_in: 300, code: 'K7Q2-M4XP' }],
    locked_down: lockedDown,
    home_device: homeDevice,
    this_page: { device: null, level: 'admin', locked_to_write: false },
    ...(notice === undefined ? {} : { notice }),
  }
  const devices = async fields => {
    asked.push(fields)
    sent.push(fields)
    if (refuse[fields.action] !== undefined) throw new Error(refuse[fields.action])
    if (fields.action === 'list') return JSON.parse(JSON.stringify(book))
    if (answers[fields.action] !== undefined) return answers[fields.action]
    if (fields.action === 'approve') { book.waiting = book.waiting.filter(row => row.code !== fields.code); return { paired: 'Phone' } }
    if (fields.action === 'revoke') { book.paired = book.paired.filter(row => row.id !== fields.id); return { revoked: 'Laptop' } }
    if (fields.action === 'lockdown') { book.locked_down = true; return { locked_down: true } }
    if (fields.action === 'lift') { book.locked_down = false; return { locked_down: false } }
    if (fields.action === 'home') { book.home_device = fields.id === '' ? null : fields.id; return { home_device: book.home_device } }
    return {}
  }
  const module = harness.load(path.join(harness.src, 'components/SettingsDevices.tsx'), {
    level: 'admin',
    globals: { window: { setInterval: (run, ms) => { listTimers.push({ run, ms }); return listTimers.length }, clearInterval: () => {} }, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, TextEncoder },
    imports: {
      react, 'react/jsx-runtime': jsx, '../daemon': { devices, thisDevice: () => 'd_none', KEPT_IN_REACH: 'kept in reach', keepsTheSignInKeyOutOfReach: () => true },
      '../reachable': { useTimesReached: () => 0 },
      './Reading': { Reading: 'reading' },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      '../carry': { DONE_BUT_NOT_REREAD: 'Done, and the list could not be read again' },
    },
  })
  const mounted = mount(module.default, {})
  return { asked, settle: mounted.settle, module, book: () => book, writes: () => asked.filter(fields => fields.action !== 'list') }
}

const labeled = (tree, label) => nodes(tree).find(node => node.props['aria-label'] === label)

async function lastActionWords() {
  const shown = panel()
  const tree = await shown.settle()
  const last = textOf(tree)
  assert.match(textOf(labeled(tree, 'Kitchen tablet')), /None kept\./, 'An empty retained record is presented as never having worked')
  assert.match(last, /kept for 90 days/, 'The retained activity window is not named')
  assert.match(last, /changed a setting,/, 'A device\'s last action is shown as its wire name: ' + last)
  const words = shown.module.readableAction
  for (const [action, said] of [
    ['session.start', 'started a session'],
    ['input', 'sent a message to a session'],
    ['perm.decide', 'answered a permission question'],
    ['devices approve', 'approved a device'],
    ['devices revoke', 'removed a device'],
    ['devices lockdown', 'locked Resolute down'],
    ['devices lift', 'lifted the lockdown'],
    ['devices unlock', 'unlocked the dashboard with the user password'],
  ]) {
    assert.equal(words(action), said, 'The last action ' + JSON.stringify(action) + ' is not said in words')
  }
  assert.equal(words('frobnicate.now'), 'frobnicate now', 'the control failed: an action the page does not know lost its fallback')
  assert.equal(words('input', 'refused'), 'tried to send a message to a session and was refused', 'A refused attempt is said as done')
  const refused = panel({ refusedLast: true })
  const rows = textOf(await refused.settle())
  assert.match(rows, /tried to send a message to a session and was refused,/, 'A device whose last attempt was refused is said to have done it: ' + rows)
  console.log('PASS lastActionWords: a device\'s last action is said in words, and one the page does not know keeps its name')
}

async function approving() {
  const shown = panel()
  let tree = await shown.settle()
  const box = () => labeled(tree, 'Approve a new device')
  assert.ok(box(), 'There is no place to approve a new device')
  assert.equal(button(box(), 'Approve').props.disabled, true, 'A device can be approved with no code typed')
  nodes(box()).find(node => node.type === 'input').props.onChange({ target: { value: '  K7Q2-M4XP ' } })
  tree = await shown.settle()
  button(box(), 'Approve').props.onClick()
  tree = await shown.settle()
  same(shown.writes(), [{ action: 'approve', code: 'K7Q2-M4XP' }], 'Approve does not send the code alone (no level, no password)')
  assert.match(textOf(tree), /Phone is approved\. It asks for your user password when it opens\./, 'An approval is not said with what the new device does next')
  const waiting = panel()
  tree = await waiting.settle()
  const row = labeled(tree, 'Waiting: Phone')
  assert.ok(row && textOf(row).includes('K7Q2-M4XP'), 'A device waiting for approval is not shown with its code')
  button(row, 'Approve K7Q2-M4XP').props.onClick()
  tree = await waiting.settle()
  same(waiting.writes(), [{ action: 'approve', code: 'K7Q2-M4XP' }], 'Approving a waiting device by its row does not send its code')
  const refusal = 'No device is waiting with that code. Codes last 10 minutes; ask for a new one on the device.'
  const refused = panel({ refuse: { approve: refusal } })
  tree = await refused.settle()
  button(labeled(tree, 'Waiting: Phone'), 'Approve K7Q2-M4XP').props.onClick()
  tree = await refused.settle()
  assert.ok(nodes(tree).some(node => node.props.role === 'alert' && textOf(node) === refusal), 'A refused approval is not said in the daemon\'s words')
  console.log('PASS approving: a new device is approved by its code alone, typed or pressed on its waiting row, and a refusal is said in the daemon\'s words')
}

async function migrationNotice() {
  const notice = 'Paired devices remain approved; every browser enters the user password at each open.'
  const told = textOf(labeled(await panel({ notice }).settle(), 'Browsers and phones'))
  assert.ok(told.includes(notice), 'the notice the daemon gives with the list is not shown: ' + told.slice(0, 300))
  const quiet = textOf(await panel().settle())
  assert.ok(!quiet.includes('remain approved'), 'the control failed: a list with no notice shows one')
  console.log('PASS migrationNotice: a notice the daemon gives with the device list is shown on the panel, and none when it gives none')
}

async function noLevelsNoPins() {
  const text = textOf(await panel().settle())
  for (const gone of ['Level', 'Admin', 'PIN', 'administrator', 'Change level', 'Read:', 'Write:']) {
    assert.ok(!text.includes(gone), 'The devices panel speaks of ' + gone + ': ' + text.slice(0, 400))
  }
  assert.ok(text.includes('full access'), 'The panel does not say an approved device has full access')
  console.log('PASS noLevelsNoPins: the devices panel offers no levels, no PINs and no administrator password; it says an approved device has full access')
}

async function removing() {
  const shown = panel()
  let tree = await shown.settle()
  const table = nodes(tree).find(node => node.type === 'table')
  assert.ok(table, 'The approved browsers and phones are not listed in a table')
  same(nodes(table).filter(node => node.type === 'th').map(textOf).filter(head => head.length > 0), ['Device', 'Approved', 'Last sign-in', 'Last action'], 'The table columns are not the device, when approved, its last sign-in and last action')
  button(labeled(tree, 'Laptop'), 'Remove').props.onClick()
  tree = await shown.settle()
  same(shown.writes(), [{ action: 'revoke', id: 'd2' }], 'Remove does not send that device')
  assert.equal(labeled(tree, 'Laptop'), undefined, 'A removed device stays listed')
  assert.match(textOf(tree), /Laptop is removed\. It needs approving again to open this dashboard\./, 'A removal is not said with what it means')
  console.log('PASS removing: approved browsers and phones are listed in a table, each with Remove, which sends that device and says it needs approving again')
}

async function lockdown() {
  const shown = panel()
  let tree = await shown.settle()
  const box = () => labeled(tree, 'Lockdown')
  assert.ok(textOf(box()).includes('resolute devices lift'), 'The command that lifts the lockdown on the machine is not named: ' + textOf(box()))
  button(box(), 'Lock down').props.onClick()
  tree = await shown.settle()
  same(shown.writes(), [{ action: 'lockdown' }])
  const said = nodes(box()).find(node => node.props.role === 'alert')
  assert.ok(said, 'A lockdown is not said plainly')
  assert.equal(textOf(said), shown.module.LOCKED_DOWN_SAID)
  assert.match(textOf(said), /^Locked down\. Devices away from home are suspended/)
  const secret = () => nodes(box()).find(node => node.type === 'input' && node.props.type === 'password')
  assert.ok(secret(), 'Lifting the lockdown does not ask for the user password in a password field')
  assert.ok(textOf(box()).includes('User password (to lift)') && !/administrator/i.test(textOf(box())), 'The lift does not ask for the user password by name: ' + textOf(box()))
  assert.equal(button(box(), 'Lift the lockdown').props.disabled, true, 'The lockdown can be lifted with no password typed')
  secret().props.onChange({ target: { value: 'correct horse battery' } })
  tree = await shown.settle()
  button(box(), 'Lift the lockdown').props.onClick()
  tree = await shown.settle()
  same(shown.writes().at(-1), { action: 'lift', password: 'correct horse battery' }, 'Lift does not send the password typed')
  assert.equal(secret().props.value, '', 'The password is kept on the page after it was sent')
  assert.ok(!textOf(tree).includes('correct horse battery'), 'The password is shown on the page')
  assert.match(textOf(nodes(box()).find(node => node.props.role === 'status')), /^The lockdown is lifted\./)
  const refusal = 'That is not the user password.'
  const refused = panel({ refuse: { lift: refusal } })
  tree = await refused.settle()
  nodes(labeled(tree, 'Lockdown')).find(node => node.type === 'input' && node.props.type === 'password').props.onChange({ target: { value: 'wrong one' } })
  tree = await refused.settle()
  button(labeled(tree, 'Lockdown'), 'Lift the lockdown').props.onClick()
  tree = await refused.settle()
  assert.equal(textOf(nodes(labeled(tree, 'Lockdown')).find(node => node.props.role === 'alert')), refusal, 'A refused lift is not said beside it in the daemon\'s words')
  console.log('PASS lockdown: Lock down sends lockdown and says plainly that devices away from home are suspended, Lift asks for the user password, sends it and keeps nothing, and a refusal is said beside it')
}

async function openLocked() {
  const shown = panel({ lockedDown: true })
  const tree = await shown.settle()
  assert.equal(shown.writes().length, 0)
  const said = nodes(labeled(tree, 'Lockdown')).find(node => node.props.role === 'alert')
  assert.ok(said, 'A lockdown in force is not said when the panel opens')
  assert.equal(textOf(said), shown.module.LOCKED_DOWN_SAID)
  const free = panel({ lockedDown: false })
  assert.ok(!nodes(labeled(await free.settle(), 'Lockdown')).some(node => node.props.role === 'alert'), 'A lockdown is said when none holds')
  console.log('PASS openLocked: a lockdown in force is said as the panel opens, before anything is pressed, and not when none holds')
}

async function home() {
  const shown = panel({ homeDevice: 'd2' })
  let tree = await shown.settle()
  assert.match(textOf(labeled(tree, 'Laptop')), /Home device: Questions from unattended sessions go to this device, and whoever holds it can answer them\./, 'The home device row does not say unattended questions are routed to it')
  assert.ok(!/Home device:/.test(textOf(labeled(tree, 'Kitchen tablet'))), 'A device that is not the home device is marked as one')
  button(labeled(tree, 'Kitchen tablet'), 'Make this the home device').props.onClick()
  tree = await shown.settle()
  same(shown.writes().at(-1), { action: 'home', id: 'd1' }, 'Make this the home device does not send that device')
  assert.match(textOf(labeled(tree, 'Kitchen tablet')), /Home device:/)
  button(labeled(tree, 'Kitchen tablet'), 'Stop being the home device').props.onClick()
  tree = await shown.settle()
  same(shown.writes().at(-1), { action: 'home', id: '' }, 'Clearing the home device does not send an empty id')
  const away = 'This is done only from home: from the machine Resolute runs on or a device on its home network.'
  const refused = panel({ refuse: { home: away } })
  tree = await refused.settle()
  button(labeled(tree, 'Laptop'), 'Make this the home device').props.onClick()
  tree = await refused.settle()
  assert.equal(textOf(nodes(labeled(tree, 'Laptop')).find(node => node.props.role === 'alert')), away, 'A refused home device is not said beside its row in the daemon\'s words')
  console.log('PASS home: the home device is marked with what it means, any row can be made it or stop being it, and a refusal is said beside that row')
}

async function naming() {
  const labels = []
  const module = harness.load(path.join(harness.src, 'components/PairThisDevice.tsx'), {
    globals: { window: { setInterval: () => 0, clearInterval: () => {}, location: { reload() {} }, localStorage: storage(), indexedDB: fakeIndexedDB(), crypto: nodeCrypto.webcrypto, isSecureContext: true }, navigator: { userAgent: 'Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:131.0) Gecko/20100101 Firefox/131.0' }, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, ...CRYPTO_GLOBALS },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { DaemonError: StubDaemonError, needsToPair: () => true, askToPair: async (...args) => { labels.push(args); sent.push({ action: 'pair', label: args[0] }); return { code: 'ABCD-EFGH', pairing: 'p1' } }, pairingApproved: async () => false },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      './CertificateFingerprint': { default: () => null },
    },
  })
  same(['Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/129.0 Mobile Safari/537.36', 'Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1', 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/129.0 Safari/537.36 Edg/129.0'].map(module.readableName), ['Chrome on Android', 'Safari on iPhone', 'Edge on Windows'], 'The name offered is not readable from the browser')
  const shown = mount(module.default, {})
  let tree = await shown.settle()
  const field = nodes(tree).find(node => node.type === 'input' && node.props.id === 'pair-name')
  assert.ok(field, 'A device asking to pair cannot name itself')
  assert.equal(field.props.value, 'Firefox on Linux', 'The name is not prefilled with something readable')
  assert.equal(field.props.maxLength, 80)
  assert.equal(nodes(tree).filter(node => node.type === 'input').length, 1, 'Asking to pair asks for more than a name')
  assert.ok(!/PIN|--level/.test(textOf(tree)), 'The pairing page speaks of a PIN or a level: ' + textOf(tree))
  field.props.onChange({ target: { value: '   ' } })
  tree = await shown.settle()
  assert.equal(button(tree, 'Request code').props.disabled, true, 'A device can ask with no name')
  nodes(tree).find(node => node.type === 'input' && node.props.id === 'pair-name').props.onChange({ target: { value: '  Kitchen tablet ' } })
  tree = await shown.settle()
  button(tree, 'Request code').props.onClick()
  tree = await settledWhen(shown, drawn => labels.length > 0 && classed(drawn, 'pair__code').length > 0)
  same(labels, [['Kitchen tablet']], 'The name typed is not the only thing sent with the pairing request')
  assert.equal(textOf(classed(tree, 'pair__code')[0]), 'ABCD-EFGH')
  assert.ok(textOf(tree).includes(module.APPROVE_ON_A_SIGNED_IN_DASHBOARD), 'The waiting device is not told to be approved on a signed-in dashboard')
  assert.ok(module.APPROVE_ON_A_SIGNED_IN_DASHBOARD.includes('Settings → Devices') && module.APPROVE_ON_A_SIGNED_IN_DASHBOARD.includes('user password'), 'The approval steps do not name where it is approved and what comes next')
  same(nodes(tree).filter(node => node.type === 'code').map(textOf), [], 'The waiting device is sent to a terminal command')
  console.log('PASS naming: a device asking to pair names itself, prefilled with a readable name, sends only that name, and is told to be approved on a signed-in dashboard, then asked the user password')
}

async function pairingThroughABusyBook() {
  let poll = null
  const refusals = [new StubDaemonError('devices.json is held by something else right now', true), new StubDaemonError('This device is no longer waiting to be paired.', false)]
  const module = harness.load(path.join(harness.src, 'components/PairThisDevice.tsx'), {
    globals: { window: { setInterval: fn => { poll = fn; return 1 }, clearInterval: () => {}, location: { reload() {} } }, navigator: { userAgent: 'Mozilla/5.0 (X11; Linux x86_64) Firefox/131.0' }, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { DaemonError: StubDaemonError, needsToPair: () => true, askToPair: async label => { sent.push({ action: 'pair', label }); return { code: 'ABCD-EFGH', pairing: 'p1' } }, pairingApproved: async () => { throw refusals.shift() } },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      './CertificateFingerprint': { default: () => null },
    },
  })
  const shown = mount(module.default, {})
  let tree = await shown.settle()
  button(tree, 'Request code').props.onClick()
  tree = await settledWhen(shown, () => poll !== null)
  assert.ok(poll, 'The control failed: the page never started waiting for approval')
  poll()
  tree = await shown.settle()
  assert.equal(textOf(classed(tree, 'pair__code')[0] ?? { props: {} }), 'ABCD-EFGH', 'A poll the daemon asked to try again abandoned a pairing that is still waiting')
  assert.equal(textOf(classed(tree, 'refused__body').at(-1) ?? { props: {} }), 'devices.json is held by something else right now', 'A poll the daemon asked to try again said nothing of why, so an error that never clears polls forever in silence')
  poll()
  tree = await shown.settle()
  assert.equal(classed(tree, 'pair__code').length, 0, 'The control failed: a pairing that is gone kept its code on screen')
  console.log('PASS pairingThroughABusyBook: a poll answered "try again" keeps the pairing and says the daemon\'s words, and one answered "gone" ends it')
}

async function listFollowsTheBook() {
  listTimers.length = 0
  const shown = panel()
  let tree = await shown.settle()
  assert.ok(textOf(tree).includes('Waiting: Phone at 192.0.2.40'), 'the control failed: the waiting device is not shown')
  const every = listTimers.filter(timer => timer.ms > 0 && timer.ms <= 10000)
  assert.ok(every.length > 0, 'The devices panel never reads the list again while it is open, so a device that asks for a code, or one removed from elsewhere, is not shown until the page reconnects')
  const book = shown.book()
  book.waiting.push({ label: 'Garage laptop', from: '192.0.2.41', expires_in: 600, code: 'ZZ99-AA11' })
  book.paired = book.paired.filter(row => row.id !== 'd2')
  const reads = shown.asked.filter(fields => fields.action === 'list').length
  every.forEach(timer => timer.run())
  tree = await shown.settle()
  assert.ok(shown.asked.filter(fields => fields.action === 'list').length > reads, 'the timer did not read the list again')
  assert.ok(textOf(tree).includes('Garage laptop at 192.0.2.41'), 'A device that asked for a code while the panel was open is not shown waiting')
  assert.ok(!nodes(tree).some(node => node.props?.['aria-label'] === 'Laptop'), 'A device removed elsewhere is still shown on the panel')
  console.log('PASS listFollowsTheBook: the open devices panel reads the list again on a timer, so a new request and a device removed elsewhere are shown')
}

async function timesInUtc() {
  const shown = panel()
  const tree = await shown.settle()
  const cells = nodes(nodes(tree).find(node => node.type === 'table')).filter(node => node.type === 'tr' && node.props['aria-label'] !== undefined).map(row => nodes(row).filter(node => node.type === 'td').slice(1, 3).map(textOf))
  assert.equal(cells.length, 2, 'the control failed: the approved devices were not drawn')
  assert.ok(cells.flat().every(cell => /UTC|^never$/.test(cell)), 'A device\'s approval or last sign-in is not said in the page\'s UTC words: ' + JSON.stringify(cells))
  assert.equal(cells[0][1], 'never', 'A device that never signed in is not said to have never signed in')
  console.log('PASS timesInUtc: a device says when it was approved and last signed in, in the page\'s own UTC words, and never when it has not')
}

async function aPairedDeviceTurnedAwayIsNotOfferedPairing() {
  for (const paired of [true, false]) {
    const kept = storage()
    if (paired) kept.setItem('resolute.device', 'd_kept_device_secret')
    const window = { location: { hash: '', pathname: '/', search: '' }, history: { replaceState() {} }, localStorage: kept, setTimeout, clearTimeout }
    const fetch = async () => ({ ok: false, status: 403, text: async () => JSON.stringify({ error: 'Resolute is locked down, so this device is not let in from away.' }) })
    const daemon = harness.load(path.join(harness.src, 'daemon.ts'), { globals: { window, fetch, AbortController, Promise, JSON, String, Object, Array, Map, Set, Date, Math, Number }, imports: {} })
    await daemon.authorize().catch(() => {})
    assert.equal(
      daemon.needsToPair(),
      !paired,
      paired ? 'A paired device turned away was offered pairing, which replaces the key it signs in with' : 'The control failed: a browser with no paired device was not offered pairing'
    )
  }
  console.log('PASS aPairedDeviceTurnedAwayIsNotOfferedPairing: a device that keeps a pairing is not offered another; one that keeps none is')
}

async function handover() {
  const asked = []
  let refuse = null
  const reply = async message => {
    asked.push(message)
    if (message.type === 'deploy.targets') {
      return { targets: [
        { id: 'slack', label: 'Slack', destination_asked_for: 'Channel', configured: true },
        { id: 'device:d9', label: 'Phone', destination_asked_for: null, configured: true, hands_over: true },
      ] }
    }
    sent.push(message)
    if (refuse !== null) throw new Error(refuse)
    return { session_id: message.session_id, handed_to: 'Phone' }
  }
  const module = harness.load(path.join(harness.src, 'components/DeployMenu.tsx'), {
    level: 'admin',
    globals: { window: {}, document: { addEventListener() {}, removeEventListener() {}, activeElement: null }, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array },
    imports: {
      react, 'react/jsx-runtime': jsx, '../daemon': { reply },
      '../reachable': { useTimesReached: () => 0 },
      '../changes': { useTimesChanged: () => 0 },
      './Icons': { ChevronIcon: 'chevron' },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  const shown = mount(module.default, { session: 's_42', drivable: true })
  let tree = await shown.settle()
  button(tree, 'Deploy').props.onClick()
  tree = await shown.settle()
  const group = nodes(tree).find(node => node.props['aria-label'] === 'Hand over to a device')
  assert.ok(group, 'The paired devices are not offered in their own group')
  same(nodes(group).filter(node => node.type === 'button').map(textOf), ['Hand over to Phone'], 'A device is not offered under the name it was given')
  assert.ok(!nodes(group).some(node => node.type === 'button' && textOf(node).includes('Slack')), 'A platform is drawn among the devices')
  const outside = nodes(tree).filter(node => node.type === 'button' && node.props.role === 'menuitem' && !nodes(group).includes(node)).map(textOf)
  same(outside, ['Slack'], 'A device is drawn among the platforms as well: ' + JSON.stringify(outside))
  button(group, 'Hand over to Phone').props.onClick()
  tree = await shown.settle()
  same(asked.filter(message => message.type === 'deploy'), [{ type: 'deploy', session_id: 's_42', platform: 'device:d9' }], 'The hand-over does not send the device as the platform')
  assert.ok(nodes(tree).some(node => textOf(node) === 'Handed over to Phone. Questions now go to that device.'), 'The page does not say plainly that the questions now go to that device')
  refuse = 'This device is paired at read, and handing a session over needs write.'
  button(nodes(tree).find(node => node.props['aria-label'] === 'Hand over to a device'), 'Hand over to Phone').props.onClick()
  tree = await shown.settle()
  assert.ok(nodes(tree).some(node => textOf(node) === refuse), 'A refused hand-over is not said in the daemon\'s words')
  refuse = null
  const deploys = () => asked.filter(message => message.type === 'deploy').length
  const watching = mount(module.default, { session: 's_42', drivable: false, watching: true })
  tree = await watching.settle()
  button(tree, 'Deploy').props.onClick()
  tree = await watching.settle()
  const chat = nodes(tree).find(node => node.type === 'button' && node.props.role === 'menuitem' && textOf(node).includes('Slack'))
  assert.ok(chat && !chat.props.disabled, 'A page that only watches is not offered to send the conversation to a chat, though the daemon lets a watching page do that')
  const handOff = nodes(nodes(tree).find(node => node.props['aria-label'] === 'Hand over to a device')).find(node => node.type === 'button' && textOf(node) === 'Hand over to Phone')
  assert.ok(handOff.props.disabled === true && String(handOff.props.title ?? '').includes('interactive control'), 'A page that only watches is offered a hand-over, or is not told it needs control: ' + JSON.stringify({ disabled: handOff.props.disabled, title: handOff.props.title }))
  chat.props.onClick()
  tree = await watching.settle()
  const field = nodes(tree).find(node => node.type === 'input')
  field.props.onChange({ target: { value: '#general' } })
  tree = await watching.settle()
  const before = deploys()
  const sendIt = nodes(tree).find(node => node.type === 'button' && /send/i.test(textOf(node)) && !textOf(node).includes('Hand'))
  assert.ok(sendIt && !sendIt.props.disabled, 'A page that only watches cannot press send for a chat: ' + JSON.stringify(sendIt && sendIt.props.disabled))
  sendIt.props.onClick()
  tree = await watching.settle()
  assert.equal(deploys(), before + 1, 'A page that only watches did not send the conversation to the chat')
  console.log('PASS handover: paired devices are offered in their own group under their names, the hand-over sends device:<id>, the page says the questions now go there, and a page that only watches may send to a chat but is told a hand-over needs control')
}

async function newNetwork() {
  let watcher = null
  const asked = []
  let answer = { locked_down: true }
  const devices = async fields => {
    asked.push(fields)
    sent.push(fields)
    if (typeof answer === 'string') throw new Error(answer)
    return answer
  }
  const LOCKED_DOWN_SAID = 'Resolute is locked down. Every device away from home is suspended.'
  const module = harness.load(path.join(harness.src, 'components/NewNetworkAlert.tsx'), {
    level: 'admin',
    globals: { window: {}, JSON, String, Promise, Object, Array },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { devices, thisDevice: () => 'd_mine', watch: fn => { watcher = fn; return () => { watcher = null } } },
      './SettingsDevices': { LOCKED_DOWN_SAID },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  const shown = mount(module.default, {})
  let tree = await shown.settle()
  assert.ok(typeof watcher === 'function', 'The alert never listens for the frame')
  const alerts = () => nodes(tree).filter(node => node.props.role === 'alert')
  assert.equal(alerts().length, 0, 'An alert is drawn before any device was seen')
  watcher({ type: 'device.seen', device: 'd_mine', label: 'This phone', network: '100.64.9.0/24' })
  tree = await shown.settle()
  assert.equal(alerts().length, 0, 'The page alerts about its own device signing in')
  const frame = { type: 'device.seen', device: 'd7', label: 'Phone', network: '100.64.3.0/24' }
  watcher(frame)
  watcher(frame)
  tree = await shown.settle()
  same(alerts().map(textOf).map(text => text.replace(/Lock downDismiss$/, '')), ['Phone signed in from a new network: 100.64.3.0/24. Not you? Lock down.'], 'The alert does not name the device and its network once')
  button(alerts()[0], 'Dismiss').props.onClick()
  tree = await shown.settle()
  assert.equal(alerts().length, 0, 'Dismiss does not remove the alert')
  same(asked, [], 'Dismiss sent something to the daemon')
  watcher(frame)
  tree = await shown.settle()
  button(alerts()[0], 'Lock down').props.onClick()
  tree = await shown.settle()
  same(asked, [{ action: 'lockdown' }], 'Lock down does not send the lockdown')
  assert.equal(alerts().length, 0, 'The alert stays after the lockdown it asked for holds')
  assert.equal(textOf(nodes(tree).find(node => node.props.role === 'status')), LOCKED_DOWN_SAID, 'The lockdown is not said')
  answer = 'This device is paired at read, and locking down needs read.'
  watcher({ type: 'device.seen', device: 'd8', label: 'Laptop', network: 'home' })
  tree = await shown.settle()
  button(alerts()[0], 'Lock down').props.onClick()
  tree = await shown.settle()
  assert.ok(alerts().some(node => textOf(node).startsWith(answer)), 'A refused lockdown is not said in the daemon\'s words')
  console.log('PASS newNetwork: a device seen on a new network is named with its network once, its own device is ignored, Dismiss removes it, Lock down sends the lockdown and says it holds, and a refusal is said')
}

async function liftUnsaid() {
  for (const [answer, lifted] of [[{ locked_down: false }, true], [{}, false]]) {
    const shown = panel({ lockedDown: true, answers: { lift: answer } })
    let tree = await shown.settle()
    nodes(labeled(tree, 'Lockdown')).find(node => node.type === 'input' && node.props.type === 'password').props.onChange({ target: { value: 'correct horse battery' } })
    tree = await shown.settle()
    button(labeled(tree, 'Lockdown'), 'Lift the lockdown').props.onClick()
    tree = await shown.settle()
    const said = textOf(labeled(tree, 'Lockdown'))
    if (lifted) assert.ok(said.includes('The lockdown is lifted.'), 'the control failed: a lift the daemon answered with locked_down false is not said to be lifted: ' + said)
    else assert.ok(!said.includes('The lockdown is lifted.') && said.includes('Lift not confirmed; treated as locked down.'), 'A lift whose answer carries no locked_down field is said to have lifted the lockdown: ' + said)
  }
  console.log('PASS liftUnsaid: a lift is said to have lifted the lockdown only when the daemon answers locked_down false, and an answer without the field leaves the lockdown standing on the page')
}

async function sameNamedDevices() {
  const handed = []
  const reply = async message => {
    if (message.type === 'deploy.targets') return { targets: [
      { id: 'device:4f2a9c01', label: 'Chrome on Linux', configured: true, hands_over: true },
      { id: 'device:b7e1d302', label: 'Chrome on Linux', configured: true, hands_over: true },
      { id: 'device:c3d4e5f6', label: 'Phone', configured: true, hands_over: true },
    ] }
    sent.push(message)
    handed.push(message)
    return { session_id: message.session_id, handed_to: 'Chrome on Linux' }
  }
  const module = harness.load(path.join(harness.src, 'components/DeployMenu.tsx'), {
    level: 'admin',
    globals: { window: {}, document: { addEventListener() {}, removeEventListener() {}, activeElement: null }, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array },
    imports: {
      react, 'react/jsx-runtime': jsx, '../daemon': { reply },
      '../reachable': { useTimesReached: () => 0 },
      '../changes': { useTimesChanged: () => 0 },
      './Icons': { ChevronIcon: 'chevron' },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  const shown = mount(module.default, { session: 's_42', drivable: true })
  let tree = await shown.settle()
  button(tree, 'Deploy').props.onClick()
  tree = await shown.settle()
  const group = nodes(tree).find(node => node.props['aria-label'] === 'Hand over to a device')
  const rows = nodes(group).filter(node => node.type === 'button').map(textOf)
  assert.equal(rows.length, 3, 'the control failed: the three paired devices are not all offered: ' + JSON.stringify(rows))
  assert.equal(new Set(rows).size, 3, 'two paired browsers with the same name are offered as identical rows, so the operator cannot tell which one gets the session: ' + JSON.stringify(rows))
  assert.ok(rows.includes('Hand over to Chrome on Linux (device 4f2a9c01)') && rows.includes('Hand over to Chrome on Linux (device b7e1d302)'), 'the two same-named browsers are not told apart by their device id, the id the Devices list and `resolute devices` show: ' + JSON.stringify(rows))
  assert.ok(rows.includes('Hand over to Phone'), 'a device whose name is unique is given an id it does not need: ' + JSON.stringify(rows))
  button(group, 'Hand over to Chrome on Linux (device b7e1d302)').props.onClick()
  await shown.settle()
  same(handed, [{ type: 'deploy', session_id: 's_42', platform: 'device:b7e1d302' }], 'the row named for one browser hands the session to another')
  console.log('PASS sameNamedDevices: two paired devices with the same name are offered with their device ids; a unique name stays plain')
}

const cases = { migrationNotice, liftUnsaid, aPairedDeviceTurnedAwayIsNotOfferedPairing, pairingThroughABusyBook, timesInUtc, lastActionWords, listFollowsTheBook, approving, noLevelsNoPins, removing, lockdown, naming, openLocked, home, handover, newNetwork, sameNamedDevices }
Promise.resolve().then(() => cases[process.argv[2]]()).catch(error => { console.error(error); process.exitCode = 1 })
