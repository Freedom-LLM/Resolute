const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')

const jsx = { jsx: (type, props) => ({ type, props }), jsxs: (type, props) => ({ type, props }) }
const snapshotOnly = { useSyncExternalStore: (subscribe, snapshot) => snapshot() }

function fieldsAnswering(answer) {
  const sent = []
  const fields = harness.load(path.join(harness.src, 'components/SettingsFields.ts'), { imports: { '../daemon': { reply: async request => { sent.push(request); return answer(request) } } } })
  const notice = harness.load(path.join(harness.src, 'components/RestartNotice.tsx'), { imports: { react: snapshotOnly, 'react/jsx-runtime': jsx, './SettingsFields': fields } })
  return { fields, notice, sent }
}

const PANEL_GLOBALS = {
  window: { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {}, dispatchEvent() {}, localStorage: { getItem: () => null, setItem() {}, removeItem() {} }, location: { hash: '', pathname: '/', search: '' } },
  document: { addEventListener() {}, removeEventListener() {}, activeElement: null },
  navigator: { userAgent: 'Mozilla/5.0 (X11; Linux x86_64) Firefox/131.0' },
  Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, Error, Intl, TextEncoder,
}

const none = name => ({ default: { [name]: () => null }[name] })

const PANEL_SECTIONS = {
  './SettingsBackups': none('SettingsBackups'), './SettingsUpdates': none('SettingsUpdates'), './SettingsGeneral': none('SettingsGeneral'),
  './SettingsLimits': none('SettingsLimits'), './SettingsIdentity': none('SettingsIdentity'), './SmartHomeDevices': none('SmartHomeDevices'),
  './SettingsUserPassword': none('SettingsUserPassword'), './SettingsDevices': none('SettingsDevices'), './SettingsAgents': none('SettingsAgents'),
  './SettingsMcp': none('SettingsMcp'), './SettingsConfigurations': none('SettingsConfigurations'), './SettingsProviders': none('SettingsProviders'),
  './decideAsk': harness.placeholders(path.join(harness.src, 'components/decideAsk.ts'), { usePageGrantsForTheSession: () => true, usePageLevel: () => 'admin' }),
}

const PANEL_PROPS = { onDirty() {}, onSave() {}, onCancel() {} }

