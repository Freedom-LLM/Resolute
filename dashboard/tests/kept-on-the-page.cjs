const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

const settle = async (mounted, ms = 0) => {
  if (ms > 0) await new Promise(resolve => setTimeout(resolve, ms))
  return mounted.settle()
}
const empty = name => ({ default: { [name]: () => null }[name] })
const input = (tree, type) => nodes(tree).find(node => node.type === 'input' && node.props.type === type)
const pressed = (tree, words) => {
  const found = nodes(tree).find(node => node.type === 'button' && textOf(node).trim() === words)
  assert.ok(found, 'no button reads ' + JSON.stringify(words))
  return found.props.onClick()
}
const pressedLast = (tree, words) => {
  const found = nodes(tree).filter(node => node.type === 'button' && textOf(node).trim() === words).at(-1)
  assert.ok(found, 'no button reads ' + JSON.stringify(words))
  return found.props.onClick()
}

function aDaemon(answer) {
  const listening = new Set()
  const written = new Set()
  const inFlight = new Set()
  const asked = []
  const daemon = {
    DaemonError: Error,
    reply: request => {
      asked.push(request)
      const work = Promise.resolve(answer(request)).then(data => {
        if (data && typeof data.revision === 'string') written.add(data.revision)
        return data
      })
      inFlight.add(work)
      const done = () => inFlight.delete(work)
      work.then(done, done)
      return work
    },
    watch: listener => {
      listening.add(listener)
      return () => listening.delete(listener)
    },
    writtenHere: revision => written.has(revision),
    repliesSettled: () => Promise.allSettled([...inFlight]).then(() => undefined),
  }
  return { daemon, asked, tell: message => { for (const listener of [...listening]) listener(message) } }
}

function aPanel(answer) {
  const live = aDaemon(answer)
  const window = { setTimeout, clearTimeout, dispatchEvent() {}, addEventListener() {}, removeEventListener() {} }
  const panel = harness.load(path.join(harness.src, 'components/SettingsPanel.tsx'), {
    level: 'admin',
    globals: { window, Promise, Set, Map, Date, String, Number, Array, Object, Error },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': live.daemon, './daemon': live.daemon,
      '../reachable': { useTimesReached: () => 0 },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      './SettingsBackups': empty('SettingsBackups'), './SettingsUpdates': empty('SettingsUpdates'),
      './SettingsGeneral': empty('SettingsGeneral'),
      './SettingsLimits': empty('SettingsLimits'), './SettingsIdentity': empty('SettingsIdentity'),
      './SmartHomeDevices': empty('SmartHomeDevices'), './SettingsUserPassword': empty('SettingsUserPassword'),
      './SettingsDevices': empty('SettingsDevices'), './SettingsMcp': empty('SettingsMcp'),
      './SettingsConfigurations': empty('SettingsConfigurations'),
      './CouldNotRead': { CouldNotRead: () => null }, './Reading': { Reading: () => null },
      './RestartNotice': empty('RestartNotice'),
    },
  })
  return { ...live, mounted: mount(panel.default, { onDirty() {}, onSave() {}, onCancel() {} }) }
}

const SECRETS = '/home/owner/.resolute/secrets.toml'
const CHOSEN = 'OpenRouter connection saved. Key saved to ' + SECRETS + '.'
const ADDED = 'Groq connection saved.'

function answers(revision) {
  let chosen = ''
  return request => {
    if (request.type === 'providers') {
      return {
        chosen,
        providers: [{ key: 'openrouter', label: 'OpenRouter', base_url: 'https://openrouter.ai/api/v1', needs_key: true, local: false, own: false }],
      }
    }
    if (request.type === 'settings') return { settings: request.keys.map(key => ({ key, value: '' })) }
    if (request.type === 'models') return { chosen: '', models: [], problems: [] }
    if (request.type === 'model.catalog') return { provider: request.provider, models: [] }
    if (request.type === 'provider.save') {
      chosen = request.create === true ? 'groq' : request.provider
      return request.create === true
        ? { chosen, revision: revision + '-own' }
        : { chosen, endpoint: 'https://openrouter.ai/api/v1', key_stored: true, secrets_file: SECRETS, revision }
    }
    throw new Error('the panel sent ' + request.type + ', which this test has no answer for')
  }
}

