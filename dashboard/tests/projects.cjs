const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, classed, button, mount } = require('./render.cjs')

const fixture = JSON.parse(fs.readFileSync(path.join(__dirname, 'project-fixture.json'), 'utf8'))
const PATH = fixture.board.project.path

const CONTRACT_FIELDS = new Set([
  'kind', 'name', 'session_id', 'seq', 'ts', 'by', 'action', 'card', 'title', 'parent', 'detail', 'checks', 'text',
  'person', 'blocks', 'owner', 'index', 'passed', 'proof', 'options', 'to', 'answers',
  'project', 'path', 'lead', 'live_sessions', 'progress', 'total', 'percent', 'pace', 'per_shift', 'shifts_left',
  'bars', 'start', 'needs_you', 'goals', 'owners', 'shifts', 'briefing', 'last', 'done', 'next', 'handoff',
  'rulings', 'at', 'reviewed', 'unreadable', 'definition_unreadable', 'missing', 'partial', 'id', 'column', 'border', 'added_at', 'added_by', 'updated_at',
  'cards', 'slope', 'doing', 'queued', 'waiting', 'last_seen', 'idle_minutes', 'end', 'records', 'checks_passed',
  'cards_done', 'authors', 'whole', 'grant_scope', 'folder_scope', 'facts', 'details', 'prompt_kind', 'heading', 'confirm', 'needs_user_password', 'from_percent', 'to_percent', 'goal', 'from', 'since', 'holds', 'call_id', 'tool', 'summary',
  'open', 'working', 'waiting_for_you', 'waiting_on_permission', 'waiting_on_question', 'starting', 'said',
  'asks', 'sessions', 'shift', 'files', 'files_truncated', 'settings', 'key', 'value', 'cleared', 'written_to', 'ignored_fields', 'more', 'created', 'project_path', 'project_id', 'share_deleted', 'removed', 'folder_kept', 'regrant', 'command', 'instruction', 'source', 'copies', 'copy_of', 'keeps', 'coordinator', 'coordinator_file', 'running', 'started', 'state', 'last_turn_failed', 'needs_the_operator', 'identity', 'accepted',
])
const invented = new Set()
const ticks = { sessions: 0 }
const timers = []
const allSent = []
process.on('exit', code => { if (code === 0 && !process.exitCode) for (const request of allSent) console.log('SENT ' + JSON.stringify(request)) })
const NOT_FIELDS = new Set(['then', 'toJSON', 'constructor', 'length', '$$typeof'])
function guarded(value) {
  if (value === null || typeof value !== 'object') return value
  return new Proxy(value, {
    get(target, prop, receiver) {
      if (typeof prop === 'string' && !Array.isArray(target) && !NOT_FIELDS.has(prop) && !CONTRACT_FIELDS.has(prop) && !(prop in Object.prototype)) {
        invented.add(prop)
      }
      return guarded(Reflect.get(target, prop, receiver))
    },
  })
}
const copy = value => JSON.parse(JSON.stringify(value))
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


function page({ name = undefined, open = null, level = 'admin', device = '', fail = null, board = value => value, report = value => value, written = { seq: 999 }, refuse = {}, sessions = [{ id: 's_atlas1', label: 'Project log', state: 'running', lastActivity: 'a minute ago', live: true }, { id: 's_old', label: 'Old work', state: 'ended', lastActivity: 'last week', live: false }] } = {}) {
  invented.clear()
  const asked = []
  const watchers = new Set()
  const opened = []
  const started = []
  const daemon = {
    reply: async request => {
      asked.push(request)
      allSent.push(request)
      if (fail !== null) throw new Error(fail)
      if (refuse[request.type] !== undefined) throw new Error(refuse[request.type])
      if (request.type === 'perm.decide') return { needs_pin: true, message: 'This needs this device\'s PIN.', challenge: CHALLENGE, call_id: request.call_id }
      if (request.type === 'project.ask') return guarded({ session_id: 's_coord9', started: true })
      if (request.type === 'project.settings') return guarded({ project_path: request.project_path, settings: [{ key: 'max_tool_calls_per_turn', value: '40' }, { key: 'paste_collapse_threshold', value: null }] })
      if (request.type === 'project.setting.set') return guarded({ key: request.key, value: request.value, cleared: request.value === '', written_to: request.project_path + '/.resolute/config.toml' })
      if (request.type === 'project.board') return guarded(board(copy(fixture.board)))
      if (request.type === 'project.report') {
        const goal = fixture.board.goals.find(one => one.id === request.card)
        if (goal !== undefined) {
          const { cards, progress, slope, shifts_left, ...card } = copy(goal)
          return guarded({ card, goal: null, records: [], asks: [], sessions: [], files: [] })
        }
        if (request.card === undefined) return guarded(copy(fixture.shift))
        const held = copy(fixture.card)
        held.card.id = request.card
        return guarded(report(held))
      }
      if (request.type === 'project.log') {
        if (request.before === undefined) return guarded(copy(fixture.log))
        return guarded({ records: [{ seq: 100, ts: '1998-10-03T09:00:00Z', by: { kind: 'person', name: 'Owner' }, action: 'add', card: 'c1', title: 'Launch the site', parent: null, detail: '', checks: [], blocks: [] }], more: false, unreadable: 1 })
      }
      if (request.type === 'project.add') return { card: 'c99', ...written }
      return guarded(copy(written))
    },
    ok: async request => { asked.push(request); allSent.push(request); if (refuse[request.type] !== undefined) throw new Error(refuse[request.type]) },
    watch: fn => { watchers.add(fn); return () => watchers.delete(fn) },
    thisDevice: () => device,
    devices: async fields => ({ this_page: { device: device || null, level, locked_to_write: false }, asked: fields }),
    DaemonError: Error,
  }
  const imports = {
    react, 'react/jsx-runtime': jsx, '../daemon': daemon,
    '../reachable': { useTimesReached: () => 0 },
    '../changes': { useTimesChanged: kind => ticks[kind] ?? 0 },
    '../submitOnce': { useSubmitOnce: () => work => () => work() },
  }
  const module = harness.load(path.join(harness.src, 'components/ProjectPage.tsx'), {
    level: () => level,
    globals: { window: { localStorage: storage({ 'resolute.signing_secret': SECRET }), setTimeout: (run, ms) => { timers.push({ run, ms, live: true }); return timers.length }, clearTimeout: id => { if (timers[id - 1]) timers[id - 1].live = false } }, setTimeout, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, TextEncoder, Uint8Array, Uint32Array, DataView, BigInt, parseInt },
    imports,
  })
  const props = {
    path: PATH,
    ...(name === undefined ? {} : { name }),
    sessions,
    onBack() {},
    onOpenSession: open ?? (id => { opened.push(id) }),
    onNewSession: async where => { started.push(where) },
  }
  const mounted = mount(module.default, props)
  const deliver = message => { for (const fn of [...watchers]) fn(message) }
  return { asked, opened, started, settle: mounted.settle, deliver, get tree() { return mounted.tree } }
}

const same = (actual, expected, message) => assert.equal(JSON.stringify(actual), JSON.stringify(expected), message)

function noInvented() {
  assert.deepEqual([...invented], [], 'The page read fields the contract does not have: ' + [...invented].join(', '))
}

async function layout() {
  const shown = page()
  const tree = await shown.settle()
  assert.deepEqual(shown.asked.map(request => request.type), ['project.board'])
  assert.equal(shown.asked[0].project_path, PATH)
  assert.equal(textOf(nodes(tree).find(node => node.type === 'h1')), 'Lighthouse')
  assert.match(textOf(classed(tree, 'pp-where')), /\/home\/operator\/Lighthouse · lead: Atlas/)
  assert.deepEqual(nodes(tree).filter(node => node.type === 'h2').map(node => textOf(node).replace(/\s+/g, ' ').trim()), [
    'What needs you 6 · border = what it holds up',
    'Briefing',
    "What's moving by goalBy goalBy ownerBy time",
    'By owner and time',
  ], 'The sections are not in the display order')
  const ring = textOf(classed(tree, 'pp-ring'))
  assert.match(ring, new RegExp('^' + fixture.board.progress.percent + '%'), 'The ring does not show the board progress')
  const items = classed(tree, 'pp-item')
  assert.deepEqual(items.map(item => item.props.className.split(' ').find(name => name.startsWith('pp--'))), fixture.board.needs_you.map(item => 'pp--' + item.border),
    'What needs you must carry each item\'s border as its own border color, in the order the daemon gave')
  assert.match(textOf(items[0]), /^Decision: should agent update/)
  assert.match(textOf(items[1]), /^Bash is asking to run/)
  assert.match(textOf(items[5]), /^Review: "Manifest refusals" is ready, 6 of 7 checks pass\./)
  assert.match(textOf(items[0]), /Atlas \(agent\) · card "agent update keeps state\?" · holding up 3 cards now/)
  assert.match(textOf(items[5]), /nothing waits on it/)
  const briefs = classed(tree, 'pp-brief')
  assert.deepEqual(briefs.map(brief => textOf(classed(brief, 'pp-brief__h')).replace('Full report ›', '').trim()), ['Last time', 'Done', 'Next'])
  assert.match(textOf(briefs[0]), /Day shift, 9 h, Atlas \(agent\) solo\. 22 checks passed; 3 cards done\./)
  assert.match(textOf(briefs[1]), /Config check covers allDelivery plan approvedDevices pair once/)
  assert.match(textOf(briefs[2]), /and 2 more/)
  const rows = classed(tree, 'pp-row').filter(row => !row.props.className.includes('pp-row--head'))
  const live = fixture.board.goals.filter(goal => goal.column !== 'dropped')
  assert.deepEqual(rows.map(row => textOf(classed(row, 'pp-goal')[0].props.children[0])), live.map(goal => goal.title))
  for (const [index, goal] of live.entries()) {
    const cells = classed(rows[index], 'pp-cell')
    assert.equal(cells.length, 4, 'Each goal row has one cell per column')
    for (const [at, column] of ['next', 'doing', 'waiting', 'done'].entries()) {
      const want = goal.cards.filter(card => card.column === column).map(card => card.title)
      const got = classed(cells[at], 'pp-card__t').map(textOf)
      assert.deepEqual(got, want, goal.title + ' / ' + column + ': the card is not in the column the daemon derived')
    }
    const bar = nodes(classed(rows[index], 'pp-prog')[0]).find(node => node.type === 'i')
    assert.equal(bar.props.style.width, goal.progress.percent + '%', goal.title + ': the row progress is not the goal progress')
    for (const card of goal.cards.filter(one => one.column !== 'dropped')) {
      const tile = classed(rows[index], 'pp-card').find(node => textOf(classed(node, 'pp-card__t')) === card.title)
      const want = card.border === null ? undefined : 'pp--' + card.border
      assert.equal(tile.props.className.split(' ').find(name => name.startsWith('pp--')), want, card.title + ': the card border is not the one the daemon derived')
    }
  }
  assert.ok(!textOf(tree).includes('Mirror on a second host'), 'A dropped card is still on the board')
  assert.equal(classed(tree, 'pp-split').length, 1, 'The by-goal lens shows the other two lenses under the board')
  noInvented()
  console.log('PASS layout: header, slope, what needs you in border order, three briefing cards, ' + rows.length + ' goal rows with every card in its derived column and border, no field outside the contract read')
}

async function lenses() {
  const shown = page()
  let tree = await shown.settle()
  button(tree, 'By owner').props.onClick()
  tree = await shown.settle()
  assert.equal(classed(tree, 'pp-row').length, 0, 'The by-owner lens draws the goal board')
  const owners = classed(tree, 'pp-owner')
  assert.deepEqual(owners.map(row => textOf(nodes(row).find(node => node.type === 'b')).slice(1)), fixture.board.owners.map(row => row.owner.name + row.owner.kind))
  assert.match(textOf(owners[3]), /idle 40 min · 2 cards queued for Juno/)
  assert.match(textOf(owners[0]), /Order list and stock counts 3\/8/)
  button(tree, 'By time').props.onClick()
  tree = await shown.settle()
  const shifts = classed(tree, 'pp-shift')
  assert.equal(shifts.length, fixture.board.shifts.length, 'The by-time lens lists every shift')
  assert.match(textOf(shifts[1]), /Backlog 31% → 57%/)
  button(tree, 'By goal').props.onClick()
  tree = await shown.settle()
  assert.ok(classed(tree, 'pp-row').length > 0)
  noInvented()
  console.log('PASS lenses: by goal, by owner and by time draw the same board three ways')
}

async function actions() {
  const shown = page()
  let tree = await shown.settle()
  const items = classed(tree, 'pp-item')
  button(items[0], 'Keep its state').props.onClick()
  button(items[1], 'Allow once').props.onClick()
  button(items[5], 'Accept').props.onClick()
  tree = await shown.settle()
  button(classed(tree, 'pp-item')[5], 'Pass this check').props.onClick()
  await shown.settle()
  const sent = shown.asked.filter(request => request.type !== 'project.board')
  same(sent, [
    { type: 'project.note', project_path: PATH, text: 'Keep its state', card: 'c11', answers: 188 },
    { type: 'perm.decide', session_id: 's_juno1', call_id: 'call_7', answer: 'once', typed: '' },
    { type: 'project.check', project_path: PATH, card: 'c15', index: 6 },
  ], 'Each item in what needs you answers in place through the message the contract names')
  shown.asked.length = 0
  tree = shown.tree
  button(tree, '+ Goal').props.onClick()
  tree = await shown.settle()
  nodes(tree).find(node => node.type === 'input' && node.props['aria-label'] === 'Goal title').props.onChange({ target: { value: 'Ship the boot unit' } })
  tree = await shown.settle()
  button(tree, 'Add the goal').props.onClick()
  tree = await shown.settle()
  same(shown.asked.filter(request => request.type === 'project.add'), [{ type: 'project.add', project_path: PATH, title: 'Ship the boot unit' }])
  button(tree, '+ Card').props.onClick()
  tree = await shown.settle()
  nodes(tree).find(node => node.type === 'input' && node.props['aria-label'] === 'Card title').props.onChange({ target: { value: 'Watchdog restarts the daemon' } })
  tree = await shown.settle()
  assert.equal(button(tree, 'Add the card').props.disabled, true, 'A card with no goal and no check can be added')
  same(nodes(nodes(tree).find(node => node.type === 'select')).filter(node => node.type === 'option' && node.props.value !== '').map(node => node.props.value),
    fixture.board.goals.filter(goal => goal.column !== 'dropped').map(goal => goal.id), 'A new card is offered goals the board does not have')
  nodes(tree).find(node => node.type === 'select').props.onChange({ target: { value: 'c2' } })
  nodes(tree).find(node => node.type === 'textarea').props.onChange({ target: { value: 'kill -9 is followed by a restart\n\n  the restart is in the log  ' } })
  tree = await shown.settle()
  button(tree, 'Add the card').props.onClick()
  tree = await shown.settle()
  same(shown.asked.filter(request => request.type === 'project.add').at(-1),
    { type: 'project.add', project_path: PATH, title: 'Watchdog restarts the daemon', parent: 'c2', checks: ['kill -9 is followed by a restart', 'the restart is in the log'] })
  nodes(tree).find(node => node.type === 'input' && node.props['aria-label'] === 'Say what you want done').props.onChange({ target: { value: 'Take the backlog first' } })
  tree = await shown.settle()
  button(tree, 'Ask').props.onClick()
  tree = await shown.settle()
  same(shown.asked.filter(request => request.type === 'project.ask').at(-1), { type: 'project.ask', project_path: PATH, text: 'Take the backlog first' })
  button(tree, 'New session').props.onClick()
  await shown.settle()
  assert.deepEqual(shown.started, [PATH], 'New session starts a session in this project')
  noInvented()
  console.log('PASS actions: a decision answered in one click, a permission answered in place, a review accepted on its named check; + Goal, + Card, Ask and New session send what the contract names')
}

