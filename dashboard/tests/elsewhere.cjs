const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, classed, button, mount } = require('./render.cjs')

const sent = []
process.on('exit', code => { if (code === 0 && !process.exitCode) for (const message of sent) console.log('SENT ' + JSON.stringify(message)) })
const same = (actual, expected, message) => assert.equal(JSON.stringify(actual), JSON.stringify(expected), message)

const frames = harness.load(path.join(harness.src, 'askFrames.ts'), { level: 'admin', imports: {} })
const FRAME = { type: 'perm.request', session_id: 's_other', call_id: 'call_9', tool: 'Bash', whole: 'npm test', grant_scope: 'Bash npm *', facts: ['Runs in the project folder'], details: [], kind: 'single', confirm: false }

const nodeCrypto = require('node:crypto')
const CHALLENGE = { nonce: 'ab'.repeat(32), action: 'perm.once:safety', device_id: 'd_phone', args_sha256: 'cd'.repeat(32), expires_at: 1791300000 }
const SECRET = 'ef'.repeat(32)
const PIN = '482913'

function storage(held = {}) {
  return { getItem: key => (key in held ? held[key] : null), setItem: (key, value) => { held[key] = String(value) }, removeItem: key => { delete held[key] } }
}

function signedByThePin(typed) {
  const [, nonce, signature] = typed.split(':')
  const seed = nodeCrypto.pbkdf2Sync(Buffer.from(PIN, 'utf8'), Buffer.from(SECRET, 'hex'), 600000, 32, 'sha256')
  const key = nodeCrypto.createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]), format: 'der', type: 'pkcs8' })
  const message = Buffer.from(['resolute-approval/1', CHALLENGE.nonce, CHALLENGE.action, CHALLENGE.device_id, CHALLENGE.args_sha256, String(CHALLENGE.expires_at)].join('\n'), 'utf8')
  return nonce === CHALLENGE.nonce && nodeCrypto.verify(null, message, nodeCrypto.createPublicKey(key), Buffer.from(signature ?? '', 'hex'))
}

const NOT_WATCHING = 'This page is not watching that session, so it cannot act on it or read what is in it. Open the session in this page first, or send this from the terminal that is attached to it.'
const ASKING_ROW = { session_id: 's_other', label: 'Fix the build', project: '/home/operator/work', live: true, state: 'waiting_permission' }
const banners = { timers: [], changed: 0 }

const levelModule = harness.load(path.join(harness.src, 'components/pageLevel.ts'), { imports: { react } })
const levels = { listeners: new Set() }

function banner(asking, { refuse = null, device = '', level = 'admin', open = null, rows = [ASKING_ROW], unread = null, phone = false } = {}) {
  const opened = []
  const listed = { rows, level }
  const daemon = {
    reply: async request => {
      if (request.type === 'status') throw new Error(NOT_WATCHING)
      if (request.type === 'list') { sent.push(request); return { sessions: listed.rows } }
      if (request.type === 'perm.decide') {
        sent.push(request)
        return { needs_pin: true, message: 'This needs this device\'s PIN.', challenge: CHALLENGE, call_id: request.call_id }
      }
      return {}
    },
    ok: async request => { sent.push(request); if (refuse !== null) throw new Error(refuse) },
    thisDevice: () => device,
    devices: async () => ({ this_page: { device: device || null, level: listed.level, locked_to_write: false } }),
    DaemonError: Error,
  }
  const module = harness.load(path.join(harness.src, 'components/ElsewhereAsks.tsx'), {
    globals: { window: { matchMedia: query => ({ matches: phone && query === '(max-width: 640px)', addEventListener() {}, removeEventListener() {} }), localStorage: storage({ 'resolute.signing_secret': SECRET }), setInterval: (run, ms) => { banners.timers.push({ run, ms }); return banners.timers.length }, clearInterval: () => {} }, setTimeout, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, TextEncoder, Uint8Array, Uint32Array, DataView, BigInt, parseInt },
    imports: {
      react, 'react/jsx-runtime': jsx, '../daemon': daemon,
      '../sessionName': { sessionName: label => String(label ?? '') },
      '../reachable': { useTimesReached: () => 0 },
      '../changes': { useTimesChanged: () => banners.changed },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      './pageLevel': { ...levelModule, onPageLevelChanged: listener => { levels.listeners.add(listener); return () => levels.listeners.delete(listener) }, pageLevelChanged: () => levels.listeners.forEach(listener => listener()) },
    },
  })
  const props = { asking, unread, onAnswering() {}, onOpenSession: open ?? (id => { opened.push(id) }) }
  const mounted = mount(module.default, props)
  return { settle: mounted.settle, opened, props, listed }
}