const cases = {
  states: async () => {
    const key = 'platforms.telegram.token'
    const { fields, notice } = fieldsAnswering(() => ({ revision: 2, daemon_restart: true, restart: { state: 'scheduled', at: 1 } }))
    let told = 0
    fields.onRestartWaits(() => { told++ })
    await fields.writeSecrets({ [key]: 'a new token' }, {})
    const beside = () => notice.default({ setting: key })
    assert.equal(told, 1, 'one save told the page about its restart a number of times other than once')
    assert.equal(beside().props.children, 'Saved. The daemon restarts in a few seconds.', 'a scheduled restart is not said as one')
    assert.equal(beside().props.role, 'status', 'the notice is not read aloud as a status')
    assert.equal(notice.default({ setting: 'platforms.discord.token' }), null, 'the control failed: a field that was not saved shows a notice')
    const now = 1795930000000
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'scheduled', at: now / 1000 + 5, waiting_for: [] })
    assert.equal(fields.restartExpected(now), false, 'a restart scheduled for later is taken as under way')
    assert.equal(fields.restartExpected(now + 6000), true, 'a restart whose time has passed is not taken as under way')
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'waiting', waiting_for: [{ session: 's_1' }] })
    assert.equal(fields.restartExpected(now + 6000), false, 'a restart that waits for a turn is taken as under way')
    assert.equal(fields.restartPlanned(), true, 'the control failed: a waiting restart is not held as planned')
    const pushed = []
    for (const [message, says] of [
      [{ type: 'daemon.restart', state: 'waiting', waiting_for: [{ session: 's_7f2', agent: 'scout' }] }, 'Saved. The daemon restarts when scout finishes its turn.'],
      [{ type: 'daemon.restart', state: 'waiting', waiting_for: [{ session: 's_7f2' }] }, 'Saved. The daemon restarts when s_7f2 finishes its turn.'],
      [{ type: 'daemon.restart', state: 'waiting', waiting_for: [{ session: 's_7f2', agent: 'scout' }, { session: 's_9a1' }] }, 'Saved. The daemon restarts when scout and s_9a1 finish their turns.'],
      [{ type: 'daemon.restart', state: 'waiting', waiting_for: [], why: 'a backup is in progress' }, 'Saved. The daemon restarts once this clears: a backup is in progress.'],
      [{ type: 'daemon.restart', state: 'restarting', waiting_for: [] }, 'Restarting…'],
    ]) {
      fields.heardDaemonRestart(message)
      assert.equal(beside().props.children, says, 'the notice does not follow the daemon: ' + JSON.stringify(message))
      pushed.push(message.state)
    }
    const before = told
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'restarting', waiting_for: [] })
    assert.equal(told, before, 'a push that changes nothing told the page again')
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'sideways' })
    assert.equal(beside().props.children, 'Restarting…', 'a push in a state the contract does not name replaced what the page knew')
    fields.restartDidNotHappen()
    assert.equal(beside().props.children, 'Saved. Takes effect when the daemon restarts.', 'a restart the daemon announced and never made is still said as under way')
    fields.forgetRestarts()
    assert.equal(beside(), null, 'the notices are still shown after the page reached the restarted daemon')
    console.log('PASS states: scheduled, waiting on a named agent, a session, several, a backup, and restarting are each said; the notice is a status; it clears on the next open (' + pushed.join(', ') + ')')
  },

  olddaemon: async () => {
    const key = 'platforms.slack.token'
    const { fields, notice } = fieldsAnswering(() => ({ revision: 2, daemon_restart: true }))
    await fields.writeSecrets({ [key]: 'a new token' }, {})
    assert.equal(notice.default({ setting: key }).props.children, 'Saved. Takes effect when the daemon restarts.', 'a daemon that does not restart by itself is said to restart in a few seconds')
    const plain = fieldsAnswering(() => ({ revision: 2, daemon_restart: false }))
    await plain.fields.writeSettings({ 'operator.name': 'Ana' }, { 'operator.name': '' }).catch(() => {})
    assert.equal(plain.notice.default({ setting: 'operator.name' }), null, 'a key that applies at once shows a restart notice')
    console.log('PASS olddaemon: a save reply without a restart plan keeps the plain notice, and a key that applies at once shows nothing')
  },

  failedrestart: async () => {
    const key = 'platforms.telegram.token'
    const { fields, notice } = fieldsAnswering(() => ({ revision: 2, daemon_restart: true, restart: { state: 'scheduled', at: 1 } }))
    await fields.writeSecrets({ [key]: 'a new token' }, {})
    const words = node => node === null || node === undefined || typeof node === 'boolean' ? '' : typeof node === 'string' ? node : Array.isArray(node) ? node.map(words).join('') : words(node.props?.children)
    const why = 'The restart helper could not be started (no such file). Automatic retries have stopped; inspect restart.log and run `resolute daemon restart`.'
    const plain = 'The restart waits: a backup is in progress'
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'waiting', waiting_for: [], why: plain })
    assert.equal(words(notice.default({ setting: key })), 'Saved. The daemon restarts once this clears: ' + plain + '.', 'the control failed: a waiting restart is said as a failed one')
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'restarting', waiting_for: [] })
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'waiting', waiting_for: [], why })
    const drawn = notice.default({ setting: key })
    assert.equal(words(drawn), 'Saved. The automatic restart did not happen: ' + why.replace(/`/g, '').replace(/\.$/, '') + '.', 'a restart that failed after "restarting" is not said as failed, with its reason: ' + words(drawn))
    assert.ok(JSON.stringify(drawn).includes('"type":"code"'), 'the repair command in the reason is not drawn as code')
    assert.equal(drawn.props.role, 'status')
    assert.equal(fields.restartExpected(), false, 'a failed restart is still taken as under way')
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'waiting', waiting_for: [], why: why + ' Still.' })
    assert.ok(words(notice.default({ setting: key })).startsWith('Saved. The automatic restart did not happen:'), 'a later waiting push forgets that the restart failed')
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'scheduled', waiting_for: [], at: 2 })
    assert.equal(words(notice.default({ setting: key })), 'Saved. The daemon restarts in a few seconds.', 'a new schedule after the failure still says it failed')
    console.log('PASS failedrestart: a restart that fails after "restarting" is said as failed with its reason and its repair drawn as code, stays said through later waiting pushes, and a new schedule clears it; an ordinary wait is not called a failure')
  },

  mcpslots: async () => {
    const { react, jsx: renderJsx, nodes, textOf, mount } = require('./render.cjs')
    const sent = []
    const stub = {
      reply: async request => {
        sent.push(request)
        if (request.type === 'mcp.network') return { network_enabled: false, network_running: false, network_held_reason: null, plain_enabled: false, slots: 2, reservations: [], available_network: 2, pending_addresses: [], trusted: [] }
        if (request.type === 'settings') return { settings: [{ key: 'mcp_server.slots', value: 2 }] }
        if (request.type === 'setting.set') return { revision: 5, daemon_restart: true, restart: { state: 'scheduled', at: 1 } }
        return {}
      },
      watch: () => () => {},
    }
    const fields = harness.load(path.join(harness.src, 'components/SettingsFields.ts'), { imports: { '../daemon': stub } })
    const notice = harness.load(path.join(harness.src, 'components/RestartNotice.tsx'), { imports: { react, 'react/jsx-runtime': renderJsx, './SettingsFields': fields } })
    const page = harness.load(path.join(harness.src, 'components/SettingsMcp.tsx'), {
      level: 'admin',
      globals: { window: { setTimeout, clearTimeout }, String, Array, JSON, Promise, Object, Number, Set, Map, Error },
      imports: { react, 'react/jsx-runtime': renderJsx, '../daemon': stub, '../reachable': { useTimesReached: () => 0 }, '../submitOnce': { useSubmitOnce: () => work => work }, './SettingsFields': fields, './RestartNotice': notice },
    })
    const view = mount(page.default, {})
    let tree = await view.settle()
    const select = nodes(tree).find(node => node.type === 'select' && node.props['aria-label'] === 'Network places')
    assert.ok(select, 'the MCP page draws no Network places choice: ' + textOf(tree).slice(0, 200))
    assert.ok(!textOf(tree).includes('The daemon restarts'), 'the control failed: a restart notice shows before anything was saved')
    select.props.onChange({ target: { value: '4' } })
    tree = await view.settle()
    assert.ok(sent.some(request => request.type === 'setting.set' && request.key === 'mcp_server.slots' && request.value === '4'), 'the slot count was not saved')
    assert.ok(textOf(tree).includes('Saved. The daemon restarts in a few seconds.'), 'a slot count the daemon restarts for is saved with no restart notice beside it: ' + textOf(tree).slice(0, 400))
    console.log('PASS mcpslots: the MCP slot count, which the daemon restarts for, says beside the field that the daemon restarts in a few seconds')
  },

  sectionafterlock: async () => {
    const render = require('./render.cjs')
    const panel = () => {
      const stub = { reply: async () => ({}), watch: () => () => {} }
      const fields = harness.load(path.join(harness.src, 'components/SettingsFields.ts'), { imports: { '../daemon': stub } })
      return harness.load(path.join(harness.src, 'components/SettingsPanel.tsx'), { level: 'admin', globals: PANEL_GLOBALS, imports: { react: render.react, 'react/jsx-runtime': render.jsx, './SettingsFields': fields, '../daemon': stub, ...PANEL_SECTIONS } })
    }
    const open = tree => render.nodes(tree).filter(node => node.type === 'button' && node.props['aria-current'] === 'true').map(render.textOf)
    const page = panel()
    let tree = await render.mount(page.default, PANEL_PROPS).settle()
    assert.deepEqual(open(tree), ['General'], 'the control failed: Settings does not open on General')
    render.nodes(tree).find(node => node.type === 'button' && render.textOf(node) === 'Configurations').props.onClick()
    tree = await render.mount(page.default, PANEL_PROPS).settle()
    assert.deepEqual(open(tree), ['Configurations'], 'Settings drawn again after the lock screen (or Cancel) does not reopen on the section that was open: ' + JSON.stringify(open(tree)))
    const fresh = await render.mount(panel().default, PANEL_PROPS).settle()
    assert.deepEqual(open(fresh), ['General'], 'the control failed: a page loaded afresh does not open Settings on General')
    console.log('PASS sectionafterlock: Settings drawn again in the same page, as after the lock screen or Cancel, reopens on the section that was open; a page loaded afresh opens on General')
  },

  unsavedbeforerestart: async () => {
    const render = require('./render.cjs')
    const stub = { reply: async () => ({}), watch: () => () => {} }
    const fields = harness.load(path.join(harness.src, 'components/SettingsFields.ts'), { imports: { '../daemon': stub } })
    const draft = harness.load(path.join(harness.src, 'components/SettingsDraft.tsx'), { imports: { react: render.react, 'react/jsx-runtime': render.jsx } })
    let edited = true
    const editing = { default: function SettingsGeneral() { const { register } = draft.useDraft(); render.react.useEffect(() => register(async () => {}, () => edited), [register]); return null } }
    const page = harness.load(path.join(harness.src, 'components/SettingsPanel.tsx'), { level: 'admin', globals: PANEL_GLOBALS, imports: { react: render.react, 'react/jsx-runtime': render.jsx, './SettingsFields': fields, '../daemon': stub, ...PANEL_SECTIONS, './SettingsGeneral': editing, './SettingsDraft': draft } })
    const bar = tree => render.classed(tree, 'settings__foot').map(render.textOf).join(' ')
    const warning = 'Save them now: edits not saved are lost when the daemon restarts.'
    const mounted = render.mount(page.default, PANEL_PROPS)
    let tree = await mounted.settle()
    assert.ok(bar(tree).includes('Unsaved changes'), 'the control failed: an edited section does not make the save bar say Unsaved changes: ' + bar(tree))
    assert.ok(!bar(tree).includes(warning), 'the save bar warns of a restart while none is planned: ' + bar(tree))
    const now = Math.floor(Date.now() / 1000)
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'scheduled', at: now + 5, waiting_for: [] })
    tree = await mounted.settle()
    assert.ok(bar(tree).includes('Unsaved changes') && bar(tree).includes(warning), 'unsaved edits while a restart is scheduled are not said to be lost when the daemon restarts: ' + bar(tree))
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'waiting', waiting_for: [{ session: 's_1', agent: 'scout' }] })
    tree = await mounted.settle()
    assert.ok(bar(tree).includes(warning), 'unsaved edits while a restart waits for a turn are not said to be lost: ' + bar(tree))
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'restarting', waiting_for: [] })
    tree = await mounted.settle()
    assert.ok(!bar(tree).includes(warning), 'the save bar still asks for a save while the daemon is already restarting: ' + bar(tree))
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'waiting', waiting_for: [], why: 'The restart was started but this daemon is still running.' })
    tree = await mounted.settle()
    assert.equal(fields.restartNow().failed, true, 'the control failed: a waiting push after restarting is not held as a failed restart')
    assert.ok(!bar(tree).includes(warning), 'the save bar says edits are lost at a restart that failed and will not come by itself: ' + bar(tree))
    fields.heardDaemonRestart({ type: 'daemon.restart', state: 'scheduled', at: now + 5, waiting_for: [] })
    edited = false
    tree = await mounted.settle()
    assert.ok(!bar(tree).includes(warning), 'the control failed: the warning shows with nothing unsaved: ' + bar(tree))
    console.log('PASS unsavedbeforerestart: while a restart is scheduled or waits for a turn the save bar says unsaved edits are lost when the daemon restarts; not with no restart, not while restarting, not after a failed restart, not with nothing unsaved')
  },

  light: async () => {
    const light = harness.load(path.join(harness.src, 'components/ConnectionStatus.tsx'), { imports: { 'react/jsx-runtime': jsx } })
    const drawn = light.default({ state: 'restarting', why: 'The daemon is restarting after a saved setting. This page reconnects by itself.' })
    const words = JSON.stringify(drawn)
    assert.equal(drawn.props['data-connection'], 'restarting', 'the light does not carry the restarting state')
    assert.ok(words.includes('"Restarting"'), 'the light does not say Restarting: ' + words)
    assert.ok(!words.includes('Disconnected'), 'a restarting daemon is said to be disconnected: ' + words)
    assert.ok(drawn.props.className.includes('status--restarting'), 'the light is not drawn in its restarting style')
    const css = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
    assert.ok(css.includes('.status--restarting .status__mark'), 'no style draws the restarting light')
    console.log('PASS light: the connection light says Restarting, not Disconnected, while the daemon restarts')
  },
}

Promise.resolve().then(() => {
  const name = process.argv[2]
  assert.ok(name in cases, 'name a case: ' + Object.keys(cases).join(', '))
  return cases[name]()
}).catch(error => { console.error(error); process.exitCode = 1 })