async function reports() {
  const shown = page()
  let tree = await shown.settle()
  const tile = classed(tree, 'pp-card').find(node => textOf(classed(node, 'pp-card__t')) === 'Per-device scope')
  tile.props.onClick()
  tree = await shown.settle()
  same(shown.asked.at(-1), { type: 'project.report', project_path: PATH, card: 'c10' })
  const detail = classed(tree, 'pp-detail')
  assert.equal(detail.length, 1, 'Clicking a card opened no report')
  assert.equal(classed(detail[0], 'pp-ok').length, 4, 'The report does not show the passed checks')
  assert.equal(classed(detail[0], 'pp-no').filter(node => !textOf(node).startsWith('Open question')).length, 3)
  assert.match(textOf(detail[0]), /Open question from Wren \(agent\), .*: Should a paired phone see automations\? \(Yes \/ No\)/, 'An open question on the card is not shown with its options')
  assert.match(textOf(detail[0]), /Goal "Mobile app" · owner Wren \(agent\) · since .* · 4 of 7 checks pass \(57%\)/)
  assert.match(textOf(detail[0]), /Wren \(agent\) · check passed: the page shows each device's scope \(page shows scope\)/)
  button(detail[0], "Open the session of Wren (agent)").props.onClick()
  assert.deepEqual(shown.opened, ['s_wren1'])
  classed(tree, 'pp-brief')[0].props.onClick()
  tree = await shown.settle()
  same(shown.asked.at(-1), { type: 'project.report', project_path: PATH, shift: 1 }, 'Last time does not open the report of the shift the briefing names')
  assert.match(textOf(classed(tree, 'pp-detail')[0]), /Atlas \(agent\) · handoff: Delivery plan approved/)
  const before = shown.asked.length
  classed(tree, 'pp-brief')[2].props.onClick()
  tree = await shown.settle()
  assert.equal(shown.asked.length, before)
  assert.match(textOf(classed(tree, 'pp-detail')[0]), /Next○ The four actions as a tool · Atlas/)
  classed(tree, 'pp-goal')[0].props.onClick()
  await shown.settle()
  same(shown.asked.at(-1), { type: 'project.report', project_path: PATH, card: 'c1' }, 'A goal does not open its own report')
  noInvented()
  console.log('PASS reports: a card, a goal and the three where-we-are cards each open their own full report')
}

async function changed() {
  const shown = page()
  await shown.settle()
  shown.deliver({ type: 'project.changed', project_path: '/home/operator/elsewhere' })
  await shown.settle()
  assert.equal(shown.asked.filter(request => request.type === 'project.board').length, 1, 'Another project changing re-read this board')
  shown.deliver({ type: 'project.changed', project_path: PATH })
  await shown.settle()
  assert.equal(shown.asked.filter(request => request.type === 'project.board').length, 2, 'project.changed for this project did not re-read the board')
  console.log('PASS changed: project.changed re-reads this board and only this one')
}

async function coordinatorfile() {
  const unread = '/home/operator/.resolute/coordinators.json does not read (expected value at line 1 column 1), so it was left as it is rather than written over. Repair or remove it and act again.'
  const broken = page({ board: board => ({ ...board, project: { ...board.project, coordinator: null, coordinator_file: unread } }) })
  let tree = await broken.settle()
  const alert = nodes(tree).find(node => node.props.role === 'alert' && textOf(node).includes('coordinators.json'))
  assert.ok(alert, 'A record of coordinators the daemon could not read is not said on the board')
  assert.match(textOf(alert), /Ask is not offered/, 'The board does not say what the unreadable record stops')
  assert.ok(textOf(alert).includes(unread), 'The board does not say which file to repair, in the daemon\'s words')
  assert.ok(!nodes(tree).some(node => node.type === 'button' && textOf(node) === 'Ask'), 'Ask is offered while the record of coordinators cannot be read')
  const pills = nodes(tree).filter(node => typeof node.props?.className === 'string' && node.props.className.startsWith('pp-pill')).map(textOf)
  assert.ok(!pills.some(pill => /No coordinator/.test(pill)), 'The board says there is no coordinator when it cannot read who the coordinator is: ' + JSON.stringify(pills))
  assert.ok(pills.some(pill => /Coordinator not known/.test(pill)), 'The board does not say the coordinator is not known: ' + JSON.stringify(pills))
  const fine = page()
  tree = await fine.settle()
  assert.ok(nodes(tree).some(node => node.type === 'button' && textOf(node) === 'Ask'), 'The control failed: Ask is not offered on a board whose coordinators read')
  assert.ok(!nodes(tree).some(node => node.props.role === 'alert' && textOf(node).includes('coordinators')), 'A record that reads is said to have failed')
  noInvented()
  console.log('PASS coordinatorfile: a record of coordinators that cannot be read is said with the file to repair, and Ask is not offered')
}

async function refused() {
  const shown = page({ fail: 'unknown message type project.board' })
  const tree = await shown.settle()
  const alert = nodes(tree).find(node => node.props.role === 'alert')
  assert.ok(alert, 'A board the daemon would not give is not said')
  assert.equal(textOf(alert), 'unknown message type project.board')
  console.log('PASS refused: a board the daemon refuses is said in its own words')
}

async function look() {
  const css = fs.readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
  const html = fs.readFileSync(path.join(harness.src, '../index.html'), 'utf8')
  assert.ok(!/url\(\s*['"]?(https?:)?\/\//.test(css) && !/@import/.test(css), 'The page styles fetch from the network')
  assert.ok(!/<link[^>]+href=["']?(https?:)?\/\//.test(html), 'The page fetches a stylesheet or font from the network')
  const face = css.match(/@font-face\s*{[^}]*font-family:\s*'Cinzel'[^}]*src:\s*url\('([^']+)'\)/)
  assert.ok(face, 'Cinzel is not declared from a file in the build')
  assert.ok(fs.existsSync(path.join(harness.src, face[1])), face[1] + ' is not in the build')
  const rule = selector => {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
    const found = new RegExp('\n(?:[^{}]*,\\s*)?' + escaped + '(?:\\s*,[^{}]*)?\\s*\\{').exec(css)
    assert.ok(found, selector + ' has no rule')
    return css.slice(found.index, css.indexOf('}', found.index))
  }
  assert.match(rule('.pp-head h1'), /font-family: 'Cinzel'/)
  assert.match(rule('.pp h2'), /font-family: 'Cinzel'/)
  for (const [border, rgb] of [['red', '180, 64, 77'], ['amber', '196, 161, 96'], ['sage', '110, 156, 133']]) {
    assert.ok(css.includes('--pp-' + border + ': ' + rgb + ';'), border + ' is not the border color')
    assert.match(rule('.pp-glass.pp--' + border), new RegExp('border: 1px solid rgba\\(var\\(--pp-' + border + '\\)[^;]*;[\\s\\S]*box-shadow: 0 0 '), border + ' border has no glow')
  }
  assert.match(rule('.pp-glass'), /backdrop-filter: blur\(26px\)/)
  assert.match(rule('.pp-orbs i'), /filter: blur\(90px\)/)
  for (const color of ['--pp-claret: #82202f', '--pp-sapphire: #16284a', '--pp-ivory: #ece6da', '--pp-champ: #c9b48d']) {
    assert.ok(css.includes(color), color + ' is missing')
  }
  console.log('PASS look: Cinzel from the build, no network fetch, claret/sapphire/ivory/champagne, frosted glass over blurred fields, crimson/amber/sage borders with a glow')
}

async function rules() {
  const shown = page()
  let tree = await shown.settle()
  const items = classed(tree, 'pp-item')
  const byKind = kind => items.filter((item, at) => fixture.board.needs_you[at].kind === kind)
  for (const kind of ['permission', 'session_question']) {
    const [item] = byKind(kind)
    assert.ok(item.props.className.includes('pp--red'), kind + ' is not drawn red: a session is stopped on it now')
    assert.match(textOf(classed(item, 'pp-from')), /· a session is stopped on it now$/, kind + ' does not say a session is stopped on it')
  }
  const loose = items[fixture.board.needs_you.findIndex(item => item.kind === 'question' && item.card === null)]
  assert.ok(loose.props.className.includes('pp--sage'), 'A question on no card is not sage')
  assert.match(textOf(classed(loose, 'pp-from')), /^Wren \(agent\) · the project · nothing waits on it$/, 'A question on no card claims to hold something up')
  const onCard = items[fixture.board.needs_you.findIndex(item => item.kind === 'question' && item.card !== null)]
  assert.match(textOf(classed(onCard, 'pp-from')), /· will hold up 2 cards$/)
  assert.match(textOf(byKind('session_question')[0]), /^Session question: The session is asking a question\. Open it to answer\./)

  const dropped = fixture.board.goals.filter(goal => goal.column === 'dropped')
  const hidden = dropped.flatMap(goal => [goal.title, ...goal.cards.map(card => card.title)])
  assert.ok(hidden.length >= 3, 'The fixture holds no dropped goal with cards, so this proves nothing')
  for (const lens of ['By goal', 'By owner', 'By time']) {
    button(tree, lens).props.onClick()
    tree = await shown.settle()
    for (const title of hidden) assert.ok(!textOf(tree).includes(title), lens + ': "' + title + '" belongs to a dropped goal and is on the page')
  }
  button(tree, 'By goal').props.onClick()
  tree = await shown.settle()
  button(tree, '+ Card').props.onClick()
  tree = await shown.settle()
  const offered = nodes(nodes(tree).find(node => node.type === 'select')).filter(node => node.type === 'option').map(node => node.props.value)
  for (const goal of dropped) assert.ok(!offered.includes(goal.id), 'A card can be added under the dropped goal ' + goal.title)

  button(classed(tree, 'pp-item').at(-1), 'Accept').props.onClick()
  tree = await shown.settle()
  button(classed(tree, 'pp-item').at(-1), 'Pass this check').props.onClick()
  tree = await shown.settle()
  nodes(classed(tree, 'pp-item')[0]).find(node => node.type === 'button' && textOf(node) === 'Start it fresh').props.onClick()
  const question = classed(tree, 'pp-item')[3]
  nodes(question).find(node => node.type === 'input').props.onChange({ target: { value: 'The company account' } })
  tree = await shown.settle()
  button(classed(tree, 'pp-item')[3], 'Answer').props.onClick()
  nodes(tree).find(node => node.type === 'input' && node.props['aria-label'] === 'Say what you want done').props.onChange({ target: { value: 'Ship on Friday' } })
  tree = await shown.settle()
  button(tree, 'Ask').props.onClick()
  await shown.settle()
  const sent = shown.asked.filter(request => request.type !== 'project.board')
  same(sent.find(request => request.type === 'project.check'), { type: 'project.check', project_path: PATH, card: 'c15', index: 6 }, 'Accept does not pass the card\'s first open person check')
  same(sent.filter(request => request.type === 'project.note').map(request => [request.text, request.answers ?? null, request.kind ?? 'note']),
    [['Start it fresh', 188, 'note'], ['The company account', 214, 'note']],
    'An answer is a note answering the question\'s seq, never an ask')
  same(sent.filter(request => request.type === 'project.ask'), [{ type: 'project.ask', project_path: PATH, text: 'Ship on Friday' }], 'What the operator wants done goes to the coordinator as project.ask')
  for (const request of sent) assert.ok(!('by' in request), request.type + ' names who did it; the daemon stamps that, never the page')
  noInvented()
  console.log('PASS rules: permission and session questions red and stopped, a card-less question sage with nothing held, a dropped goal and its cards nowhere, Accept passes the first open person check, answers are the operator\'s notes')
}

async function replies() {
  const capped = page({ board: board => ({ ...board, unreadable: Array.from({ length: 200 }, (_, i) => i + 3) }), written: { seq: 1000, ignored_fields: ['priority'] } })
  let tree = await capped.settle()
  const said = textOf(nodes(tree).find(node => node.props.role === 'status' && textOf(node).includes('not read')))
  assert.match(said, /^200 or more lines of the project log not read/, 'A list cut at 200 lines is counted as exactly that many')
  assert.match(said, /line 3, 4, .*, 202, and any after those\.$/)
  button(tree, '+ Goal').props.onClick()
  tree = await capped.settle()
  nodes(tree).find(node => node.type === 'input' && node.props['aria-label'] === 'Goal title').props.onChange({ target: { value: 'A goal' } })
  tree = await capped.settle()
  button(tree, 'Add the goal').props.onClick()
  tree = await capped.settle()
  const alert = nodes(tree).find(node => node.props.role === 'alert')
  assert.ok(alert, 'The daemon said it did not read a field and the page said nothing')
  assert.equal(textOf(alert), 'Ignored by the daemon: priority.')
  const short = page({ board: board => ({ ...board, unreadable: [7, 9] }) })
  assert.match(textOf(nodes(await short.settle()).find(node => node.props.role === 'status' && textOf(node).includes('not read'))), /^2 lines of the project log not read: line 7, 9\.$/)
  console.log('PASS replies: a capped unreadable list says so, and a field the daemon did not read is named')
}

function projectsList({ created = true, listed = { projects: [], unreadable: [] }, writable = true, refuse = {}, plan = { folder: '/home/operator/Lighthouse', files: 12, bytes: 3400, name: 'Lighthouse', sessions_open: [], plan: '66306-1184-31' }, startRefused = null, removedReply = { removed: true, folder_kept: true, share_deleted: false }, moved = { project_id: 'p_moved', project_path: '/home/operator/found', from: '/home/operator/moved', regrant: [] } } = {}) {
  invented.clear()
  const asked = []
  const started = []
  const daemon = {
    reply: async request => {
      asked.push(request)
      allSent.push(request)
      if (refuse[request.type] !== undefined) throw new Error(refuse[request.type])
      if (request.type === 'projects') return listed
      if (request.type === 'directory.check') return { writable }
      if (request.type === 'project.delete.plan') return plan
      if (request.type === 'project.move') return guarded(copy(moved))
      if (request.type === 'project.remove') return guarded(copy({ project_path: request.project_path, ...removedReply }))
      if (request.type === 'project.create') return guarded({ project_path: request.path ?? '/home/operator/Projects/' + request.name, created })
      if (request.type === 'project.board') return guarded(copy({ ...fixture.board, project: { ...fixture.board.project, path: request.project_path } }))
      return { seq: 999 }
    },
    ok: async request => { asked.push(request) },
    watch: () => () => {},
    thisDevice: () => '',
    devices: async () => ({ this_page: { device: null, level: 'admin', locked_to_write: false } }),
    DaemonError: Error,
  }
  const module = harness.load(path.join(harness.src, 'components/Projects.tsx'), {
    level: 'admin',
    globals: { window: { setTimeout: () => 0, clearTimeout: () => {} }, Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array },
    imports: {
      react, 'react/jsx-runtime': jsx, '../daemon': daemon,
      '../reachable': { useTimesReached: () => 0 },
      '../changes': { useTimesChanged: () => 0 },
      '../sessionName': { sessionName: label => String(label ?? ''), startedAt: () => '' },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  const props = { onOpenSession() {}, onNewSession: async where => { started.push(where); if (startRefused !== null) throw new Error(startRefused) } }
  const mounted = mount(module.default, props)
  return { asked, started, settle: mounted.settle }
}

const CARD_ROW = {
  path: '/home/operator/Lighthouse',
  project_id: 'p_light',
  exists: true,
  sessions: 3,
  live: 2,
  last_activity: '',
  closed: false,
  template: 'research',
  board: { goals: 2, cards: 5, open_cards: 3, open_questions: 1, passed: 4, total: 10, percent: 40 },
  rows: [
    { session_id: 's_one', label: 'Reading', state: 'waiting_user_input', state_said: 'waiting for your next message', live: true },
    { session_id: 's_two', label: 'Sources', state: 'running', state_said: 'working', live: true },
    { session_id: 's_old', label: 'Old', state: 'completed', state_said: 'completed', live: false },
  ],
}

async function projectcards() {
  const list = projectsList({ listed: { projects: [CARD_ROW, { ...CARD_ROW, path: '/home/operator/Shelved', project_id: 'p_shelved', closed: true, rows: [] }], unreadable: [] } })
  const tree = await list.settle()
  const card = nodes(tree).find(node => node.props['aria-label'] === 'Lighthouse')
  assert.ok(card, 'A project is not drawn as a card named for its folder')
  assert.ok(card.props.className.includes('project--research'), 'The card does not carry its template: ' + card.props.className)
  assert.equal(textOf(classed(card, 'project__name')[0]), 'Lighthouse')
  assert.equal(textOf(classed(card, 'project__path')[0]), '/home/operator/Lighthouse')
  assert.equal(textOf(classed(card, 'project__board')[0]), '2 goals · 40% of checks pass · 3 open cards · 1 open question', 'The card does not say where the board stands')
  assert.equal(textOf(classed(card, 'project__now')[0]), '2 sessions open: 1 waiting for you, 1 working', 'The card does not say what its open sessions are doing')
  assert.ok(!nodes(tree).some(node => node.props['aria-label'] === 'Shelved'), 'A closed project is drawn among the open ones')
  const closed = nodes(tree).find(node => node.props['aria-label'] === 'Closed projects')
  assert.ok(closed && textOf(closed).includes('/home/operator/Shelved'), 'A closed project is not listed under Closed projects')
  button(closed, 'Reopen').props.onClick()
  await list.settle()
  same(list.asked.find(request => request.type === 'project.reopen'), { type: 'project.reopen', project_path: '/home/operator/Shelved', project_id: 'p_shelved' })
  const empty = projectsList()
  const none = await empty.settle()
  assert.match(textOf(none), /No projects yet\./)
  assert.match(textOf(none), /A project is a folder with a board/, 'The empty list does not say what a project is')
  button(none, 'Create your first project').props.onClick()
  assert.ok(nodes(await empty.settle()).some(node => node.props['aria-label'] === 'New project'), 'Create your first project opens no form')
  console.log('PASS projectcards: each project is a card with its name, path, template, board and what its sessions are doing; closed ones apart with Reopen; an empty list invites the first')
}

async function projectnames() {
  const list = projectsList({ listed: { projects: [{ ...CARD_ROW, name: 'field-notes' }, { ...CARD_ROW, path: '/home/operator/plain-folder', project_id: 'p_plain' }], unreadable: [] } })
  const tree = await list.settle()
  const named = nodes(tree).find(node => node.props['aria-label'] === 'field-notes')
  assert.ok(named, 'A project card is named for its folder, not its definition')
  assert.equal(textOf(classed(named, 'project__name')[0]), 'field-notes', 'A project card is headed by its folder, not its definition')
  assert.equal(textOf(classed(named, 'project__path')[0]), '/home/operator/Lighthouse', 'A card named by its definition does not say where the project lies')
  assert.ok(!nodes(tree).some(node => node.props['aria-label'] === 'Lighthouse'), 'A project with a defined name is named for its folder')
  const plain = nodes(tree).find(node => node.props['aria-label'] === 'plain-folder')
  assert.ok(plain, 'control: a project with no definition is not named for its folder')
  assert.equal(textOf(classed(plain, 'project__name')[0]), 'plain-folder')
  const shown = page({ board: value => ({ ...value, project: { ...value.project, name: 'field-notes' } }) })
  const titled = await shown.settle()
  assert.equal(textOf(nodes(titled).find(node => node.type === 'h1')), 'field-notes', 'The project page is not titled by the name the daemon gave')
  noInvented()
  console.log('PASS projectnames: a project card and the project page are named by the project\'s definition, and a project with none by its folder')
}

async function createstart() {
  const list = projectsList()
  let tree = await list.settle()
  button(tree, 'New project').props.onClick()
  tree = await list.settle()
  const made = nodes(tree).find(node => node.props['aria-label'] === 'What will be created')
  assert.ok(made && textOf(made).includes('.resolute/project.toml') && textOf(made).includes('.resolute/context.md'), 'The form does not say what it will create: ' + (made ? textOf(made) : 'nothing'))
  nodes(tree).find(node => node.type === 'input' && node.props.value === 'research').props.onChange()
  tree = await list.settle()
  const research = textOf(nodes(tree).find(node => node.props['aria-label'] === 'What will be created'))
  assert.ok(research.includes('sources/') && research.includes('notes/'), 'The research template\'s folders are not in what will be created: ' + research)
  for (const line of classed(tree, 'newProject__purpose').map(textOf)) assert.ok(line.length > 10, 'A template does not say what it is for')
  nodes(tree).find(node => node.type === 'input' && node.props.placeholder === 'my-project').props.onChange({ target: { value: 'garden' } })
  tree = await list.settle()
  button(tree, 'Create and start a session').props.onClick()
  await list.settle()
  same(list.asked.find(request => request.type === 'project.create'), { type: 'project.create', name: 'garden', template: 'research' })
  same(list.started, ['/home/operator/Projects/garden'], 'Create and start a session did not start a session in the new project')
  console.log('PASS createstart: the form says what it will create, project.toml included, and Create and start a session makes the project and starts a session in it')
}

async function startrefused() {
  const why = 'No session was started: the daemon is at its limit of 8 sessions. End one, then start again.'
  for (const refusal of [why, null]) {
    const list = projectsList({ startRefused: refusal })
    let tree = await list.settle()
    button(tree, 'New project').props.onClick()
    tree = await list.settle()
    nodes(tree).find(node => node.type === 'input' && node.props.placeholder === 'my-project').props.onChange({ target: { value: 'garden' } })
    tree = await list.settle()
    button(tree, 'Create and start a session').props.onClick()
    tree = await list.settle()
    same(list.started, ['/home/operator/Projects/garden'], 'the control failed: Create and start a session did not try to start one')
    const said = nodes(tree).filter(node => node.props?.role === 'status').map(textOf).join(' ')
    if (refusal !== null) assert.ok(said.includes(why), 'A session that could not be started in the new project is not said on the page it opened: ' + said)
    else assert.ok(!said.includes('No session was started'), 'control: a start that went through is said to have failed')
  }
  console.log('PASS startrefused: when Create and start a session makes the project but the start is refused, the new project\'s page says why')
}

async function lifecycle() {
  const list = projectsList({ listed: { projects: [CARD_ROW], unreadable: [] }, refuse: { 'project.remove': 'The project could not be removed: projects.json could not be locked.' } })
  let tree = await list.settle()
  const card = () => nodes(tree).find(node => node.props['aria-label'] === 'Lighthouse')
  assert.match(textOf(card()), /keeps its folder, board and history/, 'Close does not say what it keeps')
  assert.match(textOf(card()), /does not touch the folder/, 'Remove does not say it leaves the folder')
  button(card(), 'Close').props.onClick()
  tree = await list.settle()
  same(list.asked.find(request => request.type === 'project.close'), { type: 'project.close', project_path: CARD_ROW.path, project_id: CARD_ROW.project_id })
  button(card(), 'Remove from Resolute…').props.onClick()
  tree = await list.settle()
  button(nodes(tree).find(node => node.props['aria-label'] === 'Remove Lighthouse'), 'Remove it').props.onClick()
  tree = await list.settle()
  assert.equal(textOf(nodes(card()).find(node => node.props.role === 'alert')), 'The project could not be removed: projects.json could not be locked.', 'A refusal is not shown in the daemon\'s words')
  button(card(), 'Delete the folder…').props.onClick()
  tree = await list.settle()
  same(list.asked.find(request => request.type === 'project.delete.plan'), { type: 'project.delete.plan', project_path: CARD_ROW.path, project_id: CARD_ROW.project_id })
  const asking = nodes(tree).find(node => node.props['aria-label'] === 'Delete Lighthouse')
  assert.ok(asking, 'Delete does not show what it would take before it deletes')
  assert.match(textOf(asking), /12 files, 3,400 bytes/, 'Delete does not say how much it takes: ' + textOf(asking))
  assert.match(textOf(asking), /any folder inside it/)
  assert.equal(button(asking, 'Delete the folder').props.disabled, true, 'The folder can be deleted before its name is typed')
  nodes(asking).find(node => node.type === 'input').props.onChange({ target: { value: 'lighthouse' } })
  tree = await list.settle()
  assert.equal(button(nodes(tree).find(node => node.props['aria-label'] === 'Delete Lighthouse'), 'Delete the folder').props.disabled, true, 'A name typed in another case deletes the folder')
  nodes(nodes(tree).find(node => node.props['aria-label'] === 'Delete Lighthouse')).find(node => node.type === 'input').props.onChange({ target: { value: 'Lighthouse' } })
  tree = await list.settle()
  assert.ok(!list.asked.some(request => request.type === 'project.delete'), 'The folder was deleted before Delete the folder was pressed')
  button(nodes(tree).find(node => node.props['aria-label'] === 'Delete Lighthouse'), 'Delete the folder').props.onClick()
  await list.settle()
  same(list.asked.find(request => request.type === 'project.delete'), { type: 'project.delete', project_path: CARD_ROW.path, project_id: CARD_ROW.project_id, name: 'Lighthouse', plan: '66306-1184-31' })
  console.log('PASS lifecycle: close, remove and delete each say what they touch; delete shows what it takes and goes only once the folder\'s name is typed exactly; refusals in the daemon\'s words')
}

async function rowsbyid() {
  const first = { ...CARD_ROW, project_id: 'p_first' }
  const second = { ...CARD_ROW, project_id: 'p_second', rows: [] }
  const list = projectsList({ listed: { projects: [first, second], unreadable: [] }, refuse: { 'project.remove': 'The project could not be removed: projects.json could not be locked.' } })
  let tree = await list.settle()
  const cards = () => nodes(tree).filter(node => node.type === 'section' && String(node.props.className).startsWith('project project--card'))
  assert.equal(cards().length, 2, 'two projects the daemon lists under two ids are not two rows')
  button(cards()[1], 'Close').props.onClick()
  tree = await list.settle()
  same(list.asked.find(request => request.type === 'project.close'), { type: 'project.close', project_path: CARD_ROW.path, project_id: 'p_second' }, 'Close does not name the project by its id')
  button(cards()[1], 'Remove from Resolute…').props.onClick()
  tree = await list.settle()
  button(nodes(cards()[1]).find(node => node.props['aria-label'] === 'Remove Lighthouse'), 'Remove it').props.onClick()
  tree = await list.settle()
  same(cards().map(card => nodes(card).filter(node => node.props.role === 'alert').length), [0, 1], 'a refusal for one project is drawn on another that was at the same folder')
  button(cards()[0], 'Delete the folder…').props.onClick()
  tree = await list.settle()
  same(list.asked.find(request => request.type === 'project.delete.plan'), { type: 'project.delete.plan', project_path: CARD_ROW.path, project_id: 'p_first' })
  same(cards().map(card => nodes(card).some(node => node.props['aria-label'] === 'Delete Lighthouse')), [true, false], 'the delete asked for one project is drawn on another')
  button(cards()[0], 'Open').props.onClick()
  tree = await list.settle()
  same(list.asked.find(request => request.type === 'project.board'), { type: 'project.board', project_path: CARD_ROW.path, project_id: 'p_first' }, 'the project page does not read its board by the project id')
  noInvented()
  console.log('PASS rowsbyid: each row and each of its actions is the project the daemon named by id, and the project page reads by it')
}

async function removeshare() {
  for (const deleted of [true, false]) {
    const list = projectsList({ listed: { projects: [CARD_ROW], unreadable: [] }, removedReply: { removed: true, folder_kept: true, share_deleted: deleted } })
    let tree = await list.settle()
    const card = () => nodes(tree).find(node => node.props['aria-label'] === 'Lighthouse')
    assert.match(textOf(card()), /Remove forgets it in Resolute/, 'control: the card does not say what remove does')
    button(card(), 'Remove from Resolute…').props.onClick()
    tree = await list.settle()
    assert.ok(!list.asked.some(request => request.type === 'project.remove'), 'the project was removed before the operator confirmed it')
    const asking = nodes(tree).find(node => node.props['aria-label'] === 'Remove Lighthouse')
    assert.ok(asking, 'remove asks nothing before it removes')
    assert.match(textOf(asking), /Its share, held ready to share, is deleted; sharing again remakes it from the folder\./, 'remove does not say before it is confirmed that it deletes the share: ' + textOf(asking))
    button(asking, 'Keep it').props.onClick()
    tree = await list.settle()
    assert.ok(!list.asked.some(request => request.type === 'project.remove') && !nodes(tree).some(node => node.props['aria-label'] === 'Remove Lighthouse'), 'Keep it removed the project, or left the question open')
    button(card(), 'Remove from Resolute…').props.onClick()
    tree = await list.settle()
    button(nodes(tree).find(node => node.props['aria-label'] === 'Remove Lighthouse'), 'Remove it').props.onClick()
    tree = await list.settle()
    same(list.asked.filter(request => request.type === 'project.remove'), [{ type: 'project.remove', project_path: CARD_ROW.path, project_id: CARD_ROW.project_id }])
    const said = textOf(nodes(tree).find(node => node.props.role === 'status' && textOf(node).includes('was removed from Resolute')))
    if (deleted) assert.match(said, /Its share was deleted; sharing again remakes it from the folder\./, 'a remove that deleted the share does not say so: ' + said)
    else assert.match(said, /It had no share, so none was deleted\./, 'control: a remove that deleted no share says it did: ' + said)
  }
  noInvented()
  console.log('PASS removeshare: remove says before it is confirmed that the share is deleted, Keep it sends nothing, and after it the page says whether the share was deleted')
}

async function moveflow() {
  const MOVED = { path: '/home/operator/moved', project_id: 'p_moved', exists: false, sessions: 0, live: 0, last_activity: '', rows: [] }
  const regrant = [
    { source: 'Standing grant: Write in /home/operator/moved/**', command: "resolute grants approve Write '/home/operator/found/**' --standing", instruction: '' },
    { source: 'Agent wren: [access] projects', command: "resolute agent access wren --add-project '/home/operator/found'", instruction: 'Grants the agent the project again.' },
    { source: 'Session folder grant: Read in /home/operator/moved/**', command: '', instruction: 'Approve it again when Resolute next asks in a session at the new place.' },
  ]
  const list = projectsList({ listed: { projects: [MOVED], unreadable: [] }, moved: { project_id: 'p_moved', project_path: '/home/operator/found', from: '/home/operator/moved', regrant } })
  let tree = await list.settle()
  const card = () => nodes(tree).find(node => node.props['aria-label'] === 'moved')
  button(card(), 'Move…').props.onClick()
  tree = await list.settle()
  const panel = () => nodes(tree).find(node => node.props['aria-label'] === 'Move moved')
  assert.ok(panel(), 'Move opens nothing to choose the new folder in')
  assert.match(textOf(panel()), /user password/, 'the move does not say it needs the user password')
  assert.match(textOf(panel()), /not carried/, 'the move does not say the permissions are not carried')
  assert.equal(button(panel(), 'Move the project').props.disabled, true, 'the move can be sent with no folder and no password')
  const field = label => nodes(panel()).find(node => node.type === 'input' && node.props['aria-label'] === label)
  assert.equal(field('User password').props.type, 'password', 'the user password is typed in the clear')
  field("The folder's new place").props.onChange({ target: { value: ' /home/operator/found ' } })
  tree = await list.settle()
  assert.equal(button(panel(), 'Move the project').props.disabled, true, 'the move can be sent with no password')
  field('User password').props.onChange({ target: { value: 'correct horse' } })
  tree = await list.settle()
  assert.ok(!list.asked.some(request => request.type === 'project.move'), 'the project moved before Move the project was pressed')
  button(panel(), 'Move the project').props.onClick()
  tree = await list.settle()
  same(list.asked.find(request => request.type === 'project.move'), { type: 'project.move', project_path: '/home/operator/moved', project_id: 'p_moved', to: '/home/operator/found', password: 'correct horse' }, 'the move does not name the project by its id, the new folder and the password')
  const done = nodes(tree).find(node => node.props['aria-label'] === 'moved moved')
  assert.ok(done, 'a finished move says nothing')
  assert.match(textOf(done), /Moved from \/home\/operator\/moved to \/home\/operator\/found\./)
  assert.match(textOf(done), /3 permissions given for the old place were not carried/, 'the move does not say what it did not carry: ' + textOf(done))
  const rows = nodes(done).filter(node => node.type === 'li')
  same(rows.slice(0, 2).map(row => textOf(nodes(row).find(node => node.type === 'code'))), regrant.slice(0, 2).map(held => held.command), 'a permission to grant again is not listed with the command that grants it')
  assert.ok(rows.slice(0, 2).every(row => !nodes(row).some(node => node.type === 'button')), 'a permission to grant again offers a button that writes the clipboard, which the page census forbids')
  assert.ok(nodes(done).some(node => node.type === 'ul' && node.props.className === 'project__regrant' && nodes(node).filter(item => item.type === 'li').length === rows.length), 'the permissions to grant again are not listed in the list the select-whole rule styles, so one click does not select a whole command')
  assert.match(fs.readFileSync(path.join(harness.src, 'styles.css'), 'utf8'), /\.project__regrant code \{[^}]*user-select: all;/, 'a permission to grant again has no one-step action: one click does not select its whole command')
  assert.match(textOf(rows[2]), /Approve it again when Resolute next asks/, 'a permission with no command does not say how to grant it again')
  assert.ok(!nodes(rows[2]).some(node => node.type === 'code' || (node.type === 'button' && textOf(node) === 'Copy')), 'a permission with no command offers an empty command to copy')
  assert.match(textOf(rows[1]), /Grants the agent the project again\./)
  assert.match(textOf(rows[0]), /^Standing grant: Write in \/home\/operator\/moved\/\*\*/)
  noInvented()

  const why = 'Nothing was moved: a session is open in /home/operator/found. End it, then move again.'
  const refused = projectsList({ listed: { projects: [MOVED], unreadable: [] }, refuse: { 'project.move': why } })
  tree = await refused.settle()
  button(card(), 'Move…').props.onClick()
  tree = await refused.settle()
  field("The folder's new place").props.onChange({ target: { value: '/home/operator/found' } })
  tree = await refused.settle()
  field('User password').props.onChange({ target: { value: 'correct horse' } })
  tree = await refused.settle()
  button(panel(), 'Move the project').props.onClick()
  tree = await refused.settle()
  assert.equal(textOf(nodes(panel()).find(node => node.props.role === 'alert')), why, 'a refused move is not said in the move act\'s own words')
  assert.equal(field('User password').props.value, '', 'a refused move keeps the typed password on the page')
  assert.equal(field("The folder's new place").props.value, '/home/operator/found', 'a refused move forgets the folder typed')

  const none = projectsList({ listed: { projects: [MOVED], unreadable: [] } })
  tree = await none.settle()
  button(card(), 'Move…').props.onClick()
  tree = await none.settle()
  field("The folder's new place").props.onChange({ target: { value: '/home/operator/found' } })
  tree = await none.settle()
  field('User password').props.onChange({ target: { value: 'correct horse' } })
  tree = await none.settle()
  button(panel(), 'Move the project').props.onClick()
  tree = await none.settle()
  assert.match(textOf(nodes(tree).find(node => node.props['aria-label'] === 'moved moved')), /nothing to grant again/, 'control: a move with no permission to grant again does not say so')
  const unlisted = projectsList({ listed: { projects: [MOVED], unreadable: [] }, moved: { project_id: 'p_moved', project_path: '/home/operator/found', from: '/home/operator/moved' } })
  tree = await unlisted.settle()
  button(card(), 'Move…').props.onClick()
  tree = await unlisted.settle()
  field("The folder's new place").props.onChange({ target: { value: '/home/operator/found' } })
  tree = await unlisted.settle()
  field('User password').props.onChange({ target: { value: 'correct horse' } })
  tree = await unlisted.settle()
  button(panel(), 'Move the project').props.onClick()
  tree = await unlisted.settle()
  const unsaid = textOf(nodes(tree).find(node => node.props['aria-label'] === 'moved moved'))
  assert.match(unsaid, /Permissions given for the old place were not carried\./, 'a move whose reply lists no permissions does not say they were not carried: ' + unsaid)
  assert.ok(!/nothing to grant again/.test(unsaid), 'a move whose reply lists no permissions says there were none: ' + unsaid)
  console.log('PASS moveflow: a moved project moves by its id to the folder typed with the user password, a refusal is said in its own words, and every permission not carried is listed with the command that grants it again')
}

async function moveheld() {
  const MOVED = { path: '/home/operator/moved', project_id: 'p_moved', exists: false, sessions: 0, live: 0, last_activity: '', rows: [] }
  const HISTORY = { path: '/home/operator/scratch', exists: false, sessions: 1, live: 0, last_activity: '', rows: [] }
  const held = 'Moving a project is not available until its memory, history and permissions are held by its id. Nothing was moved.'
  const list = projectsList({ listed: { projects: [MOVED, HISTORY, { ...CARD_ROW, project_id: 'p_there' }], unreadable: [], move_held: held } })
  const tree = await list.settle()
  const card = nodes(tree).find(node => node.props['aria-label'] === 'moved')
  assert.ok(!nodes(tree).some(node => node.type === 'button' && /^Move/.test(textOf(node))), 'a move the daemon holds is offered')
  assert.equal(textOf(nodes(card).find(node => node.props.className === 'project__held')), held, 'a moved project does not say, in the daemon\'s words, why it cannot be moved')
  assert.equal(nodes(tree).filter(node => node.props.className === 'project__held').length, 1, 'the hold is said on a row that is not a moved project')
  assert.ok(!list.asked.some(request => request.type === 'project.move'), 'a held move was sent')
  const open = await projectsList({ listed: { projects: [MOVED], unreadable: [] } }).settle()
  assert.ok(button(open, 'Move…'), 'control: with no hold, a moved project offers no move')
  assert.ok(!nodes(open).some(node => node.props.className === 'project__held'), 'control: with no hold, a hold is said')
  noInvented()
  console.log('PASS moveheld: while the daemon holds the move, a moved project says why in the daemon\'s words and offers no move; with no hold it offers Move')
}

async function copyrows() {
  const KEEPS = "The new project keeps the copy's own configuration as it was: project.toml (with its new name), config.toml, secrets.toml, context.md and skills/. Its secrets.toml is the original's, so any key in it is shared with the original project until the operator changes it."
  const COPY = { path: '/home/operator/Lighthouse copy', copy_of: { project_id: 'p_light', name: 'Lighthouse', project_path: '/home/operator/Lighthouse' }, keeps: KEEPS }
  const list = projectsList({ listed: { projects: [{ ...CARD_ROW, project_id: 'p_light' }], copies: [COPY], unreadable: [] }, refuse: {} })
  let tree = await list.settle()
  const cards = nodes(tree).filter(node => node.type === 'section' && String(node.props.className).startsWith('project project--card'))
  assert.equal(cards.length, 1, 'a copy is drawn as a project')
  const copy = () => nodes(tree).find(node => node.props['aria-label'] === COPY.path)
  assert.ok(copy(), 'a copy of a project is not shown')
  assert.match(textOf(copy()), /^\/home\/operator\/Lighthouse copyA copy of Lighthouse, whose folder \/home\/operator\/Lighthouse is still in place, so this folder is not a project/, 'a copy is not said to be a copy of its project: ' + textOf(copy()))
  assert.ok(!nodes(copy()).some(node => node.type === 'button' && /Open|New session here|Close|Move/.test(textOf(node))), 'a copy offers what a project offers')
  button(copy(), 'Make it a new project…').props.onClick()
  tree = await list.settle()
  assert.match(textOf(copy()), /takes nothing from the original: no history, memory, share or permissions/, 'make it a new project does not say it takes nothing from the original')
  assert.ok(textOf(copy()).includes(KEEPS), 'make it a new project does not say, in the daemon\'s words, that the copy keeps the original\'s secrets: ' + textOf(copy()))
  assert.equal(button(copy(), 'Make it a new project').props.disabled, true, 'a new project can be made of a copy with no name')
  nodes(copy()).find(node => node.type === 'input').props.onChange({ target: { value: ' Lighthouse two ' } })
  tree = await list.settle()
  assert.ok(!list.asked.some(request => request.type === 'project.copy.new'), 'the copy was made a project before it was asked')
  button(copy(), 'Make it a new project').props.onClick()
  tree = await list.settle()
  same(list.asked.find(request => request.type === 'project.copy.new'), { type: 'project.copy.new', path: COPY.path, name: 'Lighthouse two' }, 'make it a new project does not name the copy and the new name')
  const why = 'Nothing was made: the original is not in place any more, so this is a move. Move it from the Projects page.'
  const refused = projectsList({ listed: { projects: [], copies: [COPY], unreadable: [] }, refuse: { 'project.copy.new': why } })
  tree = await refused.settle()
  assert.ok(copy(), 'a copy is not shown when no project is listed')
  button(copy(), 'Make it a new project…').props.onClick()
  tree = await refused.settle()
  nodes(copy()).find(node => node.type === 'input').props.onChange({ target: { value: 'Lighthouse two' } })
  tree = await refused.settle()
  button(copy(), 'Make it a new project').props.onClick()
  tree = await refused.settle()
  assert.equal(textOf(nodes(copy()).find(node => node.props.role === 'alert')), why, 'a refusal to make a copy a project is not said in its own words')
  const none = await projectsList({ listed: { projects: [CARD_ROW], unreadable: [] } }).settle()
  assert.ok(!textOf(none).includes('Copies of projects'), 'control: a list with no copy shows a copies section')
  noInvented()
  console.log('PASS copyrows: a copy of a project in place is shown as a copy of it, never as a project, and make it a new project asks a name, says what it takes and keeps, and sends only the copy')
}

async function heldaccept() {
  const SAID = '/home/operator/Lighthouse is listed as a project (id p_light), and the folder there now holds that project\'s board but is not the folder Resolute recorded for it.'
  const HELD = { id: 'p_light', path: '/home/operator/Lighthouse', identity: 'f1:2:-', seen: [], said: SAID }
  const list = projectsList({ listed: { projects: [], needs_the_operator: [HELD], unreadable: [] } })
  let tree = await list.settle()
  const held = () => nodes(tree).find(node => node.props['aria-label'] === HELD.path)
  assert.ok(held(), 'a project held for the operator is not shown')
  assert.ok(textOf(held()).includes(SAID), 'the hold is not said in the daemon\'s words: ' + textOf(held()))
  button(held(), 'Accept this folder…').props.onClick()
  tree = await list.settle()
  assert.equal(button(held(), 'Accept this folder').props.disabled, true, 'the folder can be accepted with no user password')
  nodes(held()).find(node => node.type === 'input' && node.props.type === 'password').props.onChange({ target: { value: 'correct horse' } })
  tree = await list.settle()
  assert.ok(!list.asked.some(request => request.type === 'project.accept'), 'the folder was accepted before Accept this folder was pressed')
  button(held(), 'Accept this folder').props.onClick()
  tree = await list.settle()
  same(list.asked.find(request => request.type === 'project.accept'), { type: 'project.accept', project_id: 'p_light', project_path: HELD.path, identity: 'f1:2:-', password: 'correct horse' }, 'Accept does not name the project by its id, the folder, the identity the page showed and the password')
  const why = 'The folder at /home/operator/Lighthouse was replaced while this ran, so it was not accepted. Nothing was changed.'
  const refused = projectsList({ listed: { projects: [], needs_the_operator: [HELD], unreadable: [] }, refuse: { 'project.accept': why } })
  tree = await refused.settle()
  button(held(), 'Accept this folder…').props.onClick()
  tree = await refused.settle()
  nodes(held()).find(node => node.type === 'input' && node.props.type === 'password').props.onChange({ target: { value: 'correct horse' } })
  tree = await refused.settle()
  button(held(), 'Accept this folder').props.onClick()
  tree = await refused.settle()
  assert.equal(textOf(nodes(held()).find(node => node.props.role === 'alert')), why, 'a refused accept is not said in its own words')
  assert.equal(nodes(held()).find(node => node.type === 'input' && node.props.type === 'password').props.value, '', 'a refused accept keeps the typed password')
  const unreadable = await projectsList({ listed: { projects: [], needs_the_operator: [{ ...HELD, identity: null }], unreadable: [] } }).settle()
  assert.ok(!nodes(unreadable).some(node => node.type === 'button' && /^Accept/.test(textOf(node))), 'a held folder whose identity could not be read offers Accept')
  const none = await projectsList({ listed: { projects: [CARD_ROW], unreadable: [] } }).settle()
  assert.ok(!textOf(none).includes('Projects held for you'), 'control: a list with nothing held shows a held section')
  const COPY = { path: '/home/operator/Lighthouse copy', copy_of: { project_id: 'p_other', name: 'Other', project_path: '/home/operator/Other' }, keeps: '' }
  const listed = { projects: [], needs_the_operator: [HELD], copies: [COPY], unreadable: [] }
  const reloading = projectsList({ listed })
  tree = await reloading.settle()
  button(held(), 'Accept this folder…').props.onClick()
  tree = await reloading.settle()
  nodes(held()).find(node => node.type === 'input' && node.props.type === 'password').props.onChange({ target: { value: 'correct horse' } })
  tree = await reloading.settle()
  const reload = async () => {
    const copy = nodes(tree).find(node => node.props['aria-label'] === COPY.path)
    button(copy, 'Make it a new project…').props.onClick()
    tree = await reloading.settle()
    nodes(nodes(tree).find(node => node.props['aria-label'] === COPY.path)).find(node => node.type === 'input').props.onChange({ target: { value: 'Two' } })
    tree = await reloading.settle()
    button(nodes(tree).find(node => node.props['aria-label'] === COPY.path), 'Make it a new project').props.onClick()
    tree = await reloading.settle()
  }
  await reload()
  assert.equal(nodes(held()).find(node => node.type === 'input' && node.props.type === 'password').props.value, 'correct horse', 'control: a reload that still lists the held project dropped the form being filled in')
  listed.needs_the_operator = [{ ...HELD, identity: 'f1:3:-' }]
  await reload()
  assert.equal(nodes(held()).find(node => node.type === 'input' && node.props.type === 'password').props.value, '', 'a reload that brought another identity for the held folder kept the password typed for the one the page showed')
  assert.ok(textOf(nodes(held()).find(node => node.props.role === 'alert')).includes('The folder changed while you were accepting it'), 'a reload that brought another identity for the held folder did not say the folder changed')
  const sentBefore = reloading.asked.filter(request => request.type === 'project.accept').length
  nodes(held()).find(node => node.type === 'input' && node.props.type === 'password').props.onChange({ target: { value: 'correct horse' } })
  tree = await reloading.settle()
  button(held(), 'Accept this folder').props.onClick()
  tree = await reloading.settle()
  const resent = reloading.asked.filter(request => request.type === 'project.accept')
  assert.equal(resent.length, sentBefore + 1, 'control: the accept typed again after the change was not sent')
  assert.equal(resent[resent.length - 1].identity, 'f1:3:-', 'an accept typed again after the change did not carry the identity the page now shows')
  listed.needs_the_operator = []
  await reload()
  assert.ok(!held(), 'control: the hold that ended is still shown')
  listed.needs_the_operator = [HELD]
  await reload()
  assert.ok(!nodes(held()).some(node => node.type === 'input' && node.props.type === 'password'), 'the password typed for a hold that a reload dropped is still held, and the form came back filled in')
  noInvented()
  console.log('PASS heldaccept: a project held for the operator is shown in the daemon\'s words, and Accept asks the user password and sends the id, folder and identity the page showed')
}

async function goalform() {
  const shown = page()
  let tree = await shown.settle()
  const plus = button(tree, '+ Goal')
  assert.notEqual(plus.props.disabled, true, '+ Goal is disabled with the Ask box empty')
  plus.props.onClick()
  tree = await shown.settle()
  assert.ok(nodes(tree).some(node => node.props['aria-label'] === 'Goal title'), '+ Goal opens no form of its own')
  assert.equal(button(tree, 'Add the goal').props.disabled, true, 'A goal with no title can be added')
  button(tree, '+ Card').props.onClick()
  tree = await shown.settle()
  assert.ok(nodes(tree).some(node => node.props['aria-label'] === 'Card title'), '+ Card has no title field of its own')
  const bare = page({ board: board => ({ ...board, goals: [] }) })
  tree = await bare.settle()
  button(tree, '+ Card').props.onClick()
  tree = await bare.settle()
  assert.match(textOf(tree), /A card belongs to a goal: add a goal first\./, 'An empty board offers a card with no goal to put it under')
  assert.ok(!nodes(tree).some(node => node.type === 'select'), 'An empty board offers a goal list with nothing in it')
  button(tree, 'Add the first goal').props.onClick()
  tree = await bare.settle()
  assert.ok(nodes(tree).some(node => node.props['aria-label'] === 'Goal title'), 'Add the first goal opens no goal form')
  console.log('PASS goalform: + Goal opens its own form and is never disabled, + Card has its own title, an empty board says a card needs a goal and offers the first goal')
}

async function cardneedscheck() {
  const shown = page()
  let tree = await shown.settle()
  button(tree, '+ Card').props.onClick()
  tree = await shown.settle()
  nodes(tree).find(node => node.props['aria-label'] === 'Card title').props.onChange({ target: { value: 'Draw the board' } })
  tree = await shown.settle()
  const goal = nodes(tree).find(node => node.type === 'select')
  goal.props.onChange({ target: { value: nodes(goal).find(node => node.type === 'option' && node.props.value !== '').props.value } })
  tree = await shown.settle()
  assert.equal(button(tree, 'Add the card').props.disabled, true, 'the control failed: a card with no check can be added')
  assert.ok(nodes(tree).some(node => node.props?.role === 'status' && /A card needs at least one check/.test(textOf(node))), 'Add the card is disabled for want of a check and nothing says so')
  nodes(tree).find(node => node.type === 'textarea').props.onChange({ target: { value: 'renders' } })
  tree = await shown.settle()
  assert.notEqual(button(tree, 'Add the card').props.disabled, true, 'control: a card with a title, a goal and a check cannot be added')
  assert.ok(!nodes(tree).some(node => node.props?.role === 'status' && /A card needs at least one check/.test(textOf(node))), 'control: a card that has its check still says it needs one')
  console.log('PASS cardneedscheck: Add the card says a card needs a check while none is typed, and stops saying it once one is')
}

async function create() {
  const list = projectsList()
  let tree = await list.settle()
  button(tree, 'New project').props.onClick()
  tree = await list.settle()
  const form = nodes(tree).find(node => node.props['aria-label'] === 'New project')
  assert.ok(form, 'New project opens no form')
  const templates = nodes(form).filter(node => node.type === 'input' && node.props.name === 'template')
  same(templates.map(node => [node.props.value, node.props.checked]), [['none', true], ['code', false], ['research', false], ['writing', false]], 'The templates are none, code, research and writing, with only none chosen')
  const lines = classed(form, 'newProject__template').map(textOf)
  assert.equal(lines.length, 4)
  for (const line of lines) assert.match(line, /^(None|Code|Research|Writing) \S.{10,}$/, 'A template is not explained in a line: ' + line)
  assert.match(lines[2], /sources\/ and notes\//)
  assert.match(lines[3], /drafts\/ and notes\//)
  assert.equal(button(tree, 'Create the project').props.disabled, true, 'A project with no name and no folder can be asked for')
  nodes(tree).find(node => node.type === 'input' && node.props.placeholder === 'my-project').props.onChange({ target: { value: ' garden ' } })
  tree = await list.settle()
  button(tree, 'Create the project').props.onClick()
  tree = await list.settle()
  same(list.asked.find(request => request.type === 'project.create'), { type: 'project.create', name: 'garden', template: 'none' })
  same(list.asked.at(-1), { type: 'project.board', project_path: '/home/operator/Projects/garden' }, 'The new project\'s page is not what opens')
  assert.ok(nodes(tree).some(node => node.type === 'h1'), 'The project page did not open')

  const again = projectsList({ created: false })
  tree = await again.settle()
  button(tree, 'New project').props.onClick()
  tree = await again.settle()
  nodes(tree).find(node => node.type === 'input' && node.props.name === 'where' && !node.props.checked).props.onChange()
  tree = await again.settle()
  nodes(tree).find(node => node.type === 'input' && node.props.placeholder === '/home/operator/work').props.onChange({ target: { value: '/home/operator/thesis' } })
  tree = await again.settle()
  button(tree, 'Check').props.onClick()
  tree = await again.settle()
  same(again.asked.find(request => request.type === 'directory.check'), { type: 'directory.check', path: '/home/operator/thesis' })
  assert.match(textOf(tree), /Readable and writable\./)
  nodes(tree).find(node => node.type === 'input' && node.props.value === 'research').props.onChange()
  tree = await again.settle()
  button(tree, 'Create the project').props.onClick()
  tree = await again.settle()
  same(again.asked.find(request => request.type === 'project.create'), { type: 'project.create', path: '/home/operator/thesis', template: 'research' }, 'An existing folder is sent as path, with the template chosen and no name')
  assert.match(textOf(nodes(tree).find(node => node.props.role === 'status')), /Already a project; opened as is\./)
  noInvented()
  console.log('PASS create: New project takes a name or an existing folder and a template explained in a line each, sends project.create and opens the page it names')
}

async function missingfolder() {
  const gone = projectsList({ listed: { projects: [{ path: '/home/operator/moved', project_id: 'p_moved', exists: false, sessions: 0, live: 0, last_activity: '', rows: [] }], unreadable: [] } })
  let tree = await gone.settle()
  const said = textOf(nodes(tree).find(node => node.props.className === 'project__gone'))
  assert.match(said, /^Moved or missing:/, 'a listed project whose folder is gone is not said to be moved or missing: ' + said)
  assert.ok(button(tree, 'Move…'), 'a moved project offers no move')
  assert.ok(!/New project, An existing folder/.test(said), 'a moved project still sends the operator to make a fresh project at its new place, which scatters it: ' + said)
  const there = await projectsList({ listed: { projects: [{ ...CARD_ROW, project_id: 'p_there' }], unreadable: [] } }).settle()
  const history = await projectsList({ listed: { projects: [], history: [{ path: '/home/operator/scratch', exists: false, sessions: 1, live: 0, last_activity: '', rows: [], project_id: null }], unreadable: [] } }).settle()
  const HISTORY = 'Resolute holds no project for this folder now: it was removed, or its folder was moved or replaced. The sessions that ran here are kept as history only.'
  assert.equal(textOf(nodes(history).find(node => node.props.className === 'project__gone')), HISTORY, 'the history of a folder that holds no id does not say Resolute holds no project for it, and why that can be')
  assert.ok(!/listed at its new place/.test(textOf(history)), 'the history of a folder says its project is listed at a new place, which no move act made true')
  assert.ok(!nodes(history).some(node => node.type === 'button' && /Close|Remove|Delete|Move|Open|New session/.test(textOf(node))), 'a row with no id offers a project\'s actions')
  const here = await projectsList({ listed: { projects: [], history: [{ ...CARD_ROW, path: '/home/operator/scratch', project_id: null }], unreadable: [] } }).settle()
  assert.equal(textOf(nodes(here).find(node => node.props.className === 'project__gone')), HISTORY, 'a folder with sessions but no id is drawn as a project because the folder is there')
  assert.ok(!nodes(here).some(node => node.type === 'button' && /Close|Remove|Delete|Move|Open|New session/.test(textOf(node))), 'a folder with sessions but no id offers a project\'s actions')
  assert.ok(!textOf(there).includes('Move…'), 'control: a project whose folder is in place offers a move')
  assert.ok(!nodes(there).some(node => node.props.className === 'project__gone'), 'control: a project whose folder is in place is said to be moved')
  const kept = nodes(here).find(node => node.props.className === 'projects__history')
  assert.ok(kept !== undefined && nodes(kept).some(node => node.type === 'h3' && textOf(node) === 'History') && nodes(kept).some(node => node.props.className === 'project__gone'), 'a folder kept as history is drawn among the projects, under no heading of its own')
  assert.ok(!nodes(here).some(node => node.props.className === 'hint' && /Close takes it off this list/.test(textOf(node))), 'a history row says how Close and Remove act, though it offers neither')
  assert.ok(nodes(there).some(node => node.props.className === 'hint' && /Close takes it off this list/.test(textOf(node))) && !nodes(there).some(node => node.props.className === 'projects__history'), 'control: a project in place loses its Close and Remove hint, or is drawn as history')

  const readOnly = projectsList({ writable: false })
  tree = await readOnly.settle()
  button(tree, 'New project').props.onClick()
  tree = await readOnly.settle()
  nodes(tree).find(node => node.type === 'input' && node.props.name === 'where' && !node.props.checked).props.onChange()
  tree = await readOnly.settle()
  nodes(tree).find(node => node.type === 'input' && node.props.placeholder === '/home/operator/work').props.onChange({ target: { value: '/usr/share/doc' } })
  tree = await readOnly.settle()
  button(tree, 'Check').props.onClick()
  tree = await readOnly.settle()
  const field = nodes(tree).find(node => node.type === 'input' && node.props.placeholder === '/home/operator/work')
  assert.match(textOf(tree), /Not writable/)
  assert.ok(field.props.className.includes('field--rejected') && !field.props.className.includes('field--accepted'), 'a folder a project cannot keep its log in is marked accepted: ' + field.props.className)
  console.log('PASS missingfolder: a listed project whose folder is gone is moved or missing and offers the move, one in place does neither; an unwritable folder is not marked accepted')
}

async function projectsfile() {
  const stopped = '/home/operator/.resolute/projects.json does not read as a list of projects, so they are not listed: expected value at line 1 column 1'
  const unread = projectsList({ listed: { projects: [], unreadable: [], projects_file: stopped } })
  let tree = await unread.settle()
  const alerts = nodes(tree).filter(node => node.props.role === 'alert')
  assert.equal(alerts.length, 1, 'The page does not say the list of projects could not be read')
  assert.equal(textOf(alerts[0]), stopped, 'The page does not show the daemon\'s words for the list of projects')
  assert.doesNotMatch(textOf(alerts[0]), /session/, 'The list of projects is worded as sessions')
  assert.doesNotMatch(textOf(tree), /No projects yet/, 'A list that could not be read is shown as no projects')
  const both = projectsList({ listed: { projects: [{ path: '/home/operator/garden', sessions: 2, live: 0, exists: true, rows: [] }], unreadable: ['s_bad: not JSON'], projects_file: stopped } })
  tree = await both.settle()
  assert.equal(nodes(tree).filter(node => node.props.role === 'alert' && textOf(node) === stopped).length, 1, 'With projects listed, the unreadable list of projects is not said')
  assert.match(textOf(nodes(tree).find(node => node.props.role === 'status')), /^1 session not read/, 'The unreadable session diagnostic is missing')
  const fine = projectsList({ listed: { projects: [], unreadable: [], projects_file: null } })
  tree = await fine.settle()
  assert.equal(nodes(tree).filter(node => node.props.role === 'alert').length, 0, 'A list that reads is said to have failed')
  assert.match(textOf(tree), /No projects yet/)
  const setAside = '/home/operator/.resolute/projects-removed.json is not a list of folders (expected a sequence); it was left as it is. The operator repairs it, or moves it aside to start an empty list, then acts again.'
  const hidden = projectsList({ listed: { projects: [], unreadable: [], projects_file: null, set_aside_file: setAside } })
  tree = await hidden.settle()
  assert.equal(nodes(tree).filter(node => node.props.role === 'alert' && textOf(node) === setAside).length, 1, 'A list of closed or removed projects that could not be read is not said, so its hidden projects look gone')
  assert.doesNotMatch(textOf(tree), /No projects yet/, 'Projects hidden behind an unreadable list of removed projects are shown as no projects')
  noInvented()
  console.log('PASS projectsfile: a list of projects, or of closed or removed projects, the daemon could not read is said in its own words, apart from the sessions it could not read')
}

async function logtab() {
  const shown = page()
  let tree = await shown.settle()
  classed(tree, 'pp-brief')[2].props.onClick()
  tree = await shown.settle()
  assert.equal(classed(tree, 'pp-detail').length, 1)
  button(tree, 'Log').props.onClick()
  tree = await shown.settle()
  assert.equal(classed(tree, 'pp-detail').length, 0, 'A report opened on another tab is still open on the Log tab')
  same(shown.asked.at(-1), { type: 'project.log', project_path: PATH }, 'The Log tab does not read project.log')
  let rows = classed(tree, 'pp-logrow')
  assert.equal(rows.length, fixture.log.records.length, 'The Log tab does not list every record it was given')
  const firstWords = textOf(rows[0])
  assert.match(firstWords, /Kestrel.*check passed: check 1 \(two clients at once\)Run clients under load$/, 'The newest record is not first, in plain words, with its card: ' + firstWords)
  assert.ok(rows.some(row => /Owner.*dropped: Not for launchPrint edition$/.test(textOf(row))), 'A drop is not said in plain words')
  assert.ok(rows.some(row => /Atlas.*asked: should agent update/.test(textOf(row))))
  assert.ok(rows.some(row => /Owner.*Take the backlog first$/.test(textOf(row))), 'A note with no card is not listed')
  assert.ok(rows.some(row => /Owner.*answered: Keep its stateagent update keeps state\?$/.test(textOf(row))), 'An answer to a question reads as a bare note')
  const chip = nodes(rows[0]).find(node => node.type === 'button')
  chip.props.onClick()
  tree = await shown.settle()
  same(shown.asked.at(-1), { type: 'project.report', project_path: PATH, card: 'c14' }, 'A record\'s card does not open that card\'s report')
  assert.equal(classed(tree, 'pp-detail').length, 1, 'The card report did not open on the Log tab')
  const oldest = fixture.log.records.at(-1).seq
  button(tree, 'Older records').props.onClick()
  tree = await shown.settle()
  same(shown.asked.at(-1), { type: 'project.log', project_path: PATH, before: oldest }, 'Older records does not page back from the oldest record shown')
  rows = classed(tree, 'pp-logrow')
  assert.equal(rows.length, fixture.log.records.length + 1)
  assert.match(textOf(rows.at(-1)), /Owner.*added "Launch the site"Launch the site$/)
  assert.ok(!nodes(tree).some(node => node.type === 'button' && textOf(node) === 'Older records'), 'Older records is offered when the daemon said there are none')
  assert.match(textOf(nodes(tree).find(node => node.props.role === 'status' && textOf(node).includes('could not be read'))), /^1 line of the project log could not be read and is not listed\.$/)
  const reads = shown.asked.filter(request => request.type === 'project.log').length
  shown.deliver({ type: 'project.changed', project_path: PATH })
  await shown.settle()
  assert.equal(shown.asked.filter(request => request.type === 'project.log').length, reads + 1, 'project.changed does not re-read the log on the Log tab')
  noInvented()
  console.log('PASS logtab: the Log tab lists project.log newest first in plain words, pages back with before, and a card\'s record opens its report')
}

async function empty() {
  const blank = page({ board: board => ({ ...board, progress: { passed: 0, total: 0, percent: 0 }, pace: { per_shift: 0, shifts_left: null }, bars: [], needs_you: [], goals: [], owners: [], shifts: [], briefing: { last: null, done: [], next: [], handoff: null }, rulings: [] }) })
  const tree = await blank.settle()
  assert.equal(textOf(nodes(tree).find(node => node.type === 'h3')), 'Nothing on the board yet.', 'A new project is described as a level slope')
  const said = textOf(nodes(classed(tree, 'pp-slope')[0]).find(node => node.type === 'p'))
  assert.equal(said.trim(), 'No card has a check yet.', 'A new project counts 0 of 0 checks: ' + said)
  noInvented()
  console.log('PASS empty: a new project says there is nothing on the board yet rather than counting nothing')
}

async function openReport(shown, title) {
  let tree = await shown.settle()
  const tile = classed(tree, 'pp-card').find(node => textOf(classed(node, 'pp-card__t')) === title) ?? classed(tree, 'pp-goal').find(node => textOf(node.props.children[0]) === title)
  assert.ok(tile, 'No tile reads ' + title)
  tile.props.onClick()
  tree = await shown.settle()
  const detail = classed(tree, 'pp-detail')[0]
  assert.ok(detail, 'The tile for ' + title + ' opened no report')
  return detail
}
const control = (detail, label) => nodes(detail).find(node => node.props['aria-label'] === label)
const field = (scope, label) => nodes(scope).find(node => node.props['aria-label'] === label)
const writes = shown => shown.asked.filter(request => !['project.board', 'project.report', 'project.log'].includes(request.type))

async function assign() {
  const shown = page()
  let detail = await openReport(shown, 'Per-device scope')
  const box = control(detail, 'Assign')
  assert.ok(box, 'A card report offers no way to assign it')
  same(nodes(field(box, 'Session doing it')).filter(node => node.type === 'option').map(node => node.props.value), ['', 's_atlas1'], 'The sessions offered are not the live sessions of this project')
  field(box, 'Who owns it').props.onChange({ target: { value: 'person' } })
  field(box, 'Their name').props.onChange({ target: { value: 'Owner' } })
  let tree = await shown.settle()
  detail = classed(tree, 'pp-detail')[0]
  field(control(detail, 'Assign'), 'Session doing it').props.onChange({ target: { value: 's_atlas1' } })
  tree = await shown.settle()
  button(control(classed(tree, 'pp-detail')[0], 'Assign'), 'Assign').props.onClick()
  tree = await shown.settle()
  same(writes(shown), [{ type: 'project.assign', project_path: PATH, card: 'c10', owner: { kind: 'person', name: 'Owner' }, session_id: 's_atlas1' }])
  same(shown.asked.at(-1), { type: 'project.report', project_path: PATH, card: 'c10' }, 'The report is not read again after the card was assigned')
  button(control(classed(tree, 'pp-detail')[0], 'Assign'), 'Unassign').props.onClick()
  await shown.settle()
  same(writes(shown).at(-1), { type: 'project.assign', project_path: PATH, card: 'c10', owner: null, session_id: null })

  const refused = page({ refuse: { 'project.assign': 'c10 is dropped, so it cannot be assigned. Add a new card instead.' } })
  detail = await openReport(refused, 'Per-device scope')
  field(control(detail, 'Assign'), 'Their name').props.onChange({ target: { value: 'Atlas' } })
  tree = await refused.settle()
  button(control(classed(tree, 'pp-detail')[0], 'Assign'), 'Assign').props.onClick()
  tree = await refused.settle()
  const said = nodes(control(classed(tree, 'pp-detail')[0], 'Assign')).find(node => node.props.role === 'alert')
  assert.ok(said, 'A refused assignment is not said beside the control')
  assert.equal(textOf(said), 'c10 is dropped, so it cannot be assigned. Add a new card instead.')
  noInvented()
  console.log('PASS assign: a card is assigned to an agent or a person with one of the live sessions, unassigned, and a refusal is said beside the control in the daemon\'s words')
}

async function checks() {
  const shown = page()
  let detail = await openReport(shown, 'Per-device scope')
  const rows = nodes(detail).filter(node => /^Check \d+$/.test(node.props['aria-label'] ?? ''))
  assert.equal(rows.length, 7, 'Every check of the card has a control')
  field(rows[4], 'Proof for an "answer" device cannot change settings').props.onChange({ target: { value: 'The settings change was refused' } })
  let tree = await shown.settle()
  button(nodes(classed(tree, 'pp-detail')[0]).find(node => node.props['aria-label'] === 'Check 5'), 'Pass').props.onClick()
  tree = await shown.settle()
  button(nodes(classed(tree, 'pp-detail')[0]).find(node => node.props['aria-label'] === 'Check 1'), 'Un-pass').props.onClick()
  tree = await shown.settle()
  same(writes(shown), [
    { type: 'project.check', project_path: PATH, card: 'c10', index: 4, passed: true, proof: 'The settings change was refused' },
    { type: 'project.check', project_path: PATH, card: 'c10', index: 0, passed: false, proof: '' },
  ], 'Pass and un-pass do not send the check, its state and its proof')
  const refused = page({ refuse: { 'project.check': 'Check 7 of c10 is passed only by a person.' } })
  detail = await openReport(refused, 'Per-device scope')
  button(nodes(detail).find(node => node.props['aria-label'] === 'Check 7'), 'Pass').props.onClick()
  tree = await refused.settle()
  const row = nodes(classed(tree, 'pp-detail')[0]).find(node => node.props['aria-label'] === 'Check 7')
  assert.equal(textOf(nodes(row).find(node => node.props.role === 'alert')), 'Check 7 of c10 is passed only by a person.', 'A refused check is not said beside that check')
  assert.ok(!nodes(nodes(classed(tree, 'pp-detail')[0]).find(node => node.props['aria-label'] === 'Check 6')).some(node => node.props.role === 'alert'), 'A refusal is shown beside the wrong check')
  noInvented()
  console.log('PASS checks: each check passes or un-passes with its proof, and a refusal is said beside that check')
}

async function drop() {
  const shown = page()
  let detail = await openReport(shown, 'Per-device scope')
  button(control(detail, 'Drop'), 'Drop this card').props.onClick()
  let tree = await shown.settle()
  assert.equal(writes(shown).length, 0, 'Drop sends before it is confirmed')
  let box = control(classed(tree, 'pp-detail')[0], 'Drop')
  assert.match(textOf(box), /^Drop this card and its 7 checks\?/, 'Dropping a card does not say its checks go with it: ' + textOf(box))
  assert.equal(button(box, 'Drop it').props.disabled, true, 'A drop can be sent without saying why')
  button(box, 'Keep it').props.onClick()
  tree = await shown.settle()
  assert.equal(writes(shown).length, 0)
  button(control(classed(tree, 'pp-detail')[0], 'Drop'), 'Drop this card').props.onClick()
  tree = await shown.settle()
  field(control(classed(tree, 'pp-detail')[0], 'Drop'), 'Why it is dropped').props.onChange({ target: { value: 'Not for launch' } })
  tree = await shown.settle()
  button(control(classed(tree, 'pp-detail')[0], 'Drop'), 'Drop it').props.onClick()
  await shown.settle()
  same(writes(shown), [{ type: 'project.note', project_path: PATH, card: 'c10', kind: 'drop', text: 'Not for launch' }])

  const goal = page({ refuse: { 'project.note': 'c2 was dropped already.' } })
  detail = await openReport(goal, 'Mobile app')
  button(control(detail, 'Drop'), 'Drop this goal').props.onClick()
  tree = await goal.settle()
  box = control(classed(tree, 'pp-detail')[0], 'Drop')
  assert.match(textOf(box), /^Drop this goal and its 4 cards\?/, 'Dropping a goal does not say its cards go with it')
  field(box, 'Why it is dropped').props.onChange({ target: { value: 'Moved to next year' } })
  tree = await goal.settle()
  button(control(classed(tree, 'pp-detail')[0], 'Drop'), 'Drop it').props.onClick()
  tree = await goal.settle()
  assert.equal(textOf(nodes(control(classed(tree, 'pp-detail')[0], 'Drop')).find(node => node.props.role === 'alert')), 'c2 was dropped already.', 'A refused drop is not said beside the control')
  const single = page({ board: board => ({ ...board, goals: board.goals.map(goal => goal.id === 'c2' ? { ...goal, cards: goal.cards.slice(0, 1) } : goal) }) })
  detail = await openReport(single, 'Mobile app')
  button(control(detail, 'Drop'), 'Drop this goal').props.onClick()
  tree = await single.settle()
  assert.match(textOf(control(classed(tree, 'pp-detail')[0], 'Drop')), /^Drop this goal and its 1 card\?/, 'One card is worded as many')
  const held = fixture.card.card
  const was = held.checks
  try {
    for (const [checks, said] of [[was.slice(0, 1), /^Drop this card and its 1 check\?/], [[], /^Drop this card\?(?! and)/]]) {
      held.checks = checks
      const one = page()
      const opened = await openReport(one, 'Per-device scope')
      button(control(opened, 'Drop'), 'Drop this card').props.onClick()
      tree = await one.settle()
      assert.match(textOf(control(classed(tree, 'pp-detail')[0], 'Drop')), said, 'A card with ' + checks.length + ' checks is not asked about as it is')
    }
  } finally {
    held.checks = was
  }
  noInvented()
  console.log('PASS drop: a card or a goal is dropped only after a confirmation that says what goes with it (a card its checks, one or many, and nothing when it has none; a goal its cards), and a refusal is said beside the control')
}

async function coordinator() {
  const shown = page()
  let tree = await shown.settle()
  const pills = classed(tree, 'pp-pill').map(textOf)
  assert.ok(pills.includes('Coordinator working'), 'The header does not say the coordinator is working: ' + pills.join(' | '))
  button(classed(tree, 'pp-head')[0], 'Open the coordinator').props.onClick()
  same(shown.opened, ['s_coord1'], 'Open the coordinator does not attach the board\'s coordinator session')
  nodes(tree).find(node => node.type === 'input' && node.props['aria-label'] === 'Say what you want done').props.onChange({ target: { value: 'Get three quotes for the roof' } })
  tree = await shown.settle()
  button(tree, 'Ask').props.onClick()
  tree = await shown.settle()
  same(writes(shown), [{ type: 'project.ask', project_path: PATH, text: 'Get three quotes for the roof' }])
  const sent = nodes(tree).find(node => node.props.role === 'status' && textOf(node).startsWith('Sent to the coordinator'))
  assert.ok(sent, 'Nothing says the request went to the coordinator')
  assert.match(textOf(sent), /^Sent to the coordinator\. It was started for this\. Open the coordinator$/)
  button(sent, 'Open the coordinator').props.onClick()
  same(shown.opened, ['s_coord1', 's_coord9'], 'The reply\'s coordinator session is not the one opened')

  assert.ok(!classed(tree, 'pp-pill').map(textOf).includes('Its last turn reached no answer'), 'A coordinator whose last turn was answered is said to have failed')
  const idle = page({ board: board => ({ ...board, project: { ...board.project, coordinator: { session_id: 's_coord1', running: false, state: null, last_turn_failed: true } } }) })
  const idleTree = await idle.settle()
  assert.ok(classed(idleTree, 'pp-pill').map(textOf).includes('Its last turn reached no answer'), 'A coordinator whose last turn reached no answer is not said to have failed')
  const none = page({ board: board => ({ ...board, project: { ...board.project, coordinator: null } }), refuse: { 'project.ask': 'The coordinator could not reach a model: connection refused.' } })
  tree = await none.settle()
  assert.ok(classed(tree, 'pp-pill').map(textOf).includes('No coordinator yet'))
  assert.ok(!nodes(classed(tree, 'pp-head')[0]).some(node => node.type === 'button'), 'Open the coordinator is offered with no coordinator')
  nodes(tree).find(node => node.type === 'input' && node.props['aria-label'] === 'Say what you want done').props.onChange({ target: { value: 'Paint the fence' } })
  tree = await none.settle()
  button(tree, 'Ask').props.onClick()
  tree = await none.settle()
  assert.equal(textOf(nodes(tree).find(node => node.props.role === 'alert')), 'The coordinator could not reach a model: connection refused.', 'A refused ask is not said in the daemon\'s words')
  assert.ok(!textOf(tree).includes('Sent to the coordinator'), 'A refused ask is said to have been sent')
  noInvented()
  console.log('PASS coordinator: the header says whether a coordinator runs and opens it, Ask sends project.ask and says it went to the coordinator, and a refusal is said as the daemon gave it')
}

const item = (tree, kind, at = 0) => classed(tree, 'pp-item').filter((node, index) => fixtureKinds[index] === kind)[at]
let fixtureKinds = []
function withNeeds(needs) {
  fixtureKinds = needs.map(one => one.kind)
  return board => ({ ...board, needs_you: needs })
}

async function hostile() {
  const base = fixture.board.needs_you.find(one => one.kind === 'permission')
  const whole = 'echo ok\nls \u200bdocs\u00adfolder café'
  const shown = page({ board: withNeeds([{ ...base, whole }]) })
  let tree = await shown.settle()
  let permission = item(tree, 'permission')
  assert.ok(classed(permission, 'ask').length === 1, 'The inbox does not draw the permission with the session view\'s own prompt')
  assert.equal(textOf(classed(permission, 'ask__title')[0]), 'Bash is asking to run')
  same(classed(permission, 'ask__fact').map(textOf), base.facts, 'The prompt\'s facts are not shown')
  assert.equal(textOf(classed(permission, 'ask__wholeText')[0]), 'echo ok\\nls <U+200B>docs<U+00AD>folder café', 'What runs is not shown whole, with its newline and hidden characters named')
  assert.match(textOf(permission), /Non-ASCII characters: é U\+00E9/)
  assert.match(textOf(classed(permission, 'ask__scope')[0]), /Session grant: Bash npm \*\./, 'What "for this session" grants is not said')
  same(classed(permission, 'ask__actions').flatMap(row => nodes(row).filter(node => node.type === 'button').map(textOf)), ['Allow once', 'Allow for this session', 'Deny'])
  button(permission, 'Allow for this session').props.onClick()
  await shown.settle()
  same(shown.asked.filter(request => request.type === 'perm.decide'), [{ type: 'perm.decide', session_id: 's_juno1', call_id: 'call_7', answer: 'session', typed: '' }], 'The answer is not sent for that session and call')

  const confirm = page({ board: withNeeds([{ ...base, confirm: true }]) })
  tree = await confirm.settle()
  permission = item(tree, 'permission')
  same(classed(permission, 'ask__actions').flatMap(row => nodes(row).filter(node => node.type === 'button').map(textOf)), ['Allow once', 'Deny'], 'A prompt that cannot be undone offers more than once or not at all')
  nodes(permission).find(node => node.type === 'input' && node.props.placeholder === 'I understand').props.onChange({ target: { value: 'I understand' } })
  tree = await confirm.settle()
  button(item(tree, 'permission'), 'Allow once').props.onClick()
  await confirm.settle()
  same(confirm.asked.filter(request => request.type === 'perm.decide'), [{ type: 'perm.decide', session_id: 's_juno1', call_id: 'call_7', answer: 'once', typed: 'I understand' }], 'The typed confirmation is not sent with the answer')

  const below = 'This device is paired at write, and lifting the syscall filter needs admin. Raise its level from a device at Admin.'
  const waiver = page({ board: withNeeds([{ ...base, prompt_kind: 'waiver' }]), refuse: { 'perm.decide': below } })
  tree = await waiver.settle()
  permission = item(tree, 'permission')
  same(classed(permission, 'ask__actions').flatMap(row => nodes(row).filter(node => node.type === 'button').map(textOf)), ['Lift the filter for Bash this session', 'Leave the tool blocked'], 'A waiver is not offered as the session view offers it')
  nodes(permission).find(node => node.type === 'input' && node.props.placeholder === 'Bash').props.onChange({ target: { value: 'Bash' } })
  tree = await waiver.settle()
  button(item(tree, 'permission'), 'Lift the filter for Bash this session').props.onClick()
  tree = await waiver.settle()
  assert.equal(textOf(classed(item(tree, 'permission'), 'ask__refused')[0]), below, 'A refusal for the device\'s level is not shown in the daemon\'s words')
  noInvented()
  console.log('PASS hostile: the inbox answers a permission in place with the session view\'s own prompt (what runs named whole, the grant, the typed confirmation, a waiver) and shows a refusal in the daemon\'s words')
}

async function options() {
  const base = fixture.board.needs_you.find(one => one.kind === 'decision')
  const longA = 'Keep the state the agent had, including '.padEnd(320, 'every file it wrote and every setting it changed, ') + ' end A'
  const longB = 'Keep the state the agent had, including '.padEnd(320, 'every file it wrote and every setting it changed, ') + ' end B'
  const question = 'Which should agent update do? '.padEnd(400, 'It matters because the appliance restarts agents nightly. ')
  const choices = [longA, longB, 'Yes', 'Yes']
  const shown = page({ board: withNeeds([{ ...base, text: question, options: choices }]) })
  let tree = await shown.settle()
  let decision = item(tree, 'decision')
  const labels = nodes(decision).filter(node => node.type === 'button' && node.props.className.includes('pp-btn--option'))
  assert.equal(labels.length, 4, 'An option has no button')
  const drawn = labels.map(textOf)
  assert.equal(new Set(drawn).size, 4, 'Two options read the same on their buttons: ' + JSON.stringify(drawn))
  assert.ok(drawn.slice(0, 2).every(label => label.includes('…') && Array.from(label).length <= 80), 'A long option is drawn whole on its button: ' + JSON.stringify(drawn))
  assert.ok(drawn[0].endsWith('end A') && drawn[1].endsWith('end B'), 'Two options that differ only at their ends do not show the ends: ' + JSON.stringify(drawn))
  same(labels.map(node => node.props.title), choices, 'The whole option is not one hover away on its button')
  assert.ok(classed(decision, 'pp-clamp').length === 1, 'A long question is not clamped')
  button(decision, 'Show all').props.onClick()
  tree = await shown.settle()
  decision = item(tree, 'decision')
  assert.equal(classed(decision, 'pp-clamp').length, 0, 'Show all does not show the whole question')
  same(nodes(classed(decision, 'pp-options-whole')[0]).filter(node => node.type === 'li').map(textOf), choices, 'Show all does not list every option whole')
  nodes(decision).filter(node => node.type === 'button' && node.props.className.includes('pp-btn--option'))[1].props.onClick()
  await shown.settle()
  same(shown.asked.filter(request => request.type === 'project.note').map(request => request.text), [longB], 'The option clicked is not the option sent')
  noInvented()
  console.log('PASS options: long options and questions are clamped with the whole text one click away, and no two buttons read the same')
}

async function accept() {
  const review = fixture.board.needs_you.find(one => one.kind === 'review')
  const twice = board => {
    const goals = board.goals.map(goal => ({ ...goal, cards: goal.cards.map(card => card.id === 'c15' ? { ...card, checks: [...card.checks, { text: 'Publishing the release is approved', person: true, passed: false, proof: '', by: null, at: null }], total: card.total + 1 } : card) }))
    return { ...withNeeds([review])(board), goals }
  }
  const shown = page({ board: twice })
  let tree = await shown.settle()
  let it = item(tree, 'review')
  assert.ok(!textOf(it).includes('Owner accepts the change'), 'The check is shown before Accept is pressed')
  button(it, 'Accept').props.onClick()
  tree = await shown.settle()
  it = item(tree, 'review')
  const rows = classed(it, 'pp-accepting')
  same(rows.map(row => textOf(nodes(row).find(node => node.type === 'q'))), ['Owner accepts the change', 'Publishing the release is approved'], 'Accept does not show the text of each check it would pass')
  assert.equal(shown.asked.filter(request => request.type === 'project.check').length, 0, 'Accept passed a check before the operator saw it')
  nodes(rows[1]).find(node => node.type === 'button').props.onClick()
  await shown.settle()
  same(shown.asked.filter(request => request.type === 'project.check'), [{ type: 'project.check', project_path: PATH, card: 'c15', index: 7 }], 'The check passed is not the one whose text was shown')
  noInvented()
  console.log('PASS accept: Accept shows the text of every open check a person passes and passes only the one chosen')
}

async function kinds() {
  const shown = page()
  let tree = await shown.settle()
  const avatars = classed(tree, 'pp-who').filter(node => !node.props.className.includes('pp-who--none'))
  assert.ok(avatars.length > 10)
  for (const who of avatars) {
    const marked = classed(who, 'pp-kind').map(textOf)
    assert.ok(who.props.className.includes('pp-who--resolute') || (marked.length === 1 && ['agent', 'person'].includes(marked[0])), 'A name is drawn without saying agent or person: ' + textOf(who))
  }
  for (const from of classed(tree, 'pp-from').map(textOf).filter(line => /·/.test(line) && !/^\d/.test(line))) {
    assert.match(from, /^(Resolute|\S.* \((agent|person)\)) · /, 'A from line names someone without saying agent or person: ' + from)
  }
  const owner = classed(tree, 'pp-owner').find(row => textOf(row).startsWith('OOwner'))
  assert.equal(textOf(classed(owner, 'pp-kind')[0]), 'person')
  button(tree, 'Log').props.onClick()
  tree = await shown.settle()
  const resolute = classed(tree, 'pp-logrow').find(row => textOf(row).includes('written from the log'))
  assert.ok(resolute, 'The daemon\'s own record is not in the log')
  assert.ok(classed(resolute, 'pp-who--resolute').length === 1 && classed(resolute, 'pp-kind').length === 0, 'A record the daemon wrote is not drawn as Resolute, neither agent nor person')
  assert.ok(!textOf(tree).includes('(daemon)'))
  noInvented()
  console.log('PASS kinds: every owner and every author is marked agent or person, and the daemon\'s own record is drawn as Resolute')
}

async function files() {
  const shown = page()
  let detail = await openReport(shown, 'Per-device scope')
  const toggle = button(detail, 'Files changed (3)')
  assert.equal(classed(detail, 'pp-files').length, 0)
  toggle.props.onClick()
  const tree = await shown.settle()
  same(nodes(classed(classed(tree, 'pp-detail')[0], 'pp-files')[0]).filter(node => node.type === 'code').map(textOf), fixture.card.files, 'Files changed does not list the files the report names, in its order')
  noInvented()
  const capped = page({ report: data => ({ ...data, files: Array.from({ length: 200 }, (_, index) => `file-${index}.txt`), files_truncated: true }) })
  const cut = await openReport(capped, 'Per-device scope')
  assert.match(textOf(cut), /additional files are omitted/, 'The report presents a capped file list as complete')
  console.log('PASS files: a card report says how many files its sessions wrote and lists them one click away')
}

async function advanced() {
  const shown = page({ refuse: {} })
  let tree = await shown.settle()
  button(tree, 'Advanced').props.onClick()
  tree = await shown.settle()
  same(shown.asked.at(-1), { type: 'project.settings', project_path: PATH }, 'The Advanced tab does not read project.settings')
  const rows = classed(tree, 'pp-setting')
  same(rows.map(row => row.props['aria-label']), ['max_tool_calls_per_turn', 'paste_collapse_threshold'], 'The Advanced tab offers keys the daemon did not list, or leaves one out')
  const value = row => nodes(row).find(node => node.type === 'input')
  assert.equal(value(rows[0]).props.value, '40')
  assert.equal(value(rows[1]).props.value, '')
  assert.equal(value(rows[1]).props.placeholder, 'yours', 'An unset key does not say yours applies')
  assert.match(textOf(rows[1]), /Unset here: yours applies\./)
  value(rows[0]).props.onChange({ target: { value: '25' } })
  tree = await shown.settle()
  button(classed(tree, 'pp-setting')[0], 'Save').props.onClick()
  tree = await shown.settle()
  same(shown.asked.filter(request => request.type === 'project.setting.set'), [{ type: 'project.setting.set', project_path: PATH, key: 'max_tool_calls_per_turn', value: '25' }])
  assert.equal(shown.asked.filter(request => request.type === 'project.settings').length, 2, 'The settings are not read again after a save')
  button(classed(tree, 'pp-setting')[0], 'Clear').props.onClick()
  tree = await shown.settle()
  button(classed(tree, 'pp-setting')[0], 'Save').props.onClick()
  await shown.settle()
  same(shown.asked.filter(request => request.type === 'project.setting.set').at(-1), { type: 'project.setting.set', project_path: PATH, key: 'max_tool_calls_per_turn', value: '' }, 'Clear does not send an empty value')

  const refused = page({ refuse: { 'project.setting.set': '`paste_collapse_threshold` is yours to set, not a project\'s. Nothing was saved.' } })
  tree = await refused.settle()
  button(tree, 'Advanced').props.onClick()
  tree = await refused.settle()
  nodes(classed(tree, 'pp-setting')[1]).find(node => node.type === 'input').props.onChange({ target: { value: '9' } })
  tree = await refused.settle()
  button(classed(tree, 'pp-setting')[1], 'Save').props.onClick()
  tree = await refused.settle()
  assert.equal(textOf(nodes(classed(tree, 'pp-setting')[1]).find(node => node.props.role === 'alert')), '`paste_collapse_threshold` is yours to set, not a project\'s. Nothing was saved.', 'A refused setting is not said beside it in the daemon\'s words')
  assert.ok(!nodes(classed(tree, 'pp-setting')[0]).some(node => node.props.role === 'alert'), 'A refusal is shown beside the wrong setting')
  noInvented()
  console.log('PASS advanced: the Advanced tab lists the keys the project may set with its value or yours, saves and clears one, and says a refusal beside it')
}

async function coordinatorStates() {
  const words = {}
  for (const [state, running, failed, expect] of [
    ['running', true, false, 'Coordinator working'],
    ['queued', true, false, 'Coordinator working'],
    ['waiting_user_input', true, false, 'Coordinator waiting for you'],
    ['waiting_permission', true, false, 'Coordinator waiting for you'],
    ['detached', true, false, 'Coordinator waiting for you'],
    ['completed', true, false, 'Coordinator ended'],
    ['failed', true, false, 'Coordinator ended'],
    [null, false, false, 'Coordinator ended'],
    ['waiting_user_input', true, true, 'Its last turn reached no answer'],
  ]) {
    const shown = page({ board: board => ({ ...board, project: { ...board.project, coordinator: { session_id: 's_coord9', running, state, last_turn_failed: failed } } }) })
    let tree = await shown.settle()
    const pills = classed(classed(tree, 'pp-head')[0], 'pp-pill').map(textOf)
    assert.ok(pills.includes(expect), `state ${state}, running ${running}, last turn failed ${failed}: the header says ${pills.join(' | ')}, not ${expect}`)
    assert.ok(nodes(classed(tree, 'pp-head')[0]).some(node => node.type === 'button' && textOf(node) === 'Open the coordinator'), 'The coordinator cannot be opened from the header in state ' + state)
    nodes(tree).find(node => node.type === 'input' && node.props['aria-label'] === 'Say what you want done').props.onChange({ target: { value: 'Paint the fence' } })
    tree = await shown.settle()
    button(tree, 'Ask').props.onClick()
    tree = await shown.settle()
    const sent = textOf(nodes(tree).find(node => node.props.role === 'status' && textOf(node).startsWith('Sent to the coordinator')))
    words[expect] = sent
    if (failed) {
      assert.match(sent, /^Sent to the coordinator\. It was started for this\. Its last turn reached no answer\. Open the coordinator$/, 'After an ask whose turn reached no answer, the page does not say so: ' + sent)
      assert.ok(classed(classed(tree, 'pp-head')[0], 'pp-pill--failed').length === 1, 'A last turn that reached no answer is not marked')
    }
  }
  assert.match(words['Coordinator working'], /It is working on it\./)
  assert.match(words['Coordinator waiting for you'], /It is waiting for you\./)
  assert.match(words['Coordinator ended'], /It has ended\./)
  noInvented()
  console.log('PASS coordinatorStates: working, waiting for you, its last turn reached no answer and ended are each said in the header and after an ask, with Open the coordinator')
}

async function sessionsMoved() {
  ticks.sessions = 0
  const shown = page()
  await shown.settle()
  const reads = () => shown.asked.filter(request => request.type === 'project.board').length
  assert.equal(reads(), 1)
  ticks.sessions = 1
  await shown.settle()
  assert.equal(reads(), 2, 'A session changing state (the coordinator is one) does not re-read the board, so its state goes stale')
  ticks.sessions = 0
  console.log('PASS sessionsMoved: a change to the sessions re-reads the board, so the coordinator\'s state is drawn as it is')
}

async function recheck() {
  timers.length = 0
  let failed = false
  const shown = page({ board: board => ({ ...board, project: { ...board.project, coordinator: { session_id: 's_coord1', running: true, state: 'running', last_turn_failed: failed } } }) })
  let tree = await shown.settle()
  assert.ok(classed(classed(tree, 'pp-head')[0], 'pp-pill').map(textOf).includes('Coordinator working'))
  assert.equal(timers.length, 0, 'The page polls the board on a timer while the coordinator works; the daemon sends project.changed when it changes')
  failed = true
  shown.deliver({ type: 'project.changed', project_path: PATH })
  tree = await shown.settle()
  assert.ok(classed(classed(tree, 'pp-head')[0], 'pp-pill').map(textOf).includes('Its last turn reached no answer'), 'The frame for the coordinator\'s change did not draw its new state')
  assert.equal(timers.length, 0, 'The page set a timer after the frame')
  console.log('PASS recheck: the page re-reads the board on the frame the daemon sends when the coordinator changes, and does not poll')
}

async function authors() {
  const withResolute = board => {
    const shifts = board.shifts.map((shift, index) => index === 3 ? { ...shift, authors: [...shift.authors, { name: 'Resolute', kind: 'daemon' }] } : shift)
    return { ...board, shifts }
  }
  const shown = page({ board: withResolute })
  let tree = await shown.settle()
  assert.match(textOf(classed(tree, 'pp-brief')[0]), /^Last time.*Day shift, 9 h, Atlas \(agent\) solo\./, 'Last time names its author without saying agent or person')
  button(tree, 'By time').props.onClick()
  tree = await shown.settle()
  const rows = classed(tree, 'pp-shift').map(row => textOf(nodes(row).find(node => node.type === 'b')))
  assert.ok(rows.some(title => title.includes('Atlas (agent), Wren (agent), Owner (person)')), 'A shift with a person in it does not say so: ' + rows.join(' | '))
  assert.ok(rows.some(title => title.includes('Juno (agent), Resolute')), 'A shift the daemon wrote in does not name Resolute as itself: ' + rows.join(' | '))
  for (const title of rows.filter(title => !/ now /.test(title))) {
    for (const name of ['Atlas', 'Wren', 'Kestrel', 'Juno', 'Owner']) {
      if (title.includes(name)) assert.match(title, new RegExp(name + ' \\((agent|person)\\)'), name + ' is named without saying agent or person: ' + title)
    }
  }
  noInvented()
  console.log('PASS authors: the time lens and Last time mark each shift author agent or person, and the daemon as Resolute')
}

async function renderer() {
  const r = require('./render.cjs')
  const h = r.react
  function Ids() { const a = h.useId(); const b = h.useId(); return r.jsx.jsx('p', { children: [a, '|', b] }) }
  const ids = r.textOf(await r.mount(Ids, {}).settle()).split('|')
  assert.notEqual(ids[0], ids[1], 'Two useId calls in one component return the same id')

  const cleaned = []
  function Child() { h.useEffect(() => () => { cleaned.push('child') }, []); return r.jsx.jsx('span', { children: 'child' }) }
  function Parent({ show }) { return r.jsx.jsx('div', { children: show.value ? r.jsx.jsx(Child, {}) : null }) }
  const show = { value: true }
  const shown = r.mount(Parent, { show })
  await shown.settle()
  show.value = false
  await shown.settle()
  same(cleaned, ['child'], 'A component no longer drawn did not run its cleanup')

  function Slow() {
    const [said, setSaid] = h.useState('waiting')
    h.useEffect(() => { new Promise(resolve => setTimeout(resolve, 0)).then(() => new Promise(resolve => setImmediate(resolve))).then(() => setSaid('landed')) }, [])
    return r.jsx.jsx('p', { children: said })
  }
  assert.equal(r.textOf(await r.mount(Slow, {}).settle()), 'landed', 'settle returned before the mocked reply had landed')

  let tell = null
  let value = 'first'
  const subscribe = listener => { tell = listener; return () => { tell = null } }
  function Store() { return r.jsx.jsx('p', { children: h.useSyncExternalStore(subscribe, () => value) }) }
  const store = r.mount(Store, {})
  await store.settle()
  assert.ok(typeof tell === 'function', 'useSyncExternalStore did not subscribe')
  value = 'second'
  tell()
  assert.equal(r.textOf(await store.settle()), 'second', 'A store change did not draw again')

  const two = { type: 'div', props: { children: [{ type: 'button', props: { children: 'Save', onClick() {} } }, { type: 'button', props: { children: 'Save', onClick() {} } }] } }
  assert.throws(() => r.button(two, 'Save'), /2 buttons read "Save"/, 'Two buttons with the same words are taken as one')
  console.log('PASS renderer: distinct ids per useId, cleanups of components no longer drawn, settle waits for replies, stores are subscribed, and an ambiguous button is refused')
}

async function percent() {
  const at = (passed, total) => board => {
    for (const goal of board.goals) for (const card of goal.cards) if (card.id === 'c10') Object.assign(card, { passed, total, column: 'doing' })
    return board
  }
  const held = fixture.card.card
  const was = { passed: held.passed, total: held.total }
  try {
    for (const [passed, total, floored] of [[2, 3, 66], [199, 200, 99]]) {
      Object.assign(held, { passed, total })
      const shown = page({ board: at(passed, total) })
      const tree = await shown.settle()
      const tile = classed(tree, 'pp-card').find(node => textOf(classed(node, 'pp-card__t')) === 'Per-device scope')
      const width = nodes(tile).find(node => node.type === 'i')?.props.style.width
      assert.equal(width, floored + '%', passed + ' of ' + total + ' draws its bar at ' + width + ', not at the ' + floored + '% the daemon would say')
      const detail = await openReport(shown, 'Per-device scope')
      assert.match(textOf(detail), new RegExp(passed + ' of ' + total + ' checks pass \\(' + floored + '%\\)'), 'the report rounds where the daemon floors: ' + textOf(detail).slice(0, 200))
    }
  } finally {
    Object.assign(held, was)
  }
  console.log('PASS percent: 2 of 3 reads 66% and 199 of 200 reads 99% on the tile and in the report, floored as the daemon floors')
}

async function sessiongrant() {
  const base = fixture.board.needs_you.find(one => one.kind === 'permission')
  const answers = tree => classed(item(tree, 'permission'), 'ask__actions').flatMap(row => nodes(row).filter(node => node.type === 'button').map(textOf))
  const admin = page({ board: withNeeds([base]) })
  let tree = await admin.settle()
  same(answers(tree), ['Allow once', 'Allow for this session', 'Deny'], 'the control failed: a page at Admin is not offered a grant for the session')
  const write = page({ level: 'write', device: 'd_phone', board: withNeeds([base]) })
  tree = await write.settle()
  same(answers(tree), ['Allow once', 'Deny'], 'A page below Admin is offered Allow for this session, which the daemon refuses from it')
  assert.match(textOf(classed(item(tree, 'permission'), 'ask__scope')[0]), /This call only\. A session grant of .* needs Admin\./, 'A page below Admin promises a grant for the session')
  console.log('PASS sessiongrant: the project page offers Allow for this session only at Admin, and below it says the grant takes a page at Admin')
}

async function templatefolders() {
  const list = projectsList()
  let tree = await list.settle()
  button(tree, 'New project').props.onClick()
  tree = await list.settle()
  nodes(tree).find(node => node.type === 'input' && node.props.name === 'where' && !node.props.checked).props.onChange()
  tree = await list.settle()
  const said = () => textOf(nodes(tree).find(node => node.type === 'p' && node.props.className === 'hint'))
  const seen = {}
  for (const template of ['none', 'code', 'research', 'writing']) {
    nodes(tree).find(node => node.type === 'input' && node.props.value === template).props.onChange()
    tree = await list.settle()
    seen[template] = said()
  }
  for (const template of ['none', 'code']) {
    assert.match(seen[template], /^Existing files are not changed\./, 'the control failed: ' + seen[template])
    assert.equal(seen[template], 'Existing files are not changed. Adds .resolute/.', 'A template with no folders is said to add some: ' + seen[template])
  }
  assert.match(seen.research, /Adds \.resolute\/, sources\/ and notes\/\./, 'Adopting a folder with the research template does not say it adds sources/ and notes/: ' + seen.research)
  assert.match(seen.writing, /Adds \.resolute\/, drafts\/ and notes\/\./, 'Adopting a folder with the writing template does not say it adds drafts/ and notes/: ' + seen.writing)
  console.log('PASS templatefolders: adopting a folder says nothing in it is changed, and a template with folders says which it adds beside what is there')
}

async function safetyasks() {
  const base = fixture.board.needs_you.find(one => one.kind === 'permission')
  const safety = { ...base, prompt_kind: 'safety', grant_scope: '' }
  const shown = page({ device: 'd_phone', board: withNeeds([safety]) })
  let tree = await shown.settle()
  assert.equal(nodes(item(tree, 'permission')).find(node => node.type === 'input' && node.props.id === 'ask-typed'), undefined, 'A safety device question asks for a PIN or a password; it is an ordinary Allow or Deny')
  await button(item(tree, 'permission'), 'Allow once').props.onClick()
  tree = await shown.settle()
  same(shown.asked.filter(request => request.type === 'perm.decide'), [{ type: 'perm.decide', session_id: 's_juno1', call_id: 'call_7', answer: 'once', typed: '' }], 'A safety question is not answered with one plain Allow once')
  const phrase = page({ board: withNeeds([{ ...base, confirm: true }]) })
  tree = await phrase.settle()
  const typedPhrase = nodes(item(tree, 'permission')).find(node => node.type === 'input' && node.props.id === 'ask-typed')
  assert.ok(typedPhrase && typedPhrase.props.type !== 'password' && typedPhrase.props.placeholder === 'I understand', 'a confirm the daemon did not mark as needing the user password asks for a password instead of the phrase the terminal asks')
  const confirm = page({ board: withNeeds([{ ...base, confirm: true, needs_user_password: true }]) })
  tree = await confirm.settle()
  const field = () => nodes(item(tree, 'permission')).find(node => node.type === 'input' && node.props.id === 'ask-typed')
  assert.equal(field().props.type, 'password', 'A question that runs something destructive does not ask the user password in a password field')
  assert.match(textOf(nodes(item(tree, 'permission')).find(node => node.type === 'label' && node.props.htmlFor === 'ask-typed')), /^User password$/, 'The destructive question does not ask for the user password by name')
  assert.ok(!/administrator|understand/i.test(textOf(item(tree, 'permission'))), 'The destructive question asks for the administrator password or a typed phrase')
  assert.equal(button(item(tree, 'permission'), 'Allow once').props.disabled, true, 'A destructive question can be allowed with no password typed')
  field().props.onChange({ target: { value: 'correct horse battery' } })
  tree = await confirm.settle()
  await button(item(tree, 'permission'), 'Allow once').props.onClick()
  tree = await confirm.settle()
  same(confirm.asked.filter(request => request.type === 'perm.decide'), [{ type: 'perm.decide', session_id: 's_juno1', call_id: 'call_7', answer: 'once', typed: 'correct horse battery' }], 'The user password is not sent with the answer')
  assert.equal(field()?.props.value ?? '', '', 'The user password stays on the page after it was sent')
  console.log('PASS safetyasks: a safety device question on the project page is a plain Allow or Deny, and a destructive one asks the user password, sends it with the answer and keeps nothing')
}

async function opensfirst() {
  const base = fixture.board.needs_you.find(one => one.kind === 'permission')
  const order = []
  let release = () => {}
  const shown = page({ board: withNeeds([base]), open: id => { order.push('open ' + id); return new Promise(resolve => { release = resolve }) } })
  let tree = await shown.settle()
  button(item(tree, 'permission'), 'Allow once').props.onClick()
  tree = await shown.settle()
  same(order, ['open s_juno1'], 'Answering a question from the project page does not open its session first, and the daemon refuses a decision from a page that is not watching it')
  same(shown.asked.filter(request => request.type === 'perm.decide'), [], 'The decision was sent before the session it answers was open on this page')
  release()
  await shown.settle()
  same(shown.asked.filter(request => request.type === 'perm.decide'), [{ type: 'perm.decide', session_id: 's_juno1', call_id: 'call_7', answer: 'once', typed: '' }], 'The decision is not sent once the session is open')
  console.log('PASS opensfirst: answering from the project page opens the session first and sends the decision once it is open')
}

async function statesaid() {
  const words = 'waiting for your answer to a permission prompt'
  const shown = page({ sessions: [{ id: 's_q', label: 'Quarterly', state: 'waiting_permission', said: words, lastActivity: 'a minute ago', live: true }] })
  let tree = await shown.settle()
  button(tree, 'Sessions (1)').props.onClick()
  tree = await shown.settle()
  assert.ok(textOf(tree).includes(words), 'The project page does not say the session\'s state in words: ' + textOf(tree))
  assert.doesNotMatch(textOf(tree), /waiting_permission/, 'The project page shows the session\'s state as a code')
  console.log('PASS statesaid: the project page says a session\'s state in words')
}

async function workingcount() {
  const base = fixture.board.needs_you.find(one => one.kind === 'permission')
  const header = tree => textOf(classed(tree, 'pp-pill')[0])
  const busy = page()
  let tree = await busy.settle()
  assert.match(header(tree), /3 sessions open: 3 working$/, 'The header does not say the sessions open and what they are doing: ' + header(tree))
  const between = { open: 1, working: 0, waiting_for_you: 1, waiting_on_permission: 0, waiting_on_question: 0, starting: 0, said: '1 session open: waiting for you' }
  const stopped = page({ board: board => ({ ...withNeeds([base])(board), project: { ...board.project, live_sessions: 0, sessions: between } }) })
  tree = await stopped.settle()
  assert.ok(!/0 sessions working/.test(header(tree)), 'A session open between turns is counted as no session at all: ' + header(tree))
  assert.match(header(tree), /1 session open: waiting for you$/, header(tree))
  assert.ok(nodes(classed(tree, 'pp-pill')[0]).some(node => node.props.className === 'pp-dot'), 'An open session waiting for you shows no sign of life in the header')
  const older = page({ board: board => { const { sessions, ...project } = board.project; return { ...board, project: { ...project, live_sessions: 2 } } } })
  tree = await older.settle()
  assert.match(header(tree), /2 sessions working$/, 'control: a board with no count of open sessions falls back to the running ones: ' + header(tree))
  console.log('PASS workingcount: the header says the sessions open and what each is doing, so a session between turns is not said to be none')
}

async function coordinatorrole() {
  const none = page({ board: board => ({ ...board, project: { ...board.project, coordinator: null } }) })
  let tree = await none.settle()
  const explained = classed(tree, 'pp-explain').map(textOf).join(' ')
  assert.match(explained, /next session started in this folder takes the role/, 'No coordinator is shown with nothing saying how one starts: ' + explained)
  button(tree, 'Sessions (2)').props.onClick()
  tree = await none.settle()
  const make = nodes(tree).filter(node => node.type === 'button' && /^Make .* the coordinator$/.test(node.props['aria-label'] ?? ''))
  assert.equal(make.length, 1, 'Only the open session is offered as the coordinator: ' + make.map(node => node.props['aria-label']).join(' | '))
  make[0].props.onClick()
  tree = await none.settle()
  same(none.asked.filter(request => request.type === 'project.coordinator'), [{ type: 'project.coordinator', project_path: PATH, session_id: 's_atlas1' }], 'Making a session the coordinator did not ask the daemon')
  const held = page()
  tree = await held.settle()
  assert.equal(classed(tree, 'pp-explain').length, 0, 'control: a project with a coordinator is told how one starts')
  console.log('PASS coordinatorrole: with no coordinator the page says how one starts and an open session can be made the coordinator')
}

async function cardfresh() {
  let agentMoved = false
  const shown = page({
    report: held => {
      if (!agentMoved) return held
      held.records = [{ ...held.records[0], seq: 999 }, ...held.records]
      held.card.owner = { kind: 'agent', name: 'Atlas' }
      held.card.checks[4] = { ...held.card.checks[4], passed: true, proof: 'settings refused on an answer device', by: { kind: 'agent', name: 'Atlas' }, at: '1998-10-05T03:00:00Z' }
      return held
    },
  })
  let detail = await openReport(shown, 'Per-device scope')
  const row = (scope, n) => nodes(scope).find(node => node.props['aria-label'] === 'Check ' + n)
  assert.equal(textOf(button(row(detail, 5), 'Pass')).trim(), 'Pass', 'the control failed: check 5 is not open before the agent passes it')
  agentMoved = true
  shown.deliver({ type: 'project.changed', project_path: PATH })
  let tree = await shown.settle()
  detail = classed(tree, 'pp-detail')[0]
  assert.ok(detail, 'The open card closed when the board changed')
  assert.match(textOf(row(detail, 5)), /settings refused on an answer device/, 'The open card still shows the check as it was when it was opened, after the agent passed it with a proof: ' + textOf(row(detail, 5)))
  button(row(detail, 5), 'Un-pass')
  assert.equal(field(control(detail, 'Assign'), 'Their name').props.value, 'Atlas', 'The open card still offers the owner it had when it was opened, so Assign re-sends a stale owner (the card changed within the second it was last changed in, so its updated_at did not move)')
  assert.equal(writes(shown).length, 0, 'the control failed: something was written before anyone pressed a button')
  noInvented()
  console.log('PASS cardfresh: an open card is read again when the board changes, so Pass and Assign act on the card as it now is')
}

async function absentconfirm() {
  const { confirm, ...base } = fixture.board.needs_you.find(one => one.kind === 'permission')
  assert.equal(confirm, false, 'the control failed: the fixture this case drops the field from already asks for a typed confirmation')
  const answers = tree => classed(item(tree, 'permission'), 'ask__actions').flatMap(row => nodes(row).filter(node => node.type === 'button').map(textOf))
  const control = page({ board: withNeeds([{ ...base, confirm }]) })
  same(answers(await control.settle()), ['Allow once', 'Allow for this session', 'Deny'], 'the control failed: a page at Admin is not offered a grant for the session on an item that says confirm is false')
  const shown = page({ board: withNeeds([base]) })
  const tree = await shown.settle()
  same(answers(tree), ['Allow once', 'Deny'], 'A permission whose item carries no confirm field is offered Allow for this session on a page at Admin')
  assert.ok(nodes(item(tree, 'permission')).some(node => node.type === 'input' && node.props.id === 'ask-typed'), 'A permission whose item carries no confirm field asks for no typed confirmation')
  console.log('PASS absentconfirm: a permission whose item carries no confirm field is read as one that cannot be undone, and the project page offers no grant for the session')
}

async function finished() {
  for (const passed of [3, 2]) {
    const shown = page({ board: board => ({ ...board, progress: { passed, total: 3, percent: passed === 3 ? 100 : 67 }, pace: { per_shift: 100, shifts_left: 0 } }) })
    const tree = await shown.settle()
    const overview = textOf(classed(tree, 'pp-slope')[0])
    if (passed === 3) {
      assert.doesNotMatch(overview, /Estimated finish: about/, 'a finished board promises another shift')
      assert.match(overview, /Every check passes/, 'a finished board does not say it is finished')
    } else {
      assert.match(overview, /Estimated finish: about 1 shift/, 'a rounded sliver of unfinished work was reported as finished')
      assert.doesNotMatch(overview, /Every check passes/, 'an unfinished board was reported as complete')
    }
  }
  const empty = page({ board: board => ({ ...board, progress: { passed: 0, total: 0, percent: 0 }, pace: { per_shift: 0, shifts_left: null } }) })
  const text = textOf(classed(await empty.settle(), 'pp-slope')[0])
  assert.match(text, /No card has a check yet/)
  assert.doesNotMatch(text, /Every check passes|Estimated finish: about/)
  noInvented()
  console.log('PASS finished: completion uses passed checks, while a rounded zero with an open check still has a shift estimate')
}

async function partialboard() {
  const whole = page()
  assert.equal(textOf(nodes(await whole.settle()).find(node => node.type === 'h1')), 'Lighthouse', 'the control failed: a whole board is not drawn')
  const without = (held, field) => Object.fromEntries(Object.entries(held).filter(([key]) => key !== field))
  const boards = Object.keys(fixture.board).map(field => [field, board => without(board, field)])
  for (const field of ['done', 'next']) boards.push(['briefing.' + field, board => ({ ...board, briefing: without(board.briefing, field) })])
  const wrong = []
  for (const [field, board] of boards) {
    let text
    try {
      text = textOf(await page({ board }).settle())
    } catch (err) {
      wrong.push(field + ': a board with no ' + field + ' could not be drawn: ' + err.message)
      continue
    }
    if (!text.includes('The daemon answered without the ')) wrong.push(field + ': a board with no ' + field + ' is drawn as if it were whole: ' + text.slice(0, 200))
  }
  assert.deepEqual(wrong, [], wrong.join('\n'))
  console.log('PASS partialboard: a board reply that leaves out a part the page draws is said to be incomplete instead of breaking the page')
}

async function staysput() {
  const moved = []
  const shell = { parentElement: null, scrollHeight: 2000, clientHeight: 900, scrollTo: () => moved.push('shell') }
  const box = { parentElement: shell, scrollHeight: 3000, clientHeight: 500, scrollTop: 100, getBoundingClientRect: () => ({ top: 100, bottom: 600, height: 500 }), scrollTo: to => moved.push(['box', to.top, to.behavior]) }
  const at = (top, bottom) => ({ parentElement: box, getBoundingClientRect: () => ({ top, bottom, height: bottom - top }), scrollIntoView: () => moved.push('scrollIntoView') })
  const scroller = harness.load(path.join(harness.src, 'scrollInItsBox.ts'), {
    globals: { window: { getComputedStyle: node => ({ overflowY: node === box ? 'auto' : 'hidden' }) }, document: { body: null, documentElement: null } },
  })
  scroller.scrollInItsBox(at(650, 750), 'nearest', 'smooth')
  scroller.scrollInItsBox(at(40, 90), 'nearest', 'smooth')
  scroller.scrollInItsBox(at(200, 300), 'nearest', 'smooth')
  same(moved, [['box', 250, 'smooth'], ['box', 40, 'smooth']], 'The report the project page opens is not brought into view by its own scroll box alone (below: down by the overflow, above: up by it, in view: not at all), or a frame the operator cannot scroll was moved: ' + JSON.stringify(moved))
  const callers = []
  const walk = dir => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const at = path.join(dir, entry.name)
      if (entry.isDirectory()) walk(at)
      else if (/\.tsx?$/.test(entry.name) && /\.scrollIntoView\b/.test(fs.readFileSync(at, 'utf8'))) callers.push(path.relative(harness.src, at))
    }
  }
  walk(harness.src)
  same(callers, [], 'A page file scrolls with scrollIntoView, which also moves the page frames that styles.css sets to overflow: hidden, so the operator cannot scroll them back')
  assert.match(fs.readFileSync(path.join(harness.src, 'components/ProjectPage.tsx'), 'utf8'), /scrollInItsBox\(shown\.current, 'nearest', 'smooth'\)/, 'The project page does not bring the opened report into view through its own scroll box')
  console.log('PASS staysput: the opened report is brought into view by its own scroll box only, and no page file calls scrollIntoView')
}
async function unknownProgress() {
  const partial = await page({ board: board => ({ ...board, progress: { passed: 2, total: 2, percent: null, partial: true } }) }).settle();
  assert.match(textOf(partial), /counts cover readable records only/i);
  assert.doesNotMatch(textOf(partial), /Every check passes/);
  const empty = await page({ board: board => ({ ...board, progress: { passed: 0, total: 0, percent: null } }) }).settle();
  assert.match(textOf(empty), /No checks defined/);
  const measured = await page({ board: board => ({ ...board, progress: { passed: 0, total: 2, percent: 0 } }) }).settle();
  assert.match(textOf(measured), /0%/);
  console.log('PASS unknownProgress: unreadable denominator and no checks differ from measured zero');
}

async function partialBrief() {
  const partial = await projectsList({ listed: { projects: [{ ...CARD_ROW, board: { ...CARD_ROW.board, percent: null, partial: true } }], unreadable: [] } }).settle();
  assert.match(textOf(partial), /counts cover readable records only/);
  assert.doesNotMatch(textOf(partial), /null%|0% of checks/);
  const empty = await projectsList({ listed: { projects: [{ ...CARD_ROW, board: { ...CARD_ROW.board, percent: null, total: 0 } }], unreadable: [] } }).settle();
  assert.match(textOf(empty), /No checks defined/);
  console.log('PASS partialBrief: project list summaries name incomplete counts and an undefined percentage');
}

async function phone() {
  const css = fs.readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
  const ruleIn = (text, selector) => {
    const at = text.indexOf(selector + ' {')
    assert.ok(at >= 0, selector + ' has no rule')
    return text.slice(at, text.indexOf('}', at))
  }
  const words = ruleIn(css, '\n.pp-ring b.pp-ring__words')
  const size = Number((words.match(/font-size: (\d+)px;/) || [])[1])
  assert.ok(size > 0 && size <= 20, 'Words in the progress ring are drawn at the 34 px of a percentage, so "No checks defined" runs out of a 138 px ring: ' + words)
  const empty = await page({ board: board => ({ ...board, progress: { passed: 0, total: 0, percent: null } }) }).settle()
  const said = nodes(classed(empty, 'pp-ring')[0]).find(node => node.type === 'b')
  assert.equal(said.props.className, 'pp-ring__words', 'The ring draws "' + textOf(said) + '" at the size of a percentage')
  const measured = await page({ board: board => ({ ...board, progress: { passed: 0, total: 2, percent: 0 } }) }).settle()
  assert.equal(nodes(classed(measured, 'pp-ring')[0]).find(node => node.type === 'b').props.className, undefined, 'control: a measured percentage is drawn small as well, so this case does not tell words from a number')
  const phoneBlock = /@media \(max-width: 640px\) \{([\s\S]*?)\n\}/.exec(css)
  assert.ok(phoneBlock, 'The stylesheet has no rule for a phone-width screen')
  const phoneRules = phoneBlock[1] + '\n}'
  assert.ok(phoneRules.includes('\n  .pp-wrap {'), 'The project page has no phone-width rules, so on a 390 px phone its tabs, Ask row and board run off the right edge and the four board columns are 11 px wide')
  assert.match(ruleIn(phoneRules, '  .pp-tabs,\n  .pp-lens'), /flex-wrap: wrap;/, 'At phone width the tabs stay on one line wider than the screen')
  assert.match(ruleIn(phoneRules, '  .pp-ask'), /min-width: 0;/, 'At phone width the Ask row keeps its 420 px minimum')
  assert.match(ruleIn(phoneRules, '  .pp-ask .pp-in'), /flex: 1 0 100%;/, 'At phone width the Ask field shrinks to nothing beside its buttons')
  assert.match(ruleIn(phoneRules, '  .pp-slope'), /grid-template-columns: 1fr;/, 'At phone width the ring and its headline share a row, a word per line')
  assert.match(ruleIn(phoneRules, '  .pp-three,\n  .pp-split'), /grid-template-columns: 1fr;/, 'At phone width the three briefing cards share one row, and By owner and time keeps its owners and its shifts side by side, the shift card squeezed to 158 px')
  assert.match(ruleIn(phoneRules, '  .pp-detail'), /grid-template-columns: 1fr;/, 'At phone width a card report keeps two columns of about 190 and 160 px')
  assert.match(ruleIn(phoneRules, '  .pp-logrow'), /grid-template-columns: 1fr;/, 'At phone width a Log row keeps its 220 px column and leaves about 100 px for the record')
  assert.match(ruleIn(phoneRules, '  .pp-row > :first-child'), /grid-column: 1 \/ -1;/, 'At phone width a goal keeps its 250 px column and leaves its four board columns 11 px each')
  console.log('PASS phone: words in the progress ring are drawn to fit it, and at phone width the tabs and Ask row wrap, the ring, briefing cards, owners and shifts, card reports, log rows and goals stack, and the board keeps four readable columns')
}

async function definitionunread() {
  const SAID = '.resolute/project.toml does not load (expected `]` at line 1). The owner repairs it; the manual explains it under "The project definition".'
  const alertsOf = tree => nodes(tree).filter(node => node.props && node.props.role === 'alert').map(textOf)
  const broken = await page({ board: board => ({ ...board, definition_unreadable: SAID }) }).settle()
  const alerts = alertsOf(broken)
  assert.ok(alerts.some(text => text === 'Project definition not read: ' + SAID), 'A project whose definition does not load reads as a healthy board: ' + JSON.stringify(alerts))
  const whole = await page({ board: board => ({ ...board, definition_unreadable: null }) }).settle()
  assert.ok(!textOf(whole).includes('Project definition not read'), 'the control failed: a definition that loads is said not to')
  const row = { ...CARD_ROW, board: { ...CARD_ROW.board, definition_unreadable: SAID } }
  const listed = await projectsList({ listed: { projects: [row], unreadable: [] } }).settle()
  assert.match(textOf(listed), /Project definition not read: \.resolute\/project\.toml does not load/, 'The projects list shows a project whose definition does not load as a healthy board: ' + textOf(listed).slice(0, 300))
  const both = await projectsList({ listed: { projects: [{ ...CARD_ROW, board: { ...CARD_ROW.board, definition_unreadable: SAID, unreadable: 'permission denied' } }], unreadable: [] } }).settle()
  const bothSaid = textOf(both)
  assert.ok(bothSaid.includes('Project definition not read') && bothSaid.includes('Board not read: permission denied') && bothSaid.indexOf('Project definition not read') < bothSaid.indexOf('Board not read'), 'A broken definition replaces the unreadable log on the list instead of being said first beside it: ' + bothSaid.slice(0, 400))
  const counted = textOf(listed)
  assert.ok(/Project definition not read: [^·]+· \d+ goals? · /.test(counted), 'A broken definition replaces the board counts on the list instead of being said first beside them: ' + counted.slice(0, 400))
  const plain = await projectsList({ listed: { projects: [CARD_ROW], unreadable: [] } }).settle()
  assert.ok(!textOf(plain).includes('Project definition not read'), 'the control failed: a list row without the field is said to have a broken definition')
  console.log('PASS definitionunread: a project definition that does not load is said on the board and on the projects list, before anything else about the board')
}

async function missingrecords() {
  const alertsOf = tree => nodes(tree).filter(node => node.props && node.props.role === 'alert').map(textOf)
  const lost = await page({ board: board => ({ ...board, progress: { ...board.progress, percent: null, partial: true }, missing: '2-3, 5' }) }).settle()
  const said = alertsOf(lost).find(text => text.includes('missing from this board')) ?? ''
  assert.ok(said.startsWith('Records 2-3, 5 are missing from this board'), 'A board that lost records does not name them, so nothing says which records are gone: ' + JSON.stringify(alertsOf(lost)))
  assert.ok(said.includes('takes no new record') && said.includes('resolute project reset-seq ' + PATH) && said.includes('backup'), 'A board that lost records does not say that it takes no new record, or who repairs it and how: ' + said)
  const whole = await page({ board: board => ({ ...board, missing: null }) }).settle()
  assert.ok(!textOf(whole).includes('missing from this board'), 'the control failed: a whole board is said to have lost records')
  const listed = await projectsList({ listed: { projects: [{ ...CARD_ROW, board: { ...CARD_ROW.board, percent: null, partial: true, missing: '0-5' } }], unreadable: [] } }).settle()
  assert.match(textOf(listed), /Records 0-5 missing from its log, so it takes no new record/, 'The projects list shows a board that lost records only as a partial count: ' + textOf(listed).slice(0, 400))
  const plain = await projectsList({ listed: { projects: [CARD_ROW], unreadable: [] } }).settle()
  assert.ok(!textOf(plain).includes('missing from its log'), 'the control failed: a list row without the field is said to have lost records')
  console.log('PASS missingrecords: a board that lost records names them, says it takes no new record, and names the repair, on the board and on the projects list')
}

async function refusedNamed() {
  const heading = tree => { const h = nodes(tree).find(node => node.type === 'h1'); return h ? textOf(h) : null }
  const named = await page({ name: 'Lighthouse app', fail: 'project-log.jsonl cannot be read: Permission denied' }).settle()
  same(heading(named), 'Lighthouse app', 'A board the daemon refused does not name the project in its heading, as the list row does')
  assert.ok(textOf(named).includes(PATH), 'A board the daemon refused does not say the project folder')
  assert.ok(nodes(named).some(node => node.props && node.props.role === 'alert' && textOf(node).includes('Permission denied')), 'the control failed: the refusal is not shown')
  const folder = await page({ fail: 'project-log.jsonl cannot be read: Permission denied' }).settle()
  same(heading(folder), PATH.split('/').filter(part => part.length > 0).pop(), 'A refused board opened without a name is not named by its folder')
  const projects = fs.readFileSync(path.join(harness.src, 'components/Projects.tsx'), 'utf8')
  assert.match(projects, /<ProjectPage\s+path=\{path\}\s+projectId=\{opened\?\.id \?\? null\}\s+name=\{opened\?\.name \?\? ''\}/, 'The projects list does not give the project page the name its row shows')
  console.log('PASS refusedNamed: a board the daemon refused is headed by the project name the list shows, or its folder, with its path')
}

const cases = { missingrecords, heldaccept, copyrows, moveheld, moveflow, removeshare, rowsbyid, refusedNamed, definitionunread, phone, cardneedscheck, startrefused, coordinatorrole, projectcards, projectnames, createstart, lifecycle, goalform, missingfolder, partialboard, finished, absentconfirm, cardfresh, statesaid, coordinatorfile, projectsfile, workingcount, opensfirst, sessiongrant, templatefolders, safetyasks, layout, lenses, actions, reports, changed, refused, look, rules, replies, create, logtab, empty, assign, checks, drop, coordinator, hostile, options, accept, kinds, files, advanced, coordinatorStates, sessionsMoved, recheck, authors, renderer, percent, staysput, partialBrief, unknownProgress }
Promise.resolve().then(() => cases[process.argv[2]]()).catch(error => { console.error(error); process.exitCode = 1 })