async function seen() {
  let asks = {}
  asks = { ...asks, [FRAME.session_id]: frames.askOf(FRAME) }
  asks = { ...asks, s_mine: frames.askOf({ ...FRAME, session_id: 's_mine', call_id: 'call_1' }) }
  const elsewhere = frames.askedElsewhere(asks, 's_mine')
  same(elsewhere.map(one => one.id), ['s_other'], 'A question for the session on screen is drawn again in the banner, or one for another session is not')
  const shown = banner(elsewhere)
  let tree = await shown.settle()
  const alert = nodes(tree).find(node => node.props.role === 'alert')
  assert.ok(alert, 'A question for a session not on screen raises no alert')
  assert.match(textOf(alert), /^Fix the build is waiting for an answer\./, 'The alert does not name the session')
  assert.equal(textOf(classed(alert, 'ask__title')[0]), 'Bash is asking to run', 'The alert does not say what is asked with the session view\'s own prompt')
  button(alert, 'Allow once').props.onClick()
  await shown.settle()
  same(sent.at(-1), { type: 'perm.decide', session_id: 's_other', call_id: 'call_9', answer: 'once', typed: '' }, 'The answer does not go to the session that asked')
  button(alert, 'Open session').props.onClick()
  same(shown.opened, ['s_other', 's_other'], 'Answering in place does not open the session first, or Open session does not open it')

  asks = frames.withoutResolved(asks, 's_other', 'call_8')
  assert.equal(frames.askedElsewhere(asks, 's_mine').length, 1, 'A perm.resolved for another call removed this question')
  asks = frames.withoutResolved(asks, 's_other', 'call_9')
  const after = frames.askedElsewhere(asks, 's_mine')
  assert.equal(after.length, 0, 'perm.resolved does not take the question away')
  const gone = banner(after)
  assert.ok(!nodes(await gone.settle()).some(node => node.props?.role === 'alert'), 'The alert stays after the question was resolved')

  const refusedBanner = banner([{ id: 's_other', ask: frames.askOf({ ...FRAME, kind: 'waiver' }) }], { refuse: 'This device is paired at write, and lifting the syscall filter needs admin.' })
  tree = await refusedBanner.settle()
  nodes(tree).find(node => node.type === 'input' && node.props.placeholder === 'Bash').props.onChange({ target: { value: 'Bash' } })
  tree = await refusedBanner.settle()
  button(tree, 'Lift the filter for Bash this session').props.onClick()
  tree = await refusedBanner.settle()
  assert.equal(textOf(classed(tree, 'ask__refused')[0]), 'This device is paired at write, and lifting the syscall filter needs admin.', 'A refusal is not said in the daemon\'s words')
  console.log('PASS seen: a question for a session not on screen raises a named alert at once, answered in place, opened on request, and gone on perm.resolved')
}

