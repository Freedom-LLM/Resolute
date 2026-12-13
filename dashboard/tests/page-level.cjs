const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

function page(file, level, props = {}, options = {}) {
  const sent = []
  let held = level
  let readCount = 0
  let reached = 0
  const daemon = harness.placeholders(path.join(harness.src, 'daemon.ts'), {
    DaemonError: Error,
    thisDevice: () => 'paired',
    devices: async () => { readCount += 1; return options.devices ? options.devices(held) : { this_page: { level: held } } },
    watch: () => () => {},
    call: async request => { sent.push(request); return [] },
    reply: async request => {
      sent.push(request)
      if (options.reply) return options.reply(request)
      return {
        chosen: 'local/sample', models: [{ id: 'local/sample', name: 'Local sample', backend: 'custom', window: 1000 }], problems: [],
        settings: (request.keys ?? []).map(key => ({ key, value: key === 'workspace' ? '/work/project' : key === 'backup.folder' ? '/work/copies' : key === 'backup.keep' ? 7 : key === 'backup.days' ? ['every'] : '' })),
        sessions: [], unreadable: [], marks_unread: null, agents: [], modes: [], projects: [], permissions: [], events: [], more: false,
        enabled: true, space_used: 1,
      }
    },
  })
  const loaded = new Map()
  const module = harness.load(path.join(harness.src, 'components/' + file), {
    loaded,
    expose: options.expose ?? '',
    globals: {
      window: { location: { href: 'https://page.example.test/' }, setTimeout, clearTimeout, requestAnimationFrame() {}, cancelAnimationFrame() {}, addEventListener() {}, removeEventListener() {}, matchMedia: () => ({ matches: false }), innerWidth: 1200, innerHeight: 900, localStorage: { getItem: () => null, setItem() {}, removeItem() {} } },
      document: { addEventListener() {}, removeEventListener() {}, activeElement: null },
    },
    imports: {
      react: { ...react, useLayoutEffect: react.useEffect }, 'react/jsx-runtime': jsx,
      '../daemon': daemon, './daemon': daemon,
      '../reachable': { useTimesReached: () => reached }, '../changes': { useTimesChanged: () => 0 },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      'react-dom': { createPortal: node => node },
      ...(options.imports ?? {}),
    },
  })
  const scope = loaded.get(path.join(harness.src, 'components/PageActions.tsx'))?.PageLevelScope
  const root = scope ? () => jsx.jsx(scope, { children: jsx.jsx(module.default, props) }) : module.default
  return {
    shown: mount(root, props), sent, reads: () => readCount, reconnect: () => { reached += 1 },
    level(next) {
      held = next
      const levels = loaded.get(path.join(harness.src, 'components/pageLevel.ts'))
      if (levels) levels.pageLevelChanged()
    },
  }
}
const buttons = tree => nodes(tree).filter(node => node.type === 'button')
const button = (tree, text) => buttons(tree).find(node => textOf(node).trim() === text)
function refused(control, needed) {
  assert.ok(control, 'the control is absent, so its hover reason cannot be checked')
  assert.equal(control.props.disabled, true, textOf(control) + ' is offered below ' + needed)
  assert.match(String(control.props.title ?? ''), new RegExp(needed), 'the hover does not name the required level')
  if (needed === 'Admin') assert.match(String(control.props.title ?? ''), /on the machine/, 'the hover says Admin is needed and not how to get it done, so a page away from home is left with no way forward: ' + control.props.title)
}
const railProps = {
  theme: 'dark', onToggleTheme() {}, themeUnkept: '', themeUnread: '', onRailInteract() {}, onOpenSettings() {},
  onNewSession: async () => {}, connection: 'connected', connectionWhy: null, session: null, onAttach() {}, attachFailed: null,
  onOpenChronicle() {}, onViewLog() {}, onRemoved() {}, chronicleOpen: false, onOpenPlugins() {}, pluginsOpen: false, onOpenSkills() {}, skillsOpen: false,
  onOpenProjects() {}, projectsOpen: false,
}
async function model() {
  for (const level of ['read', 'write', 'admin']) {
    const held = page('ModelSelect.tsx', level, { chosen: 'local/sample', onChoose() {} })
    const tree = await held.shown.settle()
    const control = buttons(tree).find(node => node.props['aria-haspopup'] === 'menu')
    if (level !== 'admin') refused(control, 'Admin')
    else assert.ok(control && !control.props.disabled, 'Admin cannot choose the starting model')
  }
}
async function backup(which) {
  for (const level of ['read', 'write', 'admin']) {
    const held = page('SettingsBackups.tsx', level)
    let tree = await held.shown.settle()
    const password = nodes(tree).find(node => node.type === 'input' && node.props.type === 'password')
    password.props.onChange({ target: { value: 'typed password' } }); tree = await held.shown.settle()
    const control = button(tree, which === 'now' ? 'Back up now' : 'Save backup settings')
    if (level !== 'admin') {
      refused(control, 'Admin')
      await control.props.onClick()
      assert.equal(held.sent.filter(row => ['backup.now', 'backup.configure'].includes(row.type)).length, 0, 'a lower level sent a backup mutation')
    } else assert.ok(control && !control.props.disabled, 'Admin cannot operate backups')
  }
}
async function newSession() {
  const held = page('Rail.tsx', 'read', railProps)
  refused(button(await held.shown.settle(), 'New session'), 'Write')
  held.level('write')
  assert.ok(!button(await held.shown.settle(), 'New session').props.disabled, 'Write cannot start work')
}
async function start() {
  let started = 0
  const held = page('Rail.tsx', 'write', { ...railProps, onNewSession: () => { started += 1 } })
  let tree = await held.shown.settle()
  assert.ok(!button(tree, 'New session').props.disabled, 'the Write control has no New session')
  await button(tree, 'New session').props.onClick()
  assert.equal(started, 1, 'the control failed: New session at Write did nothing')
  held.level('read')
  tree = await held.shown.settle()
  const control = button(tree, 'New session')
  refused(control, 'Write')
  await control.props.onClick()
  assert.equal(started, 1, 'a page demoted to Read opened a new session')
}
async function send(which = 'Send') {
  const held = page('Canvas.tsx', 'read', {
    session: 'live', connection: 'connected', drivable: true, refused: null, attachedState: 'awaiting_input', model: 'local/sample',
    onChooseModel() {}, injection: null, ask: null, settledElsewhere: null, queuedBehind: null, onAnswering() {}, onAnswered() {}, onOpenOverlay() {},
  })
  const tree = await held.shown.settle()
  const control = buttons(tree).find(node => node.props['aria-label'] === which)
  refused(control, 'Write')
  const typing = nodes(tree).find(node => node.type === 'textarea' && node.props.className?.includes('composer__input'))
  assert.ok(typing?.props.disabled, 'a Read page offers a writable composer')
  assert.match(textOf(tree), /watch|Read/i)
}
async function menu(label) {
  const held = page('SessionMenu.tsx', 'read', {
    session: { id: 'live', label: 'Live session', running: true, state: 'awaiting_input', pinned: false, project: '/work/project' },
    onViewLog() {}, onChanged() {},
  })
  let tree = await held.shown.settle()
  buttons(tree).find(node => node.props['aria-haspopup'] === 'menu').props.onClick()
  tree = await held.shown.settle()
  const control = button(tree, label)
  refused(control, 'Write')
  await control.props.onClick()
  assert.equal(held.sent.filter(row => ['session.pin', 'session.rename', 'end', 'kill'].includes(row.type)).length, 0, 'a Read menu sent a write action')
  assert.ok(!button(tree, 'View log').props.disabled, 'a Read page lost log access')
}
async function ask(kind, level = 'write') {
  const held = page('PermissionAsk.tsx', level, {
    ask: { callId: 'call', tool: 'Bash', grantScope: 'write:project', facts: [], details: [], kind, confirm: false }, refused: null,
    pageLevel: level, onAnswer() {},
  })
  const tree = await held.shown.settle()
  const once = buttons(tree).find(node => /Allow once|Lift the filter/.test(textOf(node)))
  assert.ok(!once, 'a page below the required level offers a widening or write answer')
  assert.match(textOf(tree), new RegExp(kind === 'single' ? 'Write' : 'Admin'), 'the ask does not name who may approve it')
  assert.ok(button(tree, 'Deny') || button(tree, 'Leave the tool blocked'), 'a lower level cannot deny')
}
async function sessionFolder() {
  const answered = []
  const offered = async folderScope => {
    const held = page('PermissionAsk.tsx', 'admin', {
      ask: { callId: 'call', tool: 'Write', grantScope: 'write:./src/a.txt', folderScope, facts: [], details: [], kind: 'single', confirm: false }, refused: null,
      pageLevel: 'admin', onAnswer(answer) { answered.push(answer) },
    })
    return held.shown.settle()
  }
  let tree = await offered('write:./src/*')
  const session = buttons(tree).find(node => /this session/.test(textOf(node)) && !/folder/.test(textOf(node)))
  const folder = buttons(tree).find(node => /folder/.test(textOf(node)))
  assert.ok(session, 'the control failed: an Admin page offers no session answer')
  assert.ok(folder, 'an ask that carries a folder scope offers no folder answer')
  assert.ok(textOf(tree).includes('write:./src/a.txt') && textOf(tree).includes('write:./src/*'), 'the ask does not show both scopes it can keep: ' + textOf(tree))
  await folder.props.onClick()
  await session.props.onClick()
  assert.deepEqual(answered, ['folder', 'session'], 'the folder and session answers are not sent as themselves: ' + JSON.stringify(answered))
  tree = await offered('')
  assert.ok(!buttons(tree).some(node => /folder/.test(textOf(node))), 'an ask with no folder scope offers a folder answer')
  assert.ok(buttons(tree).some(node => /this session/.test(textOf(node))), 'the control failed: the session answer went with the folder')
}
async function link() {
  const held = page('Markdown.tsx', 'read', { text: '[Trusted label](http://10.0.0.8:8080/private)\n\n[Mail](mailto:reader@example.test)' })
  const tree = await held.shown.settle()
  const links = nodes(tree).filter(node => node.type === 'a')
  assert.equal(links.length, 2, 'the link controls did not render')
  assert.equal(links[0].props.title, '10.0.0.8:8080', 'a misleading label hides the link host on hover')
  assert.equal(links[1].props.title, 'example.test', 'the mail link does not name its destination domain')
  assert.equal(links[0].props.target, '_blank')
  assert.equal(links[0].props.rel, 'noreferrer')
}
async function deploy() {
  const held = page('DeployMenu.tsx', 'write', { session: 'live', drivable: true }, { reply: request => request.type === 'deploy.targets' ? { targets: [{ id: 'slack', label: 'Slack', destination_asked_for: 'Channel', configured: true }] } : {} })
  let tree = await held.shown.settle()
  button(tree, 'Deploy').props.onClick()
  tree = await held.shown.settle()
  button(tree, 'Slack').props.onClick()
  tree = await held.shown.settle()
  const input = nodes(tree).find(node => node.type === 'input' && node.props.id === 'deploy-destination')
  refused(input, 'Admin')
  input.props.onChange({ target: { value: 'general' } })
  await held.shown.settle()
  input.props.onKeyDown({ key: 'Enter', preventDefault() {} })
  await held.shown.settle()
  assert.equal(held.sent.filter(row => row.type === 'deploy').length, 0, 'a Write page deploys to an external platform through Enter')
}
async function folder() {
  let made = 0
  const held = page('NoteBrowser.tsx', 'write', { notes: [], listFailed: null, folders: [], currentId: null, canReturn: false, onNew() {}, onCloseNotes() {}, onOpen() {}, onClose() {}, onCreateFolder: async () => { made += 1; return 'held' } })
  let tree = await held.shown.settle()
  button(tree, 'New folder').props.onClick()
  tree = await held.shown.settle()
  const find = tree => nodes(tree).find(node => node.type === 'input' && node.props.id === 'browser-new-folder')
  find(tree).props.onChange({ target: { value: 'held' } })
  held.level('read')
  tree = await held.shown.settle()
  refused(find(tree), 'Write')
  find(tree).props.onKeyDown({ key: 'Enter', preventDefault() {} })
  await held.shown.settle()
  assert.equal(made, 0, 'a Read folder box calls its passed-in writer')
}
async function readRow() {
  let opened = 0
  const held = page('Rail.tsx', 'read', { ...railProps, onAttach: () => { opened += 1 } }, { reply: request => request.type === 'list' ? { sessions: [{ session_id: 'idle', label: 'Idle session', live: false, state: 'paused', project: '/work/project' }], unreadable: [] } : { settings: [] } })
  const tree = await held.shown.settle()
  const row = buttons(tree).find(node => node.props.className?.split(' ').includes('sessionItem'))
  assert.ok(row && !row.props.disabled, 'Read cannot attach to a paused session row')
  row.props.onClick()
  assert.equal(opened, 1)
}
async function readDetachedRow() {
  const asked = []
  const listed = { sessions: [{ session_id: 'left', label: 'Left session', live: false, state: 'detached', project: '/work/project' }], unreadable: [] }
  const held = page('Rail.tsx', 'read', { ...railProps, onAttach: (id, ended) => { asked.push({ id, ended }) } }, { reply: request => request.type === 'list' ? listed : { settings: [] } })
  let row = buttons(await held.shown.settle()).find(node => node.props.className?.split(' ').includes('sessionItem'))
  assert.ok(row && !row.props.disabled, 'the control failed: a Read page offers no row for a detached session')
  row.props.onClick()
  assert.deepEqual(asked, [{ id: 'left', ended: true }], 'a Read page attaches to a detached session, which starts it again and is refused below Write, instead of opening its log: ' + JSON.stringify(asked))
  held.level('write')
  row = buttons(await held.shown.settle()).find(node => node.props.className?.split(' ').includes('sessionItem'))
  row.props.onClick()
  assert.deepEqual(asked[1], { id: 'left', ended: false }, 'the control failed: a Write page does not attach to a detached session: ' + JSON.stringify(asked))
}
async function writeSavesFollow() {
  const savers = []
  const draft = { useDraft: () => ({ register: (save, changed, needed) => { savers.push({ changed, needed }); return () => {} }, markDirty() {}, working: work => work() }) }
  const held = page('SettingsGeneral.tsx', 'write', {}, { imports: { './SettingsDraft': draft }, reply: request => request.type === 'settings' ? { settings: (request.keys ?? []).map(key => ({ key, value: { 'display.follow_the_latest': 'true', 'schedule.reminder_delivery': 'dashboard' }[key] ?? '' })) } : {} })
  let tree = await held.shown.settle()
  const toggle = nodes(tree).find(node => node.type === 'button' && node.props.role === 'switch')
  assert.ok(toggle && !toggle.props.disabled, 'the control failed: a Write page cannot move Auto scroll')
  toggle.props.onClick()
  tree = await held.shown.settle()
  const saver = savers.filter(held => held.changed()).pop()
  assert.ok(saver, 'the control failed: moving the switch left nothing to save')
  assert.equal(typeof saver.needed, 'function', 'General registers its save with no level, so the panel asks Admin for a Write setting')
  assert.equal(saver.needed(), 'write', 'saving only Auto scroll, a Write setting, asks for ' + saver.needed())
}
async function firstWordsName() {
  const listed = { sessions: [
    { session_id: 's_plain', label: '', first_words: 'please tidy the build scripts for\u2026', live: true, state: 'awaiting_input', project: '/work/project', started: '' },
    { session_id: 's_named', label: 'Release prep', first_words: 'something else entirely', live: true, state: 'awaiting_input', project: '/work/project', started: '' },
  ], unreadable: [] }
  const held = page('Rail.tsx', 'write', railProps, { reply: request => request.type === 'list' ? listed : { settings: [] } })
  const shown = textOf(await held.shown.settle())
  assert.ok(shown.includes('please tidy the build scripts for'), 'a session nobody named is not shown by its first words: ' + shown)
  assert.ok(shown.includes('Release prep') && !shown.includes('something else entirely'), 'the first words were shown over the name the owner gave: ' + shown)
}
async function spilledFirstWordsName() {
  const listed = JSON.parse(require('node:fs').readFileSync(process.argv[3], 'utf8'))
  assert.equal(listed.sessions.length, 1, 'the rail must render the spilled row alone')
  const held = page('Rail.tsx', 'write', railProps, { reply: request => request.type === 'list' ? listed : { settings: [] } })
  const shown = textOf(await held.shown.settle())
  assert.ok(shown.includes('(via Telegram) please tidy the build scripts today'), 'the spilled first message lost its words or platform in the rendered rail: ' + shown)
}
async function reconnect() {
  const pending = []
  let reads = 0
  const held = page('Canvas.tsx', 'write', { session: 'live', connection: 'connected', drivable: true, refused: null, attachedState: 'awaiting_input', model: 'local/sample', onChooseModel() {}, injection: null, ask: null, settledElsewhere: null, queuedBehind: null, onAnswering() {}, onAnswered() {}, onOpenOverlay() {} }, { devices: () => ++reads === 1 ? { this_page: { level: 'write' } } : new Promise(resolve => pending.push(resolve)) })
  const typing = tree => nodes(tree).find(node => node.type === 'textarea' && node.props.id === 'prompt')
  let tree = await held.shown.settle()
  assert.equal(typing(tree).props.disabled, false)
  typing(tree).props.onChange({ target: { value: 'a draft while reaching again' } })
  held.reconnect()
  tree = await held.shown.settle()
  assert.equal(typing(tree).props.disabled, false, 'the focused composer goes disabled while the refreshed level is pending')
  assert.equal(typing(tree).props.value, 'a draft while reaching again')
  pending[0]({ this_page: { level: 'read' } })
  tree = await held.shown.settle()
  assert.equal(typing(tree).props.disabled, true, 'a newly authoritative Read response did not close the composer')
}
async function modeLevels() {
  for (const active of [[], ['strict'], ['closed'], ['REBEL'], ['unavailable']]) {
    const held = page('ModeSelect.tsx', 'write', { session: 'live', drivable: true }, { reply: () => ({ installed: [{ name: 'loose', activate_level: 'admin', deactivate_level: 'write' }, { name: 'strict', activate_level: 'write', deactivate_level: 'admin' }, { name: 'closed', activate_level: 'write', deactivate_level: 'admin' }, { name: 'ordinary', activate_level: 'write', deactivate_level: 'write' }], active, unreadable: [] }) })
    let tree = await held.shown.settle()
    buttons(tree).find(node => node.props['aria-haspopup'] === 'menu').props.onClick()
    tree = await held.shown.settle()
    if (active[0] === 'REBEL' || active[0] === 'unavailable') {
      assert.equal(button(tree, 'Standard').props.disabled, false, 'Write cannot turn an uninstalled active mode off')
      assert.equal(buttons(tree).some(node => node.props.role === 'menuitemradio' && textOf(node) === 'rebel'), false)
      continue
    }
    refused(button(tree, active.length ? 'Standard' : 'loose'), 'Admin')
    if (active.length) refused(button(tree, 'ordinary'), 'Admin')
    else assert.equal(button(tree, 'ordinary').props.disabled, false)
  }
}
async function metadata() {
  const held = page('SettingsBackups.tsx', 'unrecognized')
  let tree = await held.shown.settle()
  refused(button(tree, 'Back up now'), 'Admin')
  assert.match(textOf(tree), /level unknown/)
  assert.equal(held.reads(), 1, 'each writing control reads the device book independently')
  assert.equal(held.sent.filter(row => row.type === 'backup.status').length, 0, 'an unknown page requests Admin-only backup status')
  held.level('admin')
  tree = await held.shown.settle()
  assert.ok(!button(tree, 'Back up now').props.disabled, 'the authoritative Admin response did not enable the controls')
  assert.equal(held.reads(), 2, 'the changed level was not read exactly once')
  held.level('read')
  tree = await held.shown.settle()
  refused(button(tree, 'Back up now'), 'Admin')
  assert.equal(held.reads(), 3)
  const pending = []
  const delayed = page('ModelSelect.tsx', 'admin', { chosen: 'local/sample', onChoose() {} }, { devices: () => new Promise(resolve => pending.push(resolve)) })
  const pick = tree => buttons(tree).find(node => node.props['aria-haspopup'] === 'menu')
  tree = await delayed.shown.settle()
  refused(pick(tree), 'Admin')
  delayed.level('read')
  tree = await delayed.shown.settle()
  assert.equal(pending.length, 2)
  pending[1]({ this_page: { level: 'read' } })
  tree = await delayed.shown.settle()
  refused(pick(tree), 'Admin')
  pending[0]({ this_page: { level: 'admin' } })
  tree = await delayed.shown.settle()
  refused(pick(tree), 'Admin')
  delayed.level('admin')
  tree = await delayed.shown.settle()
  refused(pick(tree), 'Admin')
  pending[2]({ this_page: { level: 'admin' } })
  tree = await delayed.shown.settle()
  assert.equal(pick(tree).props.disabled, false, 'the latest Admin answer remains blocked')
}
async function pairedAdminHover() {
  const hover = async thisPage => {
    const held = page('ModelSelect.tsx', 'write', { chosen: 'local/sample', onChoose() {} }, { devices: () => ({ this_page: thisPage }) })
    let control = null
    for (let tries = 0; tries < 5; tries += 1) {
      control = buttons(await held.shown.settle()).find(node => node.props['aria-haspopup'] === 'menu')
      if (control && !String(control.props.title ?? '').includes('level unknown')) break
    }
    refused(control, 'Admin')
    assert.ok(!String(control.props.title).includes('level unknown'), 'control: the page never read its own level: ' + control.props.title)
    return String(control.props.title)
  }
  for (const thisPage of [{ device: 'd1', level: 'write', locked_to_write: false }, { device: null, level: 'write', locked_to_write: true }]) {
    const said = await hover(thisPage)
    assert.ok(said.includes('reload this page and enter your user password'), 'a page short of full access is not told how to get it: ' + said)
    assert.ok(!/devices level|devices list|administrator|Admin device/.test(said), 'a page is sent to a level, a command or a password the product does not have: ' + said)
  }
}
async function pairedWriteHover() {
  const hover = async thisPage => {
    const held = page('Rail.tsx', 'read', railProps, { devices: () => ({ this_page: thisPage }) })
    let control = null
    for (let tries = 0; tries < 5; tries += 1) {
      control = button(await held.shown.settle(), 'New session')
      if (control && !String(control.props.title ?? '').includes('level unknown')) break
    }
    refused(control, 'Write')
    assert.ok(!String(control.props.title).includes('level unknown'), 'control: the page never read its own level: ' + control.props.title)
    return String(control.props.title)
  }
  for (const thisPage of [{ device: 'd1', level: 'read', locked_to_write: false }, { device: null, level: 'read', locked_to_write: false }]) {
    const said = await hover(thisPage)
    assert.ok(said.includes('reload this page and enter your user password') && !said.includes('<id>'), 'a page at read is not told how to get full access: ' + said)
    assert.ok(!/devices level|devices list/.test(said), 'a page at read is sent to a command the product does not have: ' + said)
  }
}
async function sshHostKeyTrust() {
  const fingerprint = 'SHA256:' + require('node:crypto').createHash('sha256').update('offered-host-public-key').digest('base64').replace(/=+$/, '')
  for (const level of ['write', 'read', 'admin']) {
    for (const grantScope of ['', 'write:project']) {
      const answered = []
      const held = page('PermissionAsk.tsx', level, {
        ask: { callId: 'host-key', tool: 'ssh', grantScope, facts: ['Trust and save host key ' + fingerprint + ' for build-host = 192.168.2.50:2222. The failed SSH call will not resume.'], details: [], kind: 'ssh_host_key', confirm: false },
        refused: null, pageLevel: level, onAnswer(answer, typed) { answered.push([answer, typed]) }, onRebel() { throw new Error('host trust offered Rebel') },
      })
      const tree = await held.shown.settle()
      const labels = buttons(tree).map(control => textOf(control).trim())
      assert.deepEqual(labels, level === 'admin' ? ['Trust and save key', 'Deny'] : ['Deny'], 'host trust offers a widening or lower-level approval: ' + JSON.stringify(labels))
      assert.ok(textOf(tree).includes(fingerprint) && textOf(tree).includes('will not resume'), 'the actual offered fingerprint or save-only boundary is absent')
      assert.ok(textOf(tree).includes('Trust and save SSH host key'), 'the key-save question is presented as running the command')
      assert.ok(!nodes(tree).some(node => node.type === 'input'), 'host trust introduces an unrequested typed confirmation')
      if (level !== 'admin') assert.match(textOf(tree), /Admin/, 'the lower device is not told who can approve')
      const deny = button(tree, 'Deny')
      assert.ok(deny && !deny.props.disabled, 'a paired lower device cannot deny the key')
      if (level === 'admin') {
        const save = button(tree, 'Trust and save key')
        assert.ok(save && !save.props.disabled, 'Admin cannot save the key')
        save.props.onClick()
        assert.deepEqual(answered, [['once', '']], 'the positive save control did not send only Once')
      } else {
        deny.props.onClick()
        assert.deepEqual(answered, [['deny', '']], 'denial did not remain available')
      }
    }
  }
  const answered = []
  const ordinary = page('PermissionAsk.tsx', 'write', {
    ask: { callId: 'ordinary', tool: 'Bash', grantScope: 'write:project', facts: ['ordinary action control'], details: [], kind: 'single', confirm: false },
    refused: null, pageLevel: 'write', onAnswer(answer) { answered.push(answer) },
  })
  const tree = await ordinary.shown.settle()
  const once = button(tree, 'Allow once')
  assert.ok(once && !once.props.disabled, 'the ordinary Write positive control lost its approval')
  once.props.onClick()
  assert.deepEqual(answered, ['once'])
}

const cases = {
  'ssh-host-key-trust': sshHostKeyTrust,
  'spilled-first-words-name': spilledFirstWordsName,
  'paired-admin-hover': pairedAdminHover,
  'paired-write-hover': pairedWriteHover,
  folder, 'read-row': readRow, 'read-detached-row': readDetachedRow, 'write-saves-follow': writeSavesFollow, 'first-words-name': firstWordsName, reconnect, 'mode-levels': modeLevels, metadata, deploy, attach: () => send('Attach a file'), model, 'backup-now': () => backup('now'), 'backup-save': () => backup('save'), 'new-session': newSession, start, send,
  pin: () => menu('Pin'), rename: () => menu('Rename'), stop: () => menu('Stop session'), kill: () => menu('Stop now'),
  'calendar-delete': () => ask('schedule_delete'), catastrophic: () => ask('catastrophic'), waiver: () => ask('waiver'), ordinary: () => ask('single', 'read'), link, 'session-folder': sessionFolder,
}
Promise.resolve().then(() => cases[process.argv[2]]()).then(() => console.log('PASS ' + process.argv[2])).catch(err => { console.error(err); process.exitCode = 1 })