async function ownWriteKept() {
  const page = aPanel(answers('rev-written-here'))
  let tree = await settle(page.mounted)
  input(tree, 'password').props.onChange({ target: { value: 'sk-or-v1-placeholder' } })
  tree = await settle(page.mounted)
  pressed(tree, 'Save connection')
  tree = await settle(page.mounted)
  assert.ok(textOf(tree).includes(CHOSEN), 'the control failed: Save connection did not say where the key went: ' + textOf(tree))
  const reads = page.asked.filter(request => request.type === 'providers').length

  page.tell({ type: 'settings.changed', keys: [], revision: 'rev-written-here' })
  tree = await settle(page.mounted)
  assert.ok(textOf(tree).includes(CHOSEN), 'the announcement of the page\'s own Save connection wiped what it said about where the key went')
  page.tell({ type: 'settings.changed', keys: [], revision: 'rev-written-here' })
  tree = await settle(page.mounted, 1100)
  assert.ok(textOf(tree).includes(CHOSEN), 'the store watch\'s later announcement of the same write wiped what Save connection said')
  assert.equal(page.asked.filter(request => request.type === 'providers').length, reads, 'the page read the providers again for its own write')

  pressed(tree, 'Configure your own provider')
  tree = await settle(page.mounted)
  const fields = nodes(tree).filter(node => node.type === 'input' && node.props.type === 'text' && node.props.readOnly === false)
  fields.at(-2).props.onChange({ target: { value: 'Groq' } })
  fields.at(-1).props.onChange({ target: { value: 'https://api.groq.example/openai/v1' } })
  tree = await settle(page.mounted)
  pressedLast(tree, 'Save connection')
  tree = await settle(page.mounted)
  assert.ok(textOf(tree).includes(ADDED), 'the control failed: adding a provider of your own did not say so: ' + textOf(tree))
  page.tell({ type: 'settings.changed', keys: [], revision: 'rev-written-here-own' })
  tree = await settle(page.mounted, 1100)
  assert.ok(textOf(tree).includes(ADDED), 'the announcement of the page\'s own add wiped what it said about the provider it added')

  page.tell({ type: 'settings.changed', keys: [], revision: 'rev-written-elsewhere' })
  tree = await settle(page.mounted, 1100)
  assert.ok(page.asked.filter(request => request.type === 'providers').length > reads, 'a change made elsewhere was not read again')
  assert.ok(!textOf(tree).includes(CHOSEN), 'a change made elsewhere left the page saying what it said before the change')
  console.log('PASS ownwrite: what Save connection and the own provider form Save connection say stays through their own announcement, and a change made elsewhere is read again')
}

async function echoBeforeReply() {
  let release
  const plain = answers('rev-raced')
  const page = aPanel(request => request.type === 'provider.save' ? new Promise(resolve => { release = () => resolve(plain(request)) }) : plain(request))
  let tree = await settle(page.mounted)
  input(tree, 'password').props.onChange({ target: { value: 'sk-or-v1-placeholder' } })
  tree = await settle(page.mounted)
  pressed(tree, 'Save connection')
  tree = await settle(page.mounted)
  page.tell({ type: 'settings.changed', keys: [], revision: 'rev-raced' })
  tree = await settle(page.mounted)
  release()
  tree = await settle(page.mounted, 1100)
  assert.ok(textOf(tree).includes(CHOSEN), 'an announcement that overtook the reply to its own write wiped what Save connection said')
  console.log('PASS raced: an announcement that arrives before the reply to its own write is still known as the page\'s own')
}

async function daemonKnowsItsWrites() {
  const window = {
    location: { hash: '#t=test', pathname: '/', search: '', origin: 'http://127.0.0.1:1776' },
    history: { replaceState() {} },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    setTimeout, clearTimeout,
  }
  const fetch = async (url, init) => {
    if (url === '/api/hello') return { ok: true, status: 200, text: async () => JSON.stringify({ token: 'accepted' }) }
    const body = JSON.parse(init.body)
    const data = body.type === 'provider.save' ? { chosen: 'openrouter', revision: 'rev-from-reply' } : { settings: [] }
    return { ok: true, status: 200, text: async () => JSON.stringify({ messages: [{ type: 'reply', data }] }) }
  }
  const daemon = harness.load(path.join(harness.src, 'daemon.ts'), { level: 'admin', globals: { window, fetch, Uint8Array, TextEncoder, BigInt, DataView, ArrayBuffer } })
  assert.equal(typeof daemon.writtenHere, 'function', 'daemon.ts keeps no record of the revisions this page\'s own writes made')
  assert.equal(daemon.writtenHere('rev-from-reply'), false, 'the control failed: a revision is known before any write')
  await daemon.reply({ type: 'settings', keys: [] })
  assert.equal(daemon.writtenHere('rev-from-reply'), false, 'the control failed: a read is recorded as a write')
  await daemon.reply({ type: 'provider.save', provider: 'openrouter', base_url: '', api_key: '' })
  await daemon.repliesSettled()
  assert.equal(daemon.writtenHere('rev-from-reply'), true, 'the revision a write\'s reply named is not kept, so its announcement reads as a change from elsewhere')
  assert.equal(daemon.writtenHere('rev-from-elsewhere'), false, 'a revision this page never wrote is taken for its own')
  console.log('PASS daemonrecord: the page keeps the revision each of its writes made, and only those')
}