async function safetyasks() {
  const ask = frames.askOf({ ...FRAME, tool: 'smart_lock', whole: 'unlock the front door', grant_scope: '', kind: 'safety' })
  const from = sent.length
  const paired = banner([{ id: 's_other', ask }], { device: 'd_phone' })
  let tree = await paired.settle()
  assert.equal(nodes(tree).find(node => node.type === 'input' && node.props.id === 'ask-typed'), undefined, 'A safety device question in the banner asks for a PIN or a password; it is an ordinary Allow or Deny')
  await button(tree, 'Allow once').props.onClick()
  tree = await paired.settle()
  same(sent.slice(from).filter(one => one.type !== 'list'), [{ type: 'perm.decide', session_id: 's_other', call_id: 'call_9', answer: 'once', typed: '' }], 'A safety question in the banner is not answered with one plain Allow once')
  const at = sent.length
  const confirm = banner([{ id: 's_other', ask: frames.askOf({ ...FRAME, confirm: true, needs_user_password: true }) }])
  tree = await confirm.settle()
  const field = () => nodes(tree).find(node => node.type === 'input' && node.props.id === 'ask-typed')
  assert.equal(field().props.type, 'password', 'A destructive question in the banner does not ask the user password in a password field')
  field().props.onChange({ target: { value: 'correct horse battery' } })
  tree = await confirm.settle()
  await button(tree, 'Allow once').props.onClick()
  await confirm.settle()
  same(sent.slice(at).filter(one => one.type !== 'list'), [{ type: 'perm.decide', session_id: 's_other', call_id: 'call_9', answer: 'once', typed: 'correct horse battery' }], 'The user password is not sent with the answer from the banner')
  console.log('PASS safetyasks: a safety device question in the banner is a plain Allow or Deny, and a destructive one asks the user password and sends it with the answer')
}

async function sessiongrant() {
  const ask = frames.askOf(FRAME)
  const answers = tree => nodes(tree).filter(node => node.type === 'button' && node.props.className !== 'btn' && node.props.className !== 'btn ask__explain').map(textOf)
  const admin = banner([{ id: 's_other', ask }])
  let tree = await admin.settle()
  assert.ok(answers(tree).includes('Allow for this session'), 'the control failed: a page at Admin is not offered a grant for the session: ' + answers(tree))
  const write = banner([{ id: 's_other', ask }], { device: 'd_phone', level: 'write' })
  tree = await write.settle()
  assert.ok(!answers(tree).includes('Allow for this session'), 'The banner on a page below Admin offers Allow for this session, which the daemon refuses from it')
  assert.match(textOf(classed(tree, 'ask__scope')[0]), /This call only\. A session grant of .* needs Admin\./, 'The banner below Admin promises a grant for the session')
  const from = sent.length
  button(tree, 'Allow once').props.onClick()
  await write.settle()
  same(sent.slice(from).filter(one => one.type !== 'list'), [{ type: 'perm.decide', session_id: 's_other', call_id: 'call_9', answer: 'once', typed: '' }], 'Allow once on a page below Admin does not answer for this call')
  console.log('PASS sessiongrant: the banner offers Allow for this session only at Admin, and below it says the grant takes a page at Admin')
}

async function opensfirst() {
  const order = []
  let release = () => {}
  const shown = banner([{ id: 's_other', ask: frames.askOf(FRAME) }], { open: id => { order.push('open ' + id); return new Promise(resolve => { release = resolve }) } })
  let tree = await shown.settle()
  const from = sent.length
  button(tree, 'Allow once').props.onClick()
  tree = await shown.settle()
  same(order, ['open s_other'], 'Answering a question for a session this page is not watching does not open that session first, and the daemon refuses a decision from a page that is not watching it')
  same(sent.slice(from).filter(one => one.type !== 'list'), [], 'The decision was sent before the session it answers was open on this page')
  release()
  await shown.settle()
  same(sent.slice(from).filter(one => one.type !== 'list'), [{ type: 'perm.decide', session_id: 's_other', call_id: 'call_9', answer: 'once', typed: '' }], 'The decision is not sent once the session is open')
  console.log('PASS opensfirst: answering from the banner opens the session first and sends the decision once it is open')
}