function aWholePage({ startsNamed = true } = {}) {
  const listening = new Set()
  const asked = []
  let rail = null
  let handlers = null
  let starts = 0
  const answer = request => {
    asked.push(request)
    if (request.type === 'session.start') {
      starts += 1
      return startsNamed ? { session_id: 's_started_' + starts } : {}
    }
    if (request.type === 'session.events') return { events: [] }
    if (request.type === 'settings') return { settings: request.keys.map(key => ({ key, value: '' })) }
    if (request.type === 'waiting') return { asks: [], reminders: [] }
    return {}
  }
  const daemon = {
    DaemonError: Error,
    authorize: async () => {}, renew: async () => {}, farewell: async () => {},
    currentToken: () => 'accepted', reloadOnALaterLaunchLink: () => () => {},
    onPasswordAsked: () => () => {}, passwordToGive: () => null,
    stream: given => { handlers = given; return () => {} },
    deliver() {}, hexFromBytes: () => '', store: async () => ({ rows: [] }),
    reply: async request => answer(request),
    ok: async request => { asked.push(request) },
    call: async request => [{ type: 'reply', data: answer(request) }],
    watch: listener => { listening.add(listener); return () => listening.delete(listener) },
    writtenHere: () => false, repliesSettled: async () => {},
  }
  const window = {
    setTimeout, clearTimeout, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }),
    addEventListener() {}, removeEventListener() {}, dispatchEvent() {},
    location: { hash: '', pathname: '/', search: '' }, history: { replaceState() {} },
  }
  const document = { documentElement: { dataset: {}, style: { setProperty() {} } }, addEventListener() {}, removeEventListener() {}, visibilityState: 'visible', activeElement: null }
  const stubbed = {}
  for (const name of ['Overlay', 'SettingsPanel', 'Library', 'Notes', 'Automations', 'Schedule', 'Chronicle', 'Plugins', 'Projects', 'PairThisDevice', 'NewNetworkAlert', 'UpdateAlert', 'BackupNoticeBanner', 'DaemonDidNotRead', 'ElsewhereAsks']) stubbed['./components/' + name] = empty(name)
  for (const name of ['DeployMenu', 'Thinking', 'ModeSelect', 'ModelSelect', 'ChildAsking', 'SessionStatus', 'SessionGrants', 'TakeControl']) stubbed['./' + name] = empty(name)
  const app = harness.load(path.join(harness.src, 'App.tsx'), {
    level: 'admin',
    globals: { window, document, Promise, Set, Map, Date, String, Number, Array, Object, Error, JSON, Uint8Array },
    imports: {
      react: { ...react, useLayoutEffect: react.useEffect }, 'react/jsx-runtime': jsx,
      './daemon': daemon, '../daemon': daemon,
      './reachable': { reachedTheDaemon() {}, useTimesReached: () => 1 }, '../reachable': { useTimesReached: () => 0 },
      './changes': { useTimesChanged: () => 0 },
      './submitOnce': { useSubmitOnce: () => work => () => work() }, '../submitOnce': { useSubmitOnce: () => work => () => work() },
      './components/Rail': { default: function Rail(props) { rail = props; return null } },
      './components/Confirm': { default: empty('Confirm').default, leavingWithoutSaving: () => '' },
      './components/Canaries': { default: empty('Canaries').default, CanaryAlertsWaiting: empty('CanaryAlertsWaiting').default },
      './components/DaemonNoticeBanner': { default: empty('DaemonNoticeBanner').default, HeldOutBanner: empty('HeldOutBanner').default },
      './components/SettingsConfigurations': { FONTS: [], SIZES: [] },
      './components/decideAsk': { decideTheAsk: async () => {}, signsWithAPin: () => false, usePageLevel: () => 'admin', useServerPageLevel: () => 'admin', usePageGrantsForTheSession: () => true },
      './decideAsk': { decideTheAsk: async () => {}, signsWithAPin: () => false, usePageLevel: () => 'admin', useServerPageLevel: () => 'admin', usePageGrantsForTheSession: () => true },
      './Icons': { ClipIcon: 'clip', SendIcon: 'send', StopIcon: 'stop' }, './StarRing': { StarRing: () => null },
      ...stubbed,
    },
    expose: '\nexports.pageLogic = PageApp;',
  })
  const mounted = mount(app.pageLogic, {})
  return {
    mounted, asked,
    rail: () => rail,
    open: () => handlers.onOpen(),
    composer: tree => nodes(tree).find(node => node.type === 'textarea' && node.props.id === 'prompt'),
    send: tree => nodes(tree).find(node => node.props?.['aria-label'] === 'Send').props.onClick(),
  }
}