async function phonebar() {
  const ask = frames.askOf(FRAME)
  const answers = tree => nodes(tree).filter(node => node.type === 'button' && /^(Allow|Deny)/.test(textOf(node)))
  const desk = await banner([{ id: 's_other', ask }]).settle()
  assert.ok(answers(desk).length > 0 && classed(desk, 'elsewhere--bar').length === 0, 'the control failed: at desktop width the banner does not show the whole question with its answers')
  const shown = banner([{ id: 's_other', ask }], { phone: true })
  let tree = await shown.settle()
  const alert = nodes(tree).find(node => node.props?.role === 'alert')
  assert.ok(alert, 'On a phone a question from another session raises nothing at all')
  assert.match(textOf(alert), /^Fix the build is waiting for an answer\.\s*Open$/, 'On a phone the folded banner is not one line naming the session and offering Open: ' + textOf(alert))
  assert.equal(classed(tree, 'elsewhere--bar').length, 1, 'On a phone the banner is not drawn as the one-line bar, so it covers the composer')
  const line = classed(tree, 'elsewhere__said')[0]
  assert.ok(line && /^Fix the build is waiting for an answer\.$/.test(textOf(line)), 'On a phone the session and its sentence are not held in the one span that keeps them to one line: ' + (line ? textOf(line) : 'none'))
  const styles = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
  const rule = (styles.split('\n.elsewhere__said {')[1] ?? '').split('}')[0]
  assert.ok(/white-space: nowrap/.test(rule) && /text-overflow: ellipsis/.test(rule) && /min-width: 0/.test(rule), 'The folded line may wrap onto a second line on a narrow phone: ' + rule)
  const bar = (styles.split('\n.elsewhere--bar {')[1] ?? '').split('}')[0]
  assert.ok(/grid-template-columns: minmax\(0, 1fr\)/.test(bar), 'The bar\'s column grows to the whole unwrapped line, so on a narrow phone the line runs past the bar and pushes Open off the screen: ' + bar)
  assert.equal(answers(tree).length, 0, 'On a phone the folded banner draws the whole question and its answers, which covers the composer and blocks new work')
  const open = button(alert, 'Open')
  assert.equal(open.props['aria-expanded'], false, 'The folded bar does not say it is folded')
  open.props.onClick()
  tree = await shown.settle()
  assert.ok(answers(tree).some(node => textOf(node) === 'Allow once') && answers(tree).some(node => textOf(node) === 'Deny'), 'Tapping Open on a phone does not unfold the question with its answers: ' + textOf(tree))
  assert.equal(classed(tree, 'elsewhere--bar').length, 0, 'The unfolded banner carries the one-line bar style')
  button(tree, 'Hide').props.onClick()
  tree = await shown.settle()
  assert.equal(answers(tree).length, 0, 'Hide does not fold the question back to its one line')
  const rules = [...styles.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map(([, selector, body]) => ({ selectors: selector.split(',').map(one => one.trim()), body }))
  const declared = (body, name) => [...body.matchAll(new RegExp('(?:^|[;{\\s])' + name + ':\\s*([^;]+);', 'g'))].map(found => found[1].trim())
  const layersOf = value => {
    const layers = []
    let depth = 0
    let held = ''
    for (const c of value) {
      if (c === '(') depth++
      if (c === ')') depth--
      if (c === ',' && depth === 0) { layers.push(held.trim()); held = '' } else held += c
    }
    layers.push(held.trim())
    return layers
  }
  const themesOf = name => rules.flatMap(rule => declared(rule.body, name))
  const alphaBelowOne = text => { const alpha = Number(text.trim().replace(/%$/, '')) / (text.trim().endsWith('%') ? 100 : 1); return !(alpha >= 1) }
  const colorSeeThrough = (color, seen = []) => {
    const said = color.trim().replace(/\s*!important$/, '')
    const variable = /^var\(\s*(--[\w-]+)\s*(?:,\s*(.+))?\)$/.exec(said)
    if (variable) {
      if (seen.includes(variable[1])) return true
      const values = themesOf(variable[1])
      if (values.length === 0) return variable[2] === undefined || colorSeeThrough(variable[2], [...seen, variable[1]])
      return values.some(value => colorSeeThrough(value, [...seen, variable[1]]))
    }
    const hex = /^#([0-9a-f]+)$/i.exec(said)
    if (hex) return hex[1].length === 4 ? hex[1][3].toLowerCase() !== 'f' : hex[1].length === 8 ? hex[1].slice(6).toLowerCase() !== 'ff' : !(hex[1].length === 3 || hex[1].length === 6)
    const fn = /^(rgba?|hsla?)\((.*)\)$/i.exec(said)
    if (fn) {
      const parts = fn[2].includes('/') ? fn[2].split('/') : fn[2].split(',')
      const alpha = fn[2].includes('/') ? parts[1] : parts.length === 4 ? parts[3] : null
      return alpha !== null && alphaBelowOne(alpha)
    }
    return said === '' || /^(transparent|currentcolor|inherit|initial|unset|none)$/i.test(said) || /gradient\(/i.test(said)
  }
  const seeThrough = body => {
    const backgrounds = [...declared(body, 'background'), ...declared(body, 'background-color')]
    const faded = declared(body, 'opacity').some(alphaBelowOne)
    return { faded, backgrounds, clear: faded || backgrounds.some(value => colorSeeThrough(layersOf(value).at(-1))) }
  }
  const rulesFor = selector => rules.filter(rule => rule.selectors.includes(selector))
  assert.ok(rulesFor('.confirm').some(rule => seeThrough(rule.body).clear), 'the control failed: the reader does not see the confirmation scrim as translucent')
  for (const [plant, verdict] of [['background: #b4404d14;', true], ['background: #b4404dff;', false], ['background: rgb(1 2 3 / 50%);', true], ['background: hsla(0, 0%, 0%, 0.5);', true], ['background: transparent;', true], ['opacity: 0.9;', true], ['background: linear-gradient(#b4404d14, #b4404d14), #ffffff;', false]]) {
    assert.equal(seeThrough(plant).clear, verdict, 'the control failed: the reader misjudges ' + plant)
  }
  const lying = rulesFor('.elsewhere')
  assert.ok(lying.some(rule => /position: absolute/.test(rule.body)), 'the control failed: the banner does not lie over the conversation, so what shows through it is not this check\'s question')
  assert.ok(lying.some(rule => seeThrough(rule.body).backgrounds.length > 0), 'The banner lies over the conversation with no background of its own, so the chat behind it shows through its words')
  const ownRules = rules.filter(rule => rule.selectors.some(selector => selector.startsWith('.elsewhere')))
  const clear = ownRules.filter(rule => seeThrough(rule.body).clear)
  assert.equal(clear.length, 0, 'The banner lies over the conversation and a rule of its own lets the chat behind show through its words: ' + clear.map(rule => rule.selectors.join(', ') + ' { ' + [...seeThrough(rule.body).backgrounds, ...declared(rule.body, 'opacity')].join('; ') + ' }').join(' | '))
  assert.ok(rulesFor('.overlay').some(rule => seeThrough(rule.body).backgrounds.length > 0) && rulesFor('.overlay').every(rule => !seeThrough(rule.body).clear), 'the control failed: the reader calls an opaque overlay translucent')
  console.log('PASS phonebar: on a phone a question from another session is a one-line bar naming the session with Open, unfolds to the whole question and folds back, and lies over the conversation opaque so nothing behind shows through its words; desktop is unchanged')
}

async function gone() {
  const ask = frames.askOf(FRAME)
  const alerts = tree => nodes(tree).filter(node => node.props?.role === 'alert' && textOf(node).includes('is waiting for an answer'))
  banners.timers.length = 0
  const shown = banner([{ id: 's_other', ask }])
  let tree = await shown.settle()
  assert.equal(alerts(tree).length, 1, 'the control failed: a question its session still waits on is not shown')
  assert.ok(!textOf(tree).includes('could not be read'), 'The banner names its session with a read the daemon refuses for a session this page is not watching: ' + textOf(tree))
  const every = banners.timers.filter(timer => timer.ms > 0 && timer.ms <= 10000)
  assert.ok(every.length > 0, 'The banner never asks again whether its session still waits on the question')
  for (const [why, rows] of [
    ['answered at the terminal, the session went on', [{ ...ASKING_ROW, state: 'running' }]],
    ['the session ended', [{ ...ASKING_ROW, live: false, state: 'failed' }]],
    ['the session is gone from the list', []],
  ]) {
    shown.listed.rows = rows
    every.forEach(timer => timer.run())
    tree = await shown.settle()
    assert.equal(alerts(tree).length, 0, 'The banner asks a question absent from the daemon (' + why + ')')
    shown.listed.rows = [ASKING_ROW]
    banners.changed += 1
    tree = await shown.settle()
    assert.equal(alerts(tree).length, 1, 'the control failed: the question did not come back once its session asked again (' + why + ')')
  }
  console.log('PASS gone: the banner names its session from the list, and drops a question once its session no longer waits on it or has ended')
}

function aChild(listed, { opened = [] } = {}) {
  const daemon = {
    reply: async request => {
      if (request.type === 'status') throw new Error(NOT_WATCHING)
      if (request.type === 'list') { sent.push(request); return { sessions: listed.rows } }
      if (request.type === 'perm.decide') { sent.push(request); return { decided: request.answer, call_id: request.call_id } }
      return {}
    },
    ok: async request => { sent.push(request) },
    thisDevice: () => '',
    devices: async () => ({ this_page: { device: null, level: 'admin', locked_to_write: false } }),
    DaemonError: Error,
  }
  const module = harness.load(path.join(harness.src, 'components/ChildAsking.tsx'), {
    level: 'admin',
    globals: { window: { localStorage: storage({}), setInterval: (run, ms) => { banners.timers.push({ run, ms }); return banners.timers.length }, clearInterval: () => {} }, setTimeout, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, TextEncoder, Uint8Array, Uint32Array, DataView, BigInt, parseInt },
    imports: {
      react, 'react/jsx-runtime': jsx, '../daemon': daemon,
      '../reachable': { useTimesReached: () => 0 },
      '../changes': { useTimesChanged: () => banners.changed },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      './pageLevel': { ...levelModule, onPageLevelChanged: listener => { levels.listeners.add(listener); return () => levels.listeners.delete(listener) }, pageLevelChanged: () => levels.listeners.forEach(listener => listener()) },
    },
  })
  return { module, opened }
}

const CHILD_FRAME = { ...FRAME, session_id: 's_child', call_id: 'call_child' }

async function childinplace() {
  banners.timers.length = 0
  const listed = { rows: [{ session_id: 's_child', label: '', first_words: 'Watch the build log', project: '/home/operator/work/2026 run', live: true, state: 'waiting_permission', parent_session: 's_parent' }] }
  const { module, opened } = aChild(listed)
  const mounted = mount(module.default, { id: 's_child', parent: 's_parent', ask: frames.askOf(CHILD_FRAME), onAnswering() {}, onOpenSession: id => opened.push(id) })
  let tree = await mounted.settle()
  const said = textOf(tree)
  assert.ok(said.includes('Watch the build log'), 'The sub-agent is not named by what it was set to do: ' + said)
  assert.ok(!said.includes('2026 run'), 'The sub-agent is named by its folder: ' + said)
  const from = sent.length
  button(tree, 'Allow once').props.onClick()
  tree = await mounted.settle()
  same(opened, [], 'Answering the sub-agent\'s question took the operator out of the parent session')
  same(sent.slice(from).filter(one => one.type === 'perm.decide'), [{ type: 'perm.decide', session_id: 's_child', call_id: 'call_child', answer: 'once', typed: '' }], 'The sub-agent\'s question is not answered in place from the parent')
  const banner = harness.load(path.join(harness.src, 'components/ElsewhereAsks.tsx'), {
    globals: { window: { localStorage: storage({}), setInterval: () => 0, clearInterval: () => {} }, setTimeout, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, TextEncoder, Uint8Array, Uint32Array, DataView, BigInt, parseInt },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { reply: async request => request.type === 'list' ? { sessions: listed.rows } : {}, ok: async () => {}, thisDevice: () => '', devices: async () => ({ this_page: { device: null, level: 'admin', locked_to_write: false } }), DaemonError: Error },
      '../sessionName': { sessionName: label => String(label ?? '') },
      '../reachable': { useTimesReached: () => 0 },
      '../changes': { useTimesChanged: () => 0 },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      './pageLevel': levelModule,
    },
  })
  const over = await mount(banner.default, { asking: [{ id: 's_child', ask: frames.askOf(CHILD_FRAME) }], onScreen: 's_parent', onAnswering() {}, onOpenSession() {} }).settle()
  assert.ok(!nodes(over).some(node => node.props?.role === 'alert' && textOf(node).includes('waiting for an answer')), 'A sub-agent\'s question is also drawn over the parent\'s chat: ' + textOf(over))
  const elsewhere = await mount(banner.default, { asking: [{ id: 's_child', ask: frames.askOf(CHILD_FRAME) }], onScreen: 's_unrelated', onAnswering() {}, onOpenSession() {} }).settle()
  assert.ok(textOf(elsewhere).includes('waiting for an answer'), 'the control failed: a question from a session that is not a sub-agent of the one on screen is not shown')
  console.log('PASS childinplace: a sub-agent\'s question is named by its task and answered in place under the parent, and is not drawn over the parent\'s chat')
}

async function notachild() {
  banners.timers.length = 0
  const rows = [
    { session_id: 's_other', label: '', project: '/home/operator/work', live: true, state: 'waiting_permission' },
    { session_id: 's_elsewhere', label: '', project: '/home/operator/work', live: true, state: 'waiting_permission', parent_session: 's_someone_else' },
  ]
  const { module } = aChild({ rows })
  for (const id of ['s_other', 's_elsewhere']) {
    const tree = await mount(module.default, { id, parent: 's_parent', ask: frames.askOf({ ...FRAME, session_id: id }), onAnswering() {}, onOpenSession() {} }).settle()
    assert.ok(!textOf(tree).includes('Sub-agent'), 'A session that is not a sub-agent of the one on screen is said to be its sub-agent: ' + textOf(tree))
  }
  console.log('PASS notachild: a question from a session that is not a sub-agent of the one on screen is not said to be a sub-agent\'s')
}

async function childgone() {
  banners.timers.length = 0
  const listed = { rows: [{ session_id: 's_child', label: '', project: '/home/operator/work', live: true, state: 'waiting_permission', parent_session: 's_parent' }] }
  const { module, opened } = aChild(listed)
  const mounted = mount(module.default, { id: 's_child', parent: 's_parent', ask: frames.askOf(CHILD_FRAME), onAnswering() {}, onOpenSession: id => opened.push(id) })
  let tree = await mounted.settle()
  assert.match(textOf(tree), /Sub-agent a sub-agent asks:/, 'the control failed: a sub-agent still asking is not said')
  const every = banners.timers.filter(timer => timer.ms > 0 && timer.ms <= 10000)
  assert.ok(every.length > 0, 'The line that a sub-agent is asking is never checked again, so a question withdrawn while the sub-agent runs on stays on the parent\'s page')
  listed.rows = [{ ...listed.rows[0], state: 'running' }]
  every.forEach(timer => timer.run())
  tree = await mounted.settle()
  assert.ok(!textOf(tree).includes('asks:'), 'A sub-agent whose question was withdrawn is still said to be asking: ' + textOf(tree))
  console.log('PASS childgone: the line that a sub-agent is asking goes once the sub-agent no longer waits on a question')
}

async function levelafterunlock() {
  const ask = frames.askOf(FRAME)
  const answers = tree => nodes(tree).filter(node => node.type === 'button').map(textOf)
  const shown = banner([{ id: 's_other', ask }], { level: 'write' })
  let tree = await shown.settle()
  assert.ok(!answers(tree).includes('Allow for this session'), 'the control failed: a page at write is offered a grant for the session')
  shown.listed.level = 'admin'
  assert.ok(levels.listeners.size > 0, 'Nothing on the banner listens for the page level to change, so after Unlock this page it still acts as though the page were at write')
  levels.listeners.forEach(listener => listener())
  tree = await shown.settle()
  assert.ok(answers(tree).includes('Allow for this session'), 'After the page was unlocked to admin the banner still withholds Allow for this session')
  console.log('PASS levelafterunlock: when the page level changes, the banner reads it again and offers what the new level may do')
}

async function absentconfirm() {
  const { confirm, ...withoutConfirm } = FRAME
  assert.equal(confirm, false, 'the control failed: the frame this case drops the field from already asks for a typed confirmation')
  const control = banner([{ id: 's_other', ask: frames.askOf(FRAME) }])
  const answers = tree => nodes(tree).filter(node => node.type === 'button' && node.props.className !== 'btn' && node.props.className !== 'btn ask__explain').map(textOf)
  assert.ok(answers(await control.settle()).includes('Allow for this session'), 'the control failed: a page at Admin is not offered a grant for the session on a frame that says confirm is false')
  const ask = frames.askOf(withoutConfirm)
  assert.equal(ask.confirm, true, 'A question whose frame carries no confirm field is read as one that needs no typed confirmation')
  const shown = banner([{ id: 's_other', ask }])
  const tree = await shown.settle()
  assert.ok(!answers(tree).includes('Allow for this session'), 'A question whose frame carries no confirm field is offered Allow for this session on a page at Admin: ' + answers(tree))
  const from = sent.length
  button(tree, 'Deny').props.onClick()
  await shown.settle()
  same(sent.slice(from).filter(one => one.type !== 'list'), [{ type: 'perm.decide', session_id: 's_other', call_id: 'call_9', answer: 'deny', typed: '' }], 'Deny on a question whose frame carries no confirm field does not answer for this call')
  console.log('PASS absentconfirm: a question whose frame carries no confirm field is read as one that cannot be undone, and the banner offers no grant for the session')
}

async function opened() {
  assert.equal(typeof frames.asksWaiting, 'function', 'The page has no reader for what the daemon says is waiting, so a window that opens never shows a question asked while nothing was attached')
  const waiting = { waiting: [{ kind: 'permission', session_id: 's_other', request: FRAME }, { kind: 'a later kind', session_id: 's_later' }] }
  const asks = frames.asksWaiting(waiting)
  same(Object.keys(asks), ['s_other'], 'What the daemon says is waiting is not read into the questions the page shows, or an item of a kind the page does not know is read as a question')
  same(asks.s_other, frames.askOf(FRAME), 'A waiting question is not read the way the same perm.request frame is read when it arrives live')
  same(frames.asksWaiting({}), {}, 'An answer with nothing waiting is read as a question')
  const shown = banner(frames.askedElsewhere(asks, null))
  let tree = await shown.settle()
  assert.ok(nodes(tree).find(node => node.props.role === 'alert'), 'A question asked while nothing was attached raises no alert on the window that opens next')
  assert.ok(textOf(tree).includes('Fix the build'), 'The alert does not name the session that is waiting: ' + textOf(tree))
  const from = sent.length
  button(tree, 'Deny').props.onClick()
  await shown.settle()
  same(sent.slice(from).filter(one => one.type !== 'list'), [{ type: 'perm.decide', session_id: 's_other', call_id: 'call_9', answer: 'deny', typed: '' }], 'Deny on a question shown to the window that opened next does not answer it the way an attached window would')
  const unread = banner([], { unread: 'The daemon did not answer.' })
  tree = await unread.settle()
  assert.ok(textOf(tree).includes('The daemon did not answer.'), 'When what is waiting could not be read, the page says nothing and looks as though nothing waits')
  console.log('PASS opened: a question asked while nothing was attached is shown to the window that opens next and answered there with perm.decide')
}

const cases = { opened, seen, phonebar, safetyasks, sessiongrant, opensfirst, gone, childgone, notachild, childinplace, levelafterunlock, absentconfirm }
Promise.resolve().then(() => cases[process.argv[2]]()).catch(error => { console.error(error); process.exitCode = 1 })