async function draftCarried() {
  const page = aWholePage()
  let tree = await settle(page.mounted)
  page.open()
  tree = await settle(page.mounted)
  page.composer(tree).props.onChange({ target: { value: 'say pong' } })
  tree = await settle(page.mounted)
  assert.equal(page.composer(tree).props.value, 'say pong', 'the control failed: what was typed is not in the composer')
  page.rail().onNewSession()
  tree = await settle(page.mounted)
  assert.equal(page.composer(tree).props.value, 'say pong', 'what was typed before any session is gone from the blank chat New session opened')
  await page.send(tree)
  tree = await settle(page.mounted)
  tree = await settle(page.mounted)
  const start = page.asked.find(request => request.type === 'session.start')
  assert.ok(start, 'the control failed: sending with no session started nothing')
  assert.equal(start.task, 'say pong', 'what was typed did not go to the session it started: ' + JSON.stringify(start))
  assert.equal(page.rail().session, 's_started_1', 'the control failed: the page is not in the session the message started')

  page.composer(tree).props.onChange({ target: { value: 'meant for the started one only' } })
  tree = await settle(page.mounted)
  page.rail().onNewSession()
  tree = await settle(page.mounted)
  tree = await settle(page.mounted)
  assert.equal(page.rail().session, null, 'New session left the page in the session it was in')
  assert.equal(page.composer(tree).props.value, '', 'a draft written in one session followed the owner into the next New session')
  console.log('PASS draft: what is typed before any session starts the session with it, and a session\'s own draft does not follow New session')
}

async function unnamedStart() {
  for (const startsNamed of [false, true]) {
    const page = aWholePage({ startsNamed })
    let tree = await settle(page.mounted)
    page.open()
    tree = await settle(page.mounted)
    page.composer(tree).props.onChange({ target: { value: 'say pong' } })
    tree = await settle(page.mounted)
    await page.send(tree)
    tree = await settle(page.mounted)
    tree = await settle(page.mounted)
    assert.ok(page.asked.some(request => request.type === 'session.start'), 'the control failed: sending with no session started nothing')
    const said = textOf(tree).includes('without naming a session it started')
    if (startsNamed) assert.ok(!said, 'control: a start that named its session is said to have named none')
    else assert.ok(said, 'A start the daemon answered without a session ends silently, as if a session had opened')
  }
  console.log('PASS unnamedstart: a start the daemon answers without naming a session says so instead of ending silently')
}

async function draftNotLeaked() {
  const page = aWholePage()
  let tree = await settle(page.mounted)
  page.open()
  tree = await settle(page.mounted)
  page.composer(tree).props.onChange({ target: { value: 'say pong' } })
  tree = await settle(page.mounted)
  await page.rail().onAttach('s_already_there', false)
  tree = await settle(page.mounted)
  tree = await settle(page.mounted)
  assert.equal(page.rail().session, 's_already_there', 'the control failed: the page did not open the session asked for')
  assert.equal(page.composer(tree).props.value, '', 'what was typed for a session not yet started went into another session the owner opened instead')
  page.rail().onNewSession()
  tree = await settle(page.mounted)
  tree = await settle(page.mounted)
  assert.equal(page.composer(tree).props.value, '', 'a draft the owner left behind by opening another session came back in a later New session')
  console.log('PASS draftleak: what was typed before any session does not go into a session the owner opens instead')
}

const cases = { ownWriteKept, echoBeforeReply, daemonKnowsItsWrites, draftCarried, draftNotLeaked, unnamedStart }
const asked = process.argv.slice(2)
;(async () => {
  for (const name of asked.length > 0 ? asked : Object.keys(cases)) await cases[name]()
})().catch(error => { console.error(error); process.exitCode = 1 })
