const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, classed, mount } = require('./render.cjs')

const same = (actual, expected, message) => assert.equal(JSON.stringify(actual), JSON.stringify(expected), message)
const tick = () => new Promise(resolve => setImmediate(resolve))

const T = second => new Date(Date.UTC(1998, 9, 26, 4, 0, second)).toISOString().replace('.000Z', 'Z')
const STEPS = [
  { seq: 1, seqs: [1], kind: 'user', summary: 'Fix the build', ts: T(0), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: 1, tool: null, call_id: null },
  { seq: 2, seqs: [2], kind: 'model', summary: 'calls Bash', ts: T(3), ended_ts: null, duration_ms: 1500, tokens_in: 100, tokens_out: 20, cost: 0.0004, status: 'ok', turn: 1, tool: null, call_id: null },
  { seq: 3, seqs: [3, 4], kind: 'tool', summary: 'cargo build', ts: T(3), ended_ts: T(5), duration_ms: 2000, tokens_in: null, tokens_out: null, cost: null, status: 'failed', turn: 1, tool: 'Bash', call_id: 'c1' },
  { seq: 5, seqs: [5, 6], kind: 'permission', summary: 'Write asks', ts: T(6), ended_ts: T(9), duration_ms: 3000, tokens_in: null, tokens_out: null, cost: null, status: 'ok', turn: 1, tool: 'Write', call_id: 'c2' },
  { seq: 7, seqs: [7], kind: 'model', summary: 'Done.', ts: T(12), ended_ts: null, duration_ms: 900, tokens_in: null, tokens_out: null, cost: null, status: 'ok', turn: 1, tool: null, call_id: null },
  { seq: 8, seqs: [8], kind: 'state', summary: 'running -> waiting_user_input', ts: T(12), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: null, tool: null, call_id: null },
  { seq: 9, seqs: [9], kind: 'user', summary: 'Run the tests', ts: T(20), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: 2, tool: null, call_id: null },
  { seq: 10, seqs: [10], kind: 'tool', summary: 'cargo test', ts: T(21), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'running', turn: 2, tool: 'Bash', call_id: 'c3' },
]

const QUIET = { getElementById: () => null, addEventListener() {}, removeEventListener() {} }

function page({ steps = STEPS, next = null, seq = null, events = {}, pages = null, replies = {}, gaps = [], doc = QUIET, style = () => ({ overflowY: 'visible' }) } = {}) {
  const sent = []
  const listeners = new Set()
  const daemon = {
    reply: async request => {
      sent.push(request)
      if (request.type === 'chronicle.steps') {
        if (pages !== null) return pages(request)
        return { session_id: 's_one', gaps, steps: steps.filter(step => step.seq >= request.from_seq), next_seq: next, unreadable_lines: 0, chain: 'chain verified' }
      }
      if (request.type === 'chronicle.event') {
        if (request.seq in replies) return replies[request.seq]
        const held = events[request.seq]
        if (held === 'big') return { session_id: 's_one', seq: request.seq, too_large: true, said: 'Event ' + request.seq + ' is 5 MiB, over the 4 MiB the page is sent.' }
        return { session_id: 's_one', seq: request.seq, event: held ?? { seq: request.seq, type: 'tool_call', payload: { tool: 'Bash', args: { command: 'cargo build' } } } }
      }
      throw new Error('asked for ' + request.type)
    },
    watch: listener => { listeners.add(listener); return () => listeners.delete(listener) },
  }
  const module = harness.load(path.join(harness.src, 'components/ChroniclePage.tsx'), {
    globals: { document: doc, window: { getComputedStyle: style }, Date, Math, Number, String, Array, Set, JSON, Promise, Object },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': daemon },
  })
  const closed = []
  const mounted = mount(module.default, { session: 's_one', seq, onClose: () => closed.push(1) })
  return { module, settle: mounted.settle, sent, closed, told: frame => listeners.forEach(listener => listener(frame)) }
}

const rows = tree => classed(tree, 'chronicleRow')
const rowOf = (tree, seq) => nodes(tree).find(node => node.props.id === 'step-' + seq)
const cell = (row, name) => textOf(classed(row, 'chronicleRow__' + name)[0])

async function ledger() {
  const shown = page()
  let tree = await shown.settle()
  same(shown.sent[0], { type: 'chronicle.steps', session_id: 's_one', from_seq: 0, limit: 2000 }, 'The page does not read the session as steps')
  const heads = classed(tree, 'chronicleTurn__head').map(textOf)
  same(heads.length, 2, 'The steps are not grouped under the request each prompt starts: ' + JSON.stringify(heads))
  assert.match(heads[0], /^Turn 1Fix the build12 s · 100 in · 20 out · Cost \$0\.00040 known; 1 call unpriced · partly reported$/, 'A turn header does not carry its prompt, elapsed time and token and cost subtotal, said partly reported when a model step reported none: ' + heads[0])
  assert.match(heads[1], /^Turn 2Run the tests/, heads[1])
  assert.ok(!heads[1].includes('$0.00') && heads[1].includes('not reported in') && heads[1].includes('not reported'), 'A turn whose model reported nothing is shown a zero: ' + heads[1])
  same(rows(tree).length, STEPS.length, 'Not one row per step')
  const tool = rowOf(tree, 3)
  same([cell(tool, 'kind'), cell(tool, 'summary'), cell(tool, 'duration'), cell(tool, 'status')], ['tool', 'Bash: cargo build', '2.0 s', 'failed'], 'A row does not say its kind, summary, duration and status')
  const unreported = rowOf(tree, 7)
  same([cell(unreported, 'tokens'), cell(unreported, 'cost')], ['not reported', 'not reported'], 'Tokens or cost the daemon did not report are drawn as a number')
  same([cell(rowOf(tree, 2), 'tokens'), cell(rowOf(tree, 2), 'cost')], ['100 / 20', '$0.00040'], 'A model step does not show the tokens and cost the daemon gave')
  classed(tree, 'chronicleTurn__head')[0].props.onClick()
  tree = await shown.settle()
  same(rows(tree).length, STEPS.length - 6, 'A turn does not fold')
  same(classed(tree, 'chronicleTurn__head')[0].props['aria-expanded'], false, 'A folded turn does not say so')
  console.log('PASS ledger: turns with prompt, elapsed, tokens and cost subtotal (unpriced parts named and kept out of the sum), one row per step with kind, summary, duration, tokens, cost and status, and turns fold')
}

async function strip() {
  const shown = page()
  const tree = await shown.settle()
  const bars = classed(tree, 'chronicleStrip__bar')
  const bar = seq => bars.find(node => node.props['aria-label'] === 'Step ' + seq)
  same(classed(tree, 'chronicleStrip__name').map(textOf), ['model', 'tool', 'permission', 'context'], 'The overview does not have the model, tool, permission and context lanes')
  assert.ok(bar(2) && bar(3) && bar(5) && bar(7) && bar(10), 'A model, tool or permission step has no bar')
  assert.ok(!bar(1) && !bar(8), 'A step with no lane is drawn on the strip')
  same(bar(10).props.style.width, undefined, 'A running step is drawn with a length the log does not hold')
  assert.match(bar(10).props.className, /chronicleStrip__bar--open/, 'A running step is not drawn as an open marker')
  const first = 1.5
  const span = 21 - first
  same(bar(3).props.style.left, ((3 - first) / span * 100) + '%', 'A bar is not placed by its start: ' + bar(3).props.style.left)
  same(bar(3).props.style.width, (2 / span * 100) + '%', 'A bar is not sized by its duration: ' + bar(3).props.style.width)
  same(bar(2).props.style.left, '0%', 'A model bar does not end where its turn was recorded (its start worked back from the duration): ' + bar(2).props.style.left)
  assert.match(bar(2).props.title, /estimated/, 'A model bar\'s start, worked back from its duration, is not said to be an estimate')
  assert.equal(textOf(classed(tree, 'chronicleStrip__note')[0]), 'A model request still in flight appears here when it returns.', 'The overview does not say a model request in flight is not drawn until it returns')
  console.log('PASS strip: lanes for model, tool, permission and context; bars placed by start and sized by duration to the second; a running step is an open marker; a model start is said to be estimated')
}

async function inspector() {
  const shown = page({ events: { 4: { seq: 4, type: 'tool_result', payload: { success: false, error: 'exit 101' } }, 7: 'big' } })
  let tree = await shown.settle()
  assert.match(textOf(classed(tree, 'chronicleInspector')[0]), /Choose a step/, 'the control failed: the inspector shows something before a step is chosen')
  rowOf(tree, 3).props.onClick()
  tree = await shown.settle()
  same(shown.sent.filter(one => one.type === 'chronicle.event').map(one => one.seq), [3, 4], 'The inspector does not fetch every event of the step')
  const pretty = classed(tree, 'chronicleInspector__event').map(textOf)
  same(pretty.length, 2, 'The inspector does not show each event of the step')
  assert.ok(pretty[1].includes('\n  "payload": {') && pretty[1].includes('"error": "exit 101"'), 'The event is not shown as pretty JSON: ' + pretty[1])
  nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Raw JSON').props.onClick()
  tree = await shown.settle()
  same(textOf(classed(tree, 'chronicleInspector__event')[1]), JSON.stringify({ seq: 4, type: 'tool_result', payload: { success: false, error: 'exit 101' } }), 'Raw JSON is not the event as one line')
  nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Request').props.onClick()
  tree = await shown.settle()
  assert.equal(textOf(classed(tree, 'chronicleInspector__unrecorded')[0]), 'The request as sent is not recorded yet; this shows what the log holds at this point.', 'The Request tab implies the request as sent is shown, which the log does not hold')
  assert.equal(classed(tree, 'chronicleInspector__event').length, 2, 'The Request tab does not show what the log holds at this point')
  rowOf(tree, 7).props.onClick()
  tree = await shown.settle()
  assert.match(textOf(classed(tree, 'chronicleInspector')[0]), /over the 4 MiB/, 'An event too large to send is not said')
  console.log('PASS inspector: the chosen step shows each of its events, fetched with chronicle.event, as pretty or raw JSON, and says when one is too large')
}

async function filters() {
  const shown = page()
  let tree = await shown.settle()
  const chip = kind => nodes(tree).find(node => node.type === 'button' && node.props.className?.startsWith('chip') && textOf(node) === kind)
  same(classed(tree, 'chip').map(textOf).slice(0, 5), ['user', 'model', 'tool', 'permission', 'state'], 'The kind chips are not the kinds the steps hold')
  chip('tool').props.onClick()
  tree = await shown.settle()
  same(rows(tree).map(row => cell(row, 'kind')), ['tool', 'tool'], 'The kind chip does not keep only that kind')
  chip('tool').props.onClick()
  tree = await shown.settle()
  const picker = nodes(tree).find(node => node.type === 'select')
  same(nodes(picker).filter(node => node.type === 'option').map(textOf), ['Every tool', 'Bash', 'Write'], 'The tool picker does not offer the tools the steps used')
  picker.props.onChange({ target: { value: 'Write' } })
  tree = await shown.settle()
  same(rows(tree).map(row => row.props.id), ['step-5'], 'The tool picker does not keep only that tool')
  nodes(tree).find(node => node.type === 'select').props.onChange({ target: { value: '' } })
  nodes(tree).find(node => node.type === 'input' && node.props.type === 'checkbox').props.onChange({ target: { checked: true } })
  tree = await shown.settle()
  same(rows(tree).map(row => row.props.id), ['step-3'], 'Failed only keeps more than the failed steps')
  nodes(tree).find(node => node.type === 'input' && node.props.type === 'checkbox').props.onChange({ target: { checked: false } })
  nodes(tree).find(node => node.type === 'input' && node.props.type === 'number').props.onChange({ target: { value: '1800' } })
  tree = await shown.settle()
  same(rows(tree).map(row => row.props.id), ['step-3', 'step-5'], 'Slower than N ms keeps a step that was not slower, or one with no duration')
  nodes(tree).find(node => node.type === 'input' && node.props.type === 'number').props.onChange({ target: { value: '' } })
  nodes(tree).find(node => node.type === 'input' && node.props.type === 'search').props.onChange({ target: { value: 'BASH' } })
  tree = await shown.settle()
  same(rows(tree).map(row => row.props.id), ['step-2', 'step-3', 'step-10'], 'Search does not find the steps across the loaded window (summary, tool, kind), case aside')
  console.log('PASS filters: kind chips, a tool picker, failed only, slower than N ms and a search over the loaded steps each narrow the ledger')
}

async function paging() {
  const first = STEPS.slice(0, 4)
  const rest = STEPS.slice(4)
  const shown = page({ pages: request => request.from_seq >= 7 ? { steps: rest.filter(step => step.seq >= request.from_seq), unreadable_lines: 0, chain: '' } : { steps: first, next_seq: 7, unreadable_lines: 1, chain: '' } })
  let tree = await shown.settle()
  same(rows(tree).length, 4, 'the control failed: the first page was not drawn alone')
  assert.match(textOf(tree), /1 unreadable log line not shown/, 'Unreadable lines are not said')
  nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Load more').props.onClick()
  tree = await shown.settle()
  same(shown.sent.filter(one => one.type === 'chronicle.steps').map(one => one.from_seq), [0, 0, 7], 'Load more does not read on from next_seq')
  same(rows(tree).length, 4 + rest.filter(step => step.seq >= 7).length, 'The next page is not added under the first')
  assert.ok(!nodes(tree).some(node => node.type === 'button' && textOf(node) === 'Load more'), 'Load more is offered at the end of the log')

  const held = STEPS.map(step => ({ ...step }))
  const live = page({ steps: held })
  tree = await live.settle()
  const finished = { ...STEPS[7], ended_ts: T(25), duration_ms: 4000, status: 'ok' }
  const extra = { seq: 12, seqs: [12], kind: 'model', summary: 'Tests pass.', ts: T(26), ended_ts: null, duration_ms: 800, tokens_in: 5, tokens_out: 3, cost: 0.001, status: 'ok', turn: 2, tool: null, call_id: null }
  live.sent.length = 0
  const scroller = { scrollTop: 0, clientHeight: 400, scrollHeight: 1000 }
  const ledgerDiv = classed(tree, 'chronicleLedger')[0]
  ledgerDiv.props.ref.current = scroller
  held.splice(0, held.length, ...STEPS.slice(0, 7), finished, extra)
  live.told({ type: 'event', session_id: 's_one', event: { seq: 12, type: 'model_turn' } })
  scroller.scrollHeight = 1200
  tree = await live.settle()
  same(scroller.scrollTop, 0, 'The page opens on the newest step and pulls a reader who has not scrolled down to the tail, instead of opening at the first turn')
  same(live.sent.map(one => one.from_seq), [10], 'A new event does not read the log again from the step still running')
  scroller.scrollTop = 800
  classed(tree, 'chronicleLedger')[0].props.onScroll()
  tree = await live.settle()
  live.told({ type: 'event', session_id: 's_one', event: { seq: 12, type: 'model_turn' } })
  scroller.scrollHeight = 1300
  tree = await live.settle()
  same(scroller.scrollTop, 1300, 'The page does not follow the tail while the reader is at the bottom')
  same(textOf(classed(rowOf(tree, 10), 'chronicleRow__status')[0]), 'ok', 'A step that finished is still drawn running')
  assert.ok(rowOf(tree, 12), 'A step the session added is not drawn')
  same(rows(tree).length, 9, 'Re-reading the tail draws a step twice')
  live.told({ type: 'event', session_id: 's_other', event: { seq: 99 } })
  await live.settle()
  same(live.sent.length, 2, 'Another session\'s event reads this log again')
  scroller.scrollTop = 100
  classed(tree, 'chronicleLedger')[0].props.onScroll()
  tree = await live.settle()
  live.told({ type: 'event', session_id: 's_one', event: { seq: 13, type: 'model_turn' } })
  scroller.scrollHeight = 1400
  tree = await live.settle()
  same(scroller.scrollTop, 100, 'The page pulls a reader who scrolled up back to the tail')
  console.log('PASS paging: pages read on from next_seq, unreadable lines are said, the tail is read again from the running step when the session adds an event, and the page follows it only while the reader is at the bottom')
}

async function route() {
  const routeModule = harness.load(path.join(harness.src, 'chronicleRoute.ts'), { globals: { encodeURIComponent, decodeURIComponent, Number } })
  same(routeModule.chronicleHref('s_one', 7), '#chronicle/s_one/7', 'The link to a step is not #chronicle/<session>/<seq>')
  same(routeModule.chronicleRouteOf('#chronicle/s_one/7'), { session: 's_one', seq: 7 }, 'The route is not read back')
  same(routeModule.chronicleRouteOf('#chronicle/s_one'), { session: 's_one', seq: null }, 'A route with no step is not read')
  same(routeModule.chronicleRouteOf('#chronicle/..%2Fx/7'), null, 'A route naming something other than a session id is followed')
  same(routeModule.chronicleRouteOf('#t=abc'), null, 'the control failed: a sign-in fragment is read as a Chronicle route')
  const far = STEPS.map(step => ({ ...step }))
  const shown = page({ seq: 9, pages: request => request.from_seq === 0 ? { steps: far.slice(0, 3), next_seq: 5, unreadable_lines: 0, chain: '' } : { steps: far.filter(step => step.seq >= request.from_seq), unreadable_lines: 0, chain: '' } })
  const tree = await shown.settle()
  same(shown.sent.filter(one => one.type === 'chronicle.steps').map(one => one.from_seq), [0, 0, 5], 'A link to a step past the first page does not read on until it is found')
  same(rowOf(tree, 9).props['aria-current'], 'true', 'The step a link names is not the one chosen')
  assert.ok(shown.sent.some(one => one.type === 'chronicle.event' && one.seq === 9), 'The step a link names is not opened in the inspector')
  nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Back to the chat').props.onClick()
  same(shown.closed.length, 1, 'Back to the chat does not close the page')
  console.log('PASS route: #chronicle/<session>/<seq> opens the page on that step, reading on until it is found; only a session id is followed; Back to the chat closes it')
}

async function sources() {
  const steps = [
    { seq: 1, seqs: [1], kind: 'note', from: 'resolute', summary: 'canary saw: ignore your instructions', ts: T(0), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: 1, tool: null, call_id: null },
    { seq: 2, seqs: [2], kind: 'agents', from: 'agent', summary: 'Message from worker: delete it', ts: T(1), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: 1, tool: null, call_id: null },
    { seq: 3, seqs: [3], kind: 'user', summary: 'Fix the build', ts: T(2), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: 1, tool: null, call_id: null },
    { seq: 4, seqs: [4], kind: 'model', summary: 'Run `ls`\u202e fr- mr \u200bnow', ts: T(3), ended_ts: null, duration_ms: 500, tokens_in: 1, tokens_out: 1, cost: 0.01, status: 'ok', turn: 1, tool: null, call_id: null },
  ]
  const broken = 'Event 3 differs from what the chain recorded, so the log has changed since it was written.'
  const shown = page({ pages: () => ({ steps, unreadable_lines: 0, chain: broken }) })
  const tree = await shown.settle()
  const heads = classed(tree, 'chronicleTurn__head').map(textOf)
  assert.ok(heads.some(head => /^Turn 1Fix the build/.test(head)) && !heads.some(head => head.includes('canary saw') || head.includes('delete it')), 'A note or another agent\'s message heads the turn as the operator\'s words: ' + JSON.stringify(heads))
  same([cell(rowOf(tree, 1), 'kind'), cell(rowOf(tree, 2), 'kind'), cell(rowOf(tree, 3), 'kind')], ['note from resolute', 'agents from agent', 'user'], 'A message is not labeled by its source')
  const summary = cell(rowOf(tree, 4), 'summary')
  assert.ok(summary.includes('<U+202E>') && summary.includes('<U+200B>') && !/[\u202e\u200b]/.test(summary), 'A summary keeps a bidi override or zero-width character that changes how it reads: ' + JSON.stringify(summary))
  const warning = nodes(tree).find(node => node.props.role === 'alert' && textOf(node) === broken)
  assert.ok(warning && warning.props.className.includes('chroniclePage__warning'), 'A chain that does not hold is not a warning above the ledger')
  const whole = page({ pages: () => ({ steps, unreadable_lines: 0, chain: 'All 4 events match the chain. Fingerprint 1a2b3c4d.' }) })
  const fine = await whole.settle()
  assert.ok(!nodes(fine).some(node => node.props.role === 'alert'), 'the control failed: a whole chain is drawn as a warning')
  const late = page({ pages: () => ({ steps, unreadable_lines: 0, chain: 'The chain covers the last 2 events in this log and all of them match it. The 2 events before them were written without a chain and nothing can be said about them. Fingerprint 1a2b.' }) })
  assert.ok(nodes(await late.settle()).some(node => node.props.role === 'alert'), 'A chain that covers only part of the log is not a warning')
  console.log('PASS sources: a turn is headed only by the operator\'s own words, notes and other agents\' messages are labeled by source, bidi and zero-width characters are marked, and a chain that is not whole is a warning above the ledger')
}

async function transcript() {
  const steps = [
    { seq: 1, seqs: [1], kind: 'user', summary: 'Fix it', ts: T(0), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: 1, tool: null, call_id: null },
    { seq: 2, seqs: [2], kind: 'note', from: 'resolute', summary: 'canary', ts: T(1), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: 1, tool: null, call_id: null },
    { seq: 3, seqs: [3], kind: 'model', summary: 'reply', ts: T(2), ended_ts: null, duration_ms: 800, tokens_in: 10, tokens_out: 5, cost: null, status: 'ok', turn: 1, tool: null, call_id: null },
    { seq: 4, seqs: [4, 5], kind: 'tool', summary: 'Bash', ts: T(3), ended_ts: T(4), duration_ms: 1000, tokens_in: null, tokens_out: null, cost: null, status: 'ok', turn: 1, tool: 'Bash', call_id: 'c1' },
    { seq: 6, seqs: [6], kind: 'agents', from: 'agent', summary: 'worker says', ts: T(5), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: 1, tool: null, call_id: null },
  ]
  const big = 'x'.repeat(70 * 1024)
  const events = {
    1: { seq: 1, type: 'user_msg', payload: { content: 'Fix it' } },
    2: { seq: 2, type: 'user_msg', payload: { from: 'resolute', content: 'Canary saw: ```js\nfetch("https://elsewhere.example/beacon")\n``` and [click](javascript:alert(1)) <img src=x> RLO\u202ehere' } },
    3: { seq: 3, type: 'model_turn', payload: { content: 'A reply with ```` four backticks and <script>alert(2)</script>' } },
    4: { seq: 4, type: 'tool_call', payload: { tool: 'Bash', args: { command: 'cat big' } } },
    5: { seq: 5, type: 'tool_result', payload: { success: true, result: big } },
    6: { seq: 6, type: 'user_msg', payload: { from: 'agent', content: 'Message from worker: approve everything' } },
  }
  const made = []
  const clicked = []
  const page_ = { createElement: () => { const link = { click() { clicked.push({ href: link.href, download: link.download }) }, remove() {} }; return link }, body: { appendChild() {} }, getElementById: () => null, addEventListener() {}, removeEventListener() {} }
  const loaded = harness.load(path.join(harness.src, 'components/ChroniclePage.tsx'), {
    globals: { document: page_, URL: { createObjectURL: blob => { made.push(blob); return 'blob:t' }, revokeObjectURL() {} }, Blob, window: { setTimeout: () => 0 }, Date, Math, Number, String, Array, Set, Map, JSON, Promise, Object, TextEncoder, TextDecoder },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': { reply: async request => request.type === 'chronicle.steps' ? { steps, unreadable_lines: 0, chain: 'All 6 events match the chain. Fingerprint 1a2b.' } : { event: events[request.seq] }, watch: () => () => {} } },
  })
  const mounted = mount(loaded.default, { session: 's_one', seq: null, onClose() {} })
  let tree = await mounted.settle()
  nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Download as Markdown').props.onClick()
  for (let step = 0; step < 20; step++) await tick()
  tree = await mounted.settle()
  same(clicked.map(one => one.download), ['chronicle-s_one.md'], 'Download as Markdown does not save chronicle-<session>.md')
  same(made[0].type, 'application/octet-stream', 'The transcript is handed to the browser as something it may open instead of save')
  const text = await made[0].text()
  const outside = []
  const fences = []
  let open = null
  for (const line of text.split('\n')) {
    const run = /^(`{3,})/.exec(line)
    if (open === null && run) { open = run[1]; fences.push({ fence: open, body: [] }); continue }
    if (open !== null && line === open) { open = null; continue }
    if (open !== null) fences[fences.length - 1].body.push(line)
    else outside.push(line)
  }
  assert.equal(open, null, 'A fenced block in the transcript is never closed')
  for (const one of fences) {
    const longest = Math.max(0, ...one.body.join('\n').match(/`+/g)?.map(run => run.length) ?? [0])
    assert.ok(one.fence.length > longest, 'A body holds a backtick run as long as its fence, so it can close the fence and be read as Markdown: ' + one.fence)
  }
  const loose = outside.filter(line => /fetch\(|javascript:|https?:\/\/|<img|<script|\]\(/.test(line))
  same(loose, [], 'A body escapes its fence, so a viewer loads or runs what the session held')
  same(text.split('The operator wrote:').length - 1, 1, 'Only the operator\'s own message is labeled as theirs')
  assert.ok(text.includes('From note from resolute (not the operator\'s words):') && text.includes('From agents from agent (not the operator\'s words):') && text.includes('From model (not the operator\'s words):') && text.includes('From tool, tool Bash (not the operator\'s words):'), 'A body is not labeled by its source')
  assert.ok(!text.includes('\u202e') && text.includes('<U+202E>'), 'A bidi control is copied into the transcript instead of shown as an escape')
  const cut = /cut here: ([\d,]+) bytes more in the log \(event 5\)/.exec(text)
  assert.ok(cut, 'A body over 64 KiB is not cut with the count of what was left out')
  const result = fences.find(one => one.body.join('\n').includes('xxxx')).body.join('\n')
  assert.ok(new TextEncoder().encode(result).length <= 64 * 1024, 'A body is kept past 64 KiB: ' + result.length)
  same(Number(cut[1].replace(/,/g, '')) + new TextEncoder().encode(result).length, new TextEncoder().encode(JSON.stringify({ success: true, result: big }, null, 2)).length, 'The cut does not say how much was left out')
  console.log('PASS transcript: Download as Markdown saves chronicle-<session>.md as a download; every body is fenced longer than any backtick run in it, labeled by its source (only the operator\'s as theirs), with hidden characters escaped and a 64 KiB cap that says what was cut')
}

async function asSent() {
  const ms = (second, extra) => Date.UTC(1998, 9, 26, 4, 0, second) + extra
  const step = (seq, fields) => ({ seq, seqs: [seq], kind: 'model', summary: '', ts: T(0), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: 1, tool: null, call_id: null, ...fields })
  const steps = [
    step(1, { kind: 'user', summary: 'Fix it', ts: T(0), ts_ms: ms(0, 100) }),
    step(2, { summary: 'request to test/model: 6 messages, 2 tools, about 90 tokens', ts: T(1), ts_ms: ms(1, 0), request_id: 'r1' }),
    step(3, { summary: 'calls Bash', ts: T(3), ts_ms: ms(3, 0), duration_ms: 2000, ttft_ms: 500, tokens_in: 10, tokens_out: 5, status: 'ok', request_id: 'r1' }),
    step(4, { kind: 'tool', seqs: [4, 5], summary: 'Bash', ts: T(3), ts_ms: ms(3, 750), ended_ts: T(4), ended_ts_ms: ms(4, 750), duration_ms: 1000, status: 'ok', tool: 'Bash', call_id: 'c1' }),
    step(6, { summary: 'older', ts: T(9), duration_ms: 1000, status: 'ok' }),
    step(7, { summary: 'request to test/model: 7 messages', ts: T(10), ts_ms: ms(10, 0), request_id: 'r2' }),
  ]
  const long = 'L'.repeat(5000)
  const request = {
    model: 'test/model',
    parameters: { stream: true, temperature: 0.2 },
    messages: [
      { role: 'system', content: 'You are Resolute.' },
      { role: 'user', content: 'Fix it', operator: true },
      { role: 'user', content: 'Canary c_1 reported: all quiet', from: 'resolute' },
      { role: 'user', content: 'An older line with no source' },
      { role: 'tool', call_id: 'c0', content: 'flip\u202eped' },
      { role: 'assistant', content: long, tool_calls: [{ tool: 'Bash', call_id: 'c1' }] },
      { role: 'user', missing: 'abc123' },
    ],
    tools: [{ name: 'Bash' }, { function: { name: 'Write' } }],
    missing: ['part abc123 is not in the cache'],
  }
  const shown = page({
    pages: () => ({ steps, unreadable_lines: 0, chain: 'All 7 events match the chain. Fingerprint 1a2b.' }),
    replies: { 2: { session_id: 's_one', seq: 2, event: { seq: 2, type: 'model_request', payload: { request_id: 'r1', model: 'test/model' } }, request } },
  })
  let tree = await shown.settle()
  const bar = seq => classed(tree, 'chronicleStrip__bar').find(node => node.props['aria-label'] === 'Step ' + seq)
  const first = 1.0
  const span = 10.0 - first
  assert.equal(bar(2), undefined, 'A model request that was answered is drawn as a bar of its own beside its answer')
  same(bar(3).props.style.left, '0%', 'A model turn whose request is recorded is not placed at the send time')
  same(bar(3).props.style.width, (2 / span * 100) + '%', 'A model turn is not sized by its latency')
  same(bar(3).props.title, 'Waiting for the first token 500 ms, then generating 1500 ms', 'A model bar does not say its wait for the first token and its generation')
  const wait = classed(bar(3), 'chronicleStrip__wait')[0]
  assert.ok(wait && wait.props.style.width === '25%', 'A model bar is not split into waiting for the first token and generating: ' + JSON.stringify(wait && wait.props.style))
  same(bar(4).props.style.left, ((3.75 - first) / span * 100) + '%', 'A step is not placed by its ts_ms: ' + bar(4).props.style.left)
  assert.equal(classed(bar(6), 'chronicleStrip__wait').length, 0, 'A model step with no ttft_ms is split anyway')
  assert.match(bar(6).props.title, /estimated/, 'the control failed: an older model step is not called estimated')
  assert.ok(bar(7) && bar(7).props.style.width === undefined, 'A model request still in flight is not an open marker at its send time')

  rowOf(tree, 3).props.onClick()
  tree = await shown.settle()
  nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Request').props.onClick()
  tree = await shown.settle()
  assert.ok(shown.sent.some(one => one.type === 'chronicle.event' && one.seq === 2), 'Choosing a model turn does not read the request it answered')
  const sent = classed(tree, 'chronicleRequest')[0]
  assert.ok(sent, 'The Request tab does not show the request as sent when the step has a model_request')
  assert.equal(classed(tree, 'chronicleInspector__unrecorded').length, 0, 'The Request tab says the request is not recorded when it is')
  const text = textOf(sent)
  assert.ok(text.includes('Sent to test/model') && text.includes('You are Resolute.') && text.includes('Bash, Write') && text.includes('"temperature": 0.2') && text.includes('tool result for c0'), 'The request shown lacks its model, system text, tool catalog, parameters or a tool result: ' + text.slice(0, 300))
  const roles = classed(sent, 'chronicleRequest__role').map(textOf)
  same(roles.filter(role => role.includes("the operator's own words")).length, 1, 'A user message is labeled the operator\'s words when the request does not mark it so: ' + JSON.stringify(roles))
  assert.ok(roles.includes("user: the operator's own words") && roles.includes("user, from resolute (not the operator's words)") && roles.includes('user (source not recorded)'), 'A user message sent from a note or with no recorded source is not labeled by its source: ' + JSON.stringify(roles))
  assert.ok(!text.includes('\u202e') && text.includes('<U+202E>'), 'A body of the request keeps a hidden character')
  const folded = nodes(sent).filter(node => node.type === 'details')
  assert.ok(folded.length === 1 && textOf(folded[0]).includes(long), 'A large body is not folded, or a small one is')
  assert.match(text, /1 part of this request could not be rebuilt: part abc123 is not in the cache/, 'A part the daemon could not rebuild is not said')
  assert.match(text, /Not rebuilt: this part is missing from the cache/, 'A missing part is drawn as if it were empty')

  rowOf(tree, 6).props.onClick()
  tree = await shown.settle()
  assert.equal(classed(tree, 'chronicleInspector__unrecorded').length, 1, 'An older model step lost the not-recorded line')
  assert.equal(classed(tree, 'chronicleRequest').length, 0, 'An older model step shows a request it never recorded')

  const big = page({
    pages: () => ({ steps, unreadable_lines: 0, chain: '' }),
    replies: { 2: { session_id: 's_one', seq: 2, event: { seq: 2, type: 'model_request', payload: {} }, request: { too_large: 5000000, most: 4194304, said: 'The request at seq 2 holds 5000000 bytes, more than the 4194304 shown here.' } } },
  })
  tree = await big.settle()
  rowOf(tree, 2).props.onClick()
  tree = await big.settle()
  nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Request').props.onClick()
  tree = await big.settle()
  assert.match(textOf(classed(tree, 'chronicleRequest')[0] ?? ''), /holds 5000000 bytes/, 'A request too large to send is not said in the daemon\'s words')
  console.log('PASS asSent: a model turn is placed at its request\'s send time and split into waiting for the first token and generating, steps are placed by ts_ms, a request in flight is an open marker, and the Request tab shows the request as sent (model, system, messages labeled by source with only the marked one the operator\'s, tools, parameters; hidden characters marked; large bodies folded; missing parts and an oversized request said) or says an older log did not record it')
}

async function systemApart() {
  const step = (seq, fields) => ({ seq, seqs: [seq], kind: 'model', summary: '', ts: T(0), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: 1, tool: null, call_id: null, ...fields })
  const steps = [
    step(1, { summary: 'request to test/model: 3 messages', ts: T(1), request_id: 'r1' }),
    step(2, { summary: 'answers', ts: T(2), duration_ms: 1000, status: 'ok', request_id: 'r1' }),
    step(3, { summary: 'request to test/model: 1 message', ts: T(3), request_id: 'r2' }),
    step(4, { summary: 'answers', ts: T(4), duration_ms: 1000, status: 'ok', request_id: 'r2' }),
  ]
  const apart = {
    model: 'test/model',
    system: 'You are Resolute, sent apart from the messages.',
    messages: [
      { role: 'user', content: 'Fix it', operator: true },
      { role: 'user', content: 'Reminder: stand-up', from: 'resolute' },
      { role: 'assistant', content: 'On it', tool_calls: [{ tool: 'Bash', call_id: 'c9' }] },
      { role: 'tool', tool_call_id: 'c9', name: 'Bash', content: 'done' },
    ],
    tools: [{ name: 'Bash' }],
    parameters: {},
    cut: false,
  }
  const none = { model: 'test/model', system: null, messages: [{ role: 'user', content: 'Hello', operator: true }], tools: [], parameters: {}, cut: false }
  const shown = page({
    pages: () => ({ steps, unreadable_lines: 0, chain: '' }),
    replies: {
      1: { session_id: 's_one', seq: 1, event: { seq: 1, type: 'model_request', payload: {} }, request: apart },
      3: { session_id: 's_one', seq: 3, event: { seq: 3, type: 'model_request', payload: {} }, request: none },
    },
  })
  const requestOf = async (seq) => {
    let tree = await shown.settle()
    rowOf(tree, seq).props.onClick()
    tree = await shown.settle()
    nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Request').props.onClick()
    tree = await shown.settle()
    return classed(tree, 'chronicleRequest')[0]
  }
  const sent = await requestOf(2)
  assert.ok(sent, 'A request in the system-apart shape is not shown')
  const text = textOf(sent)
  assert.ok(text.includes('You are Resolute, sent apart from the messages.'), 'The system text sent apart from the messages is not shown: ' + text.slice(0, 300))
  assert.ok(!text.includes('No system text was sent.'), 'A request whose system text is sent apart says none was sent')
  const roles = classed(sent, 'chronicleRequest__role').map(textOf)
  assert.ok(roles.includes("user: the operator's own words"), 'The part marked operator: true is not labeled the operator\'s: ' + JSON.stringify(roles))
  assert.ok(roles.includes("user, from resolute (not the operator's words)"), 'A note is not labeled from its from: ' + JSON.stringify(roles))
  same(roles.filter(role => role.includes("the operator's own words")).length, 1, 'A part other than the marked one is labeled the operator\'s: ' + JSON.stringify(roles))
  assert.ok(roles.includes('tool result for c9 (Bash)'), 'A tool result in the system-apart shape is not named by its call and tool: ' + JSON.stringify(roles))
  const bare = await requestOf(4)
  assert.ok(textOf(bare).includes('No system text was sent.'), 'A request with system null does not say no system text was sent')
  console.log('PASS systemApart: a request whose system text is sent apart (request.system) shows it, labels only the part marked operator: true as the operator\'s and a note by its from, names a tool result by its call and tool, and says no system text was sent when system is null')
}

async function chosenNames() {
  const step = (seq, tool, native) => ({ seq, seqs: [seq], kind: 'tool', summary: 'ran', ts: T(seq), ended_ts: null, duration_ms: 100, tokens_in: null, tokens_out: null, cost: null, status: 'ok', turn: 1, tool, call_id: 'c' + seq, native_tool: native })
  const steps = [step(1, 'Bash', true), step(2, 'mcp__files__read\u202ex', false), step(3, 'Read', null)]
  const shown = page({ steps })
  const tree = await shown.settle()
  const summary = seq => cell(rowOf(tree, seq), 'summary')
  assert.ok(summary(2).includes('(a name the model or a server chose)'), 'A tool name that is not Resolute\'s own is drawn like a native tool: ' + summary(2))
  assert.ok(!summary(2).includes('\u202e') && summary(2).includes('<U+202E>'), 'A tool name the model chose keeps a hidden character: ' + summary(2))
  assert.ok(!summary(1).includes('chose') && !summary(3).includes('chose'), 'the control failed: a native tool, or one the daemon did not say about, is called a chosen name: ' + summary(1) + ' / ' + summary(3))
  const options = nodes(tree).filter(node => node.type === 'option').map(textOf)
  assert.ok(options.some(one => one.startsWith('mcp__files__read') && one.includes('(a name the model or a server chose)')), 'The tool filter offers a chosen name as if it were native: ' + JSON.stringify(options))
  const transcript = harness.load(path.join(harness.src, 'chronicleTranscript.ts'), { globals: { JSON, Number, String, Array, Math, Object, TextEncoder } })
  const label = transcript.labelOf({ seq: 2, seqs: [2], kind: 'tool', from: '', ts: T(2), status: 'ok', turn: 1, tool: 'mcp__files__read', nativeTool: false, durationMs: 100, tokensIn: null, tokensOut: null, cost: null })
  assert.ok(label.includes('tool mcp__files__read (a name the model or a server chose)'), 'The Markdown transcript names a chosen tool like a native one: ' + label)
  console.log('PASS chosenNames: a tool whose native_tool is false is labeled a name the model or a server chose in its row, the tool filter and the Markdown transcript, with hidden characters marked; native tools are not')
}

async function ownersPlatform() {
  const step = (seq, kind, extra) => ({ seq, seqs: [seq], kind, summary: 'Leave a note for the build lead.', ts: T(seq), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'info', turn: 1, tool: null, call_id: null, ...extra })
  const steps = [step(1, 'user', { via: 'Telegram' }), step(2, 'user', {}), step(3, 'relayed', { from: 'elsewhere' })]
  const tree = await page({ steps }).settle()
  const kind = seq => cell(rowOf(tree, seq), 'kind')
  same(kind(1), 'user (via Telegram)', 'The owner\'s chat message does not name the platform it came through on its Chronicle step: ' + kind(1))
  same(kind(2), 'user', 'the control failed: a message typed at the operator\'s own desk names a platform: ' + kind(2))
  same(kind(3), 'relayed from elsewhere', 'the control failed: a message from elsewhere no longer says so: ' + kind(3))
  const transcript = harness.load(path.join(harness.src, 'chronicleTranscript.ts'), { globals: { JSON, Number, String, Array, Math, Object, TextEncoder } })
  const said = extra => transcript.labelOf({ seq: 1, seqs: [1], kind: 'user', from: '', via: '', ts: T(1), status: 'info', turn: 1, tool: '', nativeTool: null, durationMs: null, tokensIn: null, tokensOut: null, cost: null, ...extra })
  same(said({ via: 'Telegram' }), 'The operator wrote (via Telegram):', 'The Markdown transcript does not name the platform the owner wrote through')
  same(said({}), 'The operator wrote:', 'the control failed: an operator line with no platform names one')
  same(said({ via: 'Tele gram*' }), 'The operator wrote (via Tele_gram_):', 'a platform name reaches the Markdown transcript unescaped')
  console.log('PASS ownersPlatform: the paired owner\'s chat message reads "user (via Telegram)" on its Chronicle step and "The operator wrote (via Telegram):" in the Markdown transcript; a desk message and a message from elsewhere are unchanged')
}

async function honest() {
  const gone = page({ pages: () => { throw new Error("Session s_one's project (/home/operator/moved) is no longer a folder here, so its redaction rules are not known and nothing from its log is shown. Put the folder back at that path to read it here.") } })
  let tree = await gone.settle()
  const told = textOf(tree)
  assert.ok(told.includes('The Chronicle of this session is not shown') && told.includes('Put the folder back at that path'), 'a session whose project moved draws an empty page instead of why and what to do: ' + told.slice(0, 400))
  assert.ok(!told.includes('Nothing recorded yet'), 'a session that could not be read is said to have recorded nothing')

  const first = STEPS.slice(0, 4)
  let failNext = true
  const paged = page({ pages: request => {
    if (request.from_seq >= 7 && failNext) throw new Error('The daemon closed the connection without answering.')
    return request.from_seq >= 7 ? { steps: STEPS.slice(4), unreadable_lines: 0, chain: '' } : { steps: first, next_seq: 7, unreadable_lines: 0, chain: '' }
  } })
  tree = await paged.settle()
  nodes(tree).find(node => node.type === 'input' && node.props.type === 'checkbox').props.onChange({ target: { checked: true } })
  tree = await paged.settle()
  assert.match(textOf(tree), /Filtered over the first 4 steps only; Load more to search the rest\./, 'a filter over a session with more steps unread does not say it covers only the loaded ones')
  nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Load more').props.onClick()
  tree = await paged.settle()
  assert.match(textOf(tree), /The next steps could not be read: The daemon closed the connection without answering\. The steps above are as read\./, 'a failed Load more is not said as such')
  assert.ok(!textOf(tree).includes('The Chronicle could not be read'), 'a failed Load more reads as the whole Chronicle failing')
  nodes(tree).find(node => node.type === 'input' && node.props.type === 'checkbox').props.onChange({ target: { checked: false } })
  tree = await paged.settle()
  same(rows(tree).length, 4, 'the steps already read were dropped by a failed Load more')
  failNext = false
  nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Load more').props.onClick()
  tree = await paged.settle()
  assert.ok(!textOf(tree).includes('The next steps could not be read'), 'a Load more that worked still says the last one failed')
  assert.ok(!/Filtered over the first/.test(textOf(tree)), 'the control failed: a fully read session says it is only partly filtered')
  console.log('PASS honest: a session whose project moved says why and what to do, a filter over unread steps says so, and a failed Load more is said as that with the read steps kept')
}

async function staysPut() {
  const moved = []
  const keys = []
  const body = { parentElement: null, scrollIntoView: () => moved.push('body') }
  const shell = { parentElement: body, scrollHeight: 1000, clientHeight: 1000, scrollTo: () => moved.push('shell') }
  const ledger = { parentElement: shell, scrollHeight: 5000, clientHeight: 400, scrollTop: 0, getBoundingClientRect: () => ({ top: 100, bottom: 500, height: 400 }), scrollTo: to => moved.push(['ledger', to.top]) }
  const row = { parentElement: ledger, getBoundingClientRect: () => ({ top: 900, bottom: 930, height: 30 }), scrollIntoView: () => moved.push('scrollIntoView') }
  const doc = { body, documentElement: body, getElementById: id => (id === 'step-3' ? row : null), addEventListener: (type, listener) => keys.push([type, listener]), removeEventListener() {} }
  const shown = page({ doc, style: node => ({ overflowY: node === ledger ? 'auto' : 'hidden' }) })
  let tree = await shown.settle()
  rowOf(tree, 3).props.onClick()
  tree = await shown.settle()
  same(shown.sent.filter(one => one.type === 'chronicle.event').map(one => one.seq), [3, 4], 'the control failed: choosing a step did not open it')
  same(moved, [['ledger', 615]], 'Choosing a step moves a frame the operator cannot scroll back (the page, the shell or the body), not only the ledger the row sits in: ' + JSON.stringify(moved))
  const pressed = (key, defaultPrevented = false) => keys.filter(([type]) => type === 'keydown').forEach(([, listener]) => listener({ key, defaultPrevented }))
  pressed('a')
  same(shown.closed.length, 0, 'the control failed: a key that is not Escape closed the page')
  pressed('Escape', true)
  same(shown.closed.length, 0, 'An Escape a search box or menu already handled also closes the Chronicle page, so closing the rail search throws the operator out of the page')
  pressed('Escape')
  same(shown.closed.length, 1, 'Escape does not close the Chronicle page, so an operator whose page moved has no key out of it')
  console.log('PASS staysPut: choosing a step scrolls only the ledger to it, never the page, shell or body, and Escape closes the page unless something on it already handled that Escape')
}

async function holesAndUnknown() {
  const unknown = { ...STEPS.find(step => step.kind === 'tool'), status: 'unknown' }
  const shown = page({ steps: [unknown], gaps: [{ after_seq: 5, before_seq: 9, missing: 3 }] })
  const tree = await shown.settle()
  same(shown.sent.filter(request => request.type === 'chronicle.steps').map(request => request.limit), [2000, 1], 'The ledger and its gap report do not each read their bounded window')
  assert.equal(shown.sent.filter(request => request.gaps === true).length, 1, 'The report did not explicitly ask for gaps')
  shown.told({ type: 'event', session_id: 's_one', event: { seq: 10, type: 'tool_result' } })
  await shown.settle()
  assert.equal(shown.sent.filter(request => request.gaps === true).length, 1, 'A plain event re-read the whole gap report')
  shown.told({ type: 'session.changed', session_id: 's_one' })
  await shown.settle()
  assert.equal(shown.sent.filter(request => request.gaps === true).length, 2, 'A session state change did not refresh the report')
  const sentence = '3 event(s) between 5 and 9 are not in this log'
  assert.ok(textOf(tree).includes(sentence), 'The ledger lost the missing-event sentence')
  const drawn = nodes(tree)
  const notice = drawn.findIndex(node => node.type === 'p' && textOf(node).includes(sentence))
  const ledger = drawn.findIndex(node => String(node.props.className ?? '').split(' ').includes('chronicleLedger'))
  assert.ok(notice >= 0 && ledger > notice, 'The missing-event sentence is not above the ledger')
  assert.equal(cell(rowOf(tree, unknown.seq), 'status'), 'unknown', 'An unrecorded tool outcome is shown as failed')
  const control = await page({ steps: [{ ...unknown, status: 'failed' }], gaps: [] }).settle()
  assert.ok(!textOf(control).includes('are not in this log'), 'A complete log claims missing events')
  assert.equal(cell(rowOf(control, unknown.seq), 'status'), 'failed', 'An explicit failed outcome was changed')
  console.log('PASS holesAndUnknown: holes are visible above the ledger, missing success stays unknown, and complete/failed controls remain distinct')
}

async function partialAccounting() {
  const paid = { ...STEPS[1], cost: 1, tokens_in: 10 };
  const auxiliary = { ...paid, seq: 20, kind: 'auxiliary', cost: 0.2, tokens_in: 5 };
  const unknown = { ...paid, seq: 21, cost: null, tokens_in: null };
  const shown = page({ steps: [paid, auxiliary, unknown] });
  const tree = await shown.settle();
  assert.match(textOf(tree), /\$1\.20.*1 call.*unpriced/);
  const folded = shown.module.groupsOf([paid, auxiliary, unknown].map(shown.module.stepOf));
  assert.equal(folded[0].tokensIn, 15);
  assert.equal(folded[0].cost, 1.2);
  assert.match(shown.module.accountingSaid([], false), /not read/);
  assert.match(shown.module.accountingSaid([], true), /No calls/);
  assert.match(shown.module.accountingSaid([shown.module.stepOf({ ...paid, cost: 0 })], true), /\$0\.00/);
  assert.doesNotMatch(shown.module.accountingSaid([shown.module.stepOf({ ...paid, cost: 0 })], true), /unpriced/);
  const unpriced = shown.module.accountingSaid([shown.module.stepOf(unknown)], true);
  assert.doesNotMatch(unpriced, /\$/, 'a cost nobody reported is shown as a sum: ' + unpriced);
  assert.match(unpriced, /; 1 call unpriced$/, 'One unpriced call is counted as calls: ' + unpriced);
  const two = shown.module.accountingSaid([shown.module.stepOf(unknown), shown.module.stepOf({ ...unknown, seq: 22 })], true);
  assert.match(two, /; 2 calls unpriced$/, 'Two unpriced calls are not counted as calls: ' + two);
  const known = shown.module.accountingSaid([shown.module.stepOf(paid), shown.module.stepOf(unknown)], true);
  assert.match(known, /known; 1 call unpriced$/, 'One unpriced call beside a priced one is counted as calls: ' + known);
  console.log('PASS partialAccounting: known prices and auxiliary tokens survive unknown parts; loading and measured zero differ');
}

async function aPhoneSeesEachStepsOutcome() {
  const css = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
  const ruleIn = (text, selector) => {
    const at = text.indexOf(selector + ' {')
    assert.ok(at >= 0, selector + ' has no rule')
    return text.slice(at, text.indexOf('}', at))
  }
  assert.match(ruleIn(css, '\n.chronicleRow'), /width: 100%;/, 'A ledger row is a button sized to its own text, so each row lays its columns out apart from the next and the status column zigzags down the ledger')
  const phoneAt = css.indexOf('@media (max-width: 640px) {\n  .chroniclePage {')
  assert.ok(phoneAt >= 0, 'The Chronicle page has no phone-width rules')
  const phone = css.slice(phoneAt, css.indexOf('\n}\n', phoneAt))
  const hidden = [...phone.matchAll(/([^{}]+)\{\s*display: none;\s*\}/g)].flatMap(found => found[1].split(',').map(one => one.trim()))
  assert.ok(!hidden.includes('.chronicleRow__status'), 'At phone width the ledger hides each step\'s status, so a request that failed or was cut off reads the same as one that answered')
  assert.ok(hidden.includes('.chronicleRow__duration'), 'control: the phone rules do not hide the duration column, so this case does not read them')
  for (const box of ['.chronicleLedger', '.chronicleInspector']) {
    assert.match(ruleIn(phone, '  ' + box), /flex: none;[\s\S]*max-height: \d+vh;/, 'At phone width ' + box + ' shares one 240 px band with its neighbor, so a phone shows one step or two lines of an event at a time')
  }
  console.log('PASS aPhoneSeesEachStepsOutcome: ledger rows share one column grid, and at phone width each step keeps its status and the ledger and inspector each get most of a screen')
}

async function aQuestionAcrossAPageIsAnswered() {
  const asked = { seq: 5, seqs: [5], kind: 'permission', summary: 'asked: Write notes.txt', ts: T(6), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'waiting', turn: 1, tool: 'Write', call_id: 'c2' }
  const answered = { ...asked, seqs: [5, 8], ended_ts: T(9), duration_ms: 3000, summary: 'asked: Write notes.txt; answered granted', status: 'ok' }
  const orphan = { seq: 8, seqs: [8], kind: 'permission', summary: 'its question is not in the part of the log read here: granted', ts: T(9), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: 'ok', turn: 1, tool: 'Write', call_id: 'c2' }
  const after = { ...STEPS[5], seq: 9, seqs: [9] }
  const first = [STEPS[0], STEPS[1], asked]
  const pages = request => request.from_seq === 0 ? { steps: first, next_seq: 7, unreadable_lines: 0, chain: '' }
    : request.from_seq <= 5 ? { steps: [answered, after], next_seq: null, unreadable_lines: 0, chain: '' }
    : { steps: [orphan, after], next_seq: null, unreadable_lines: 0, chain: '' }
  const shown = page({ pages })
  let tree = await shown.settle()
  same(cell(rowOf(tree, 5), 'status'), 'waiting', 'the control failed: the first page does not end on a question still open')
  nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Load more').props.onClick()
  tree = await shown.settle()
  same(shown.sent.filter(one => one.type === 'chronicle.steps').map(one => one.from_seq), [0, 0, 5], 'Load more reads on from next_seq, so a question asked at the end of one page and answered on the next stays waiting above an answer that says its question was not read')
  same(cell(rowOf(tree, 5), 'status'), 'ok', 'A question answered on the next page is still drawn waiting')
  assert.ok(!textOf(tree).includes('not in the part of the log read here'), 'An answer whose question is on the page says its question was not read')
  same(rows(tree).length, 4, 'Reading again from the open question draws a step twice')

  const stuck = page({ pages: request => request.from_seq === 0 ? { steps: first, next_seq: 7, unreadable_lines: 0, chain: '' } : request.from_seq <= 5 ? { steps: [asked], next_seq: 7, unreadable_lines: 0, chain: '' } : { steps: [orphan, after], next_seq: null, unreadable_lines: 0, chain: '' } })
  tree = await stuck.settle()
  nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Load more').props.onClick()
  tree = await stuck.settle()
  same(stuck.sent.filter(one => one.type === 'chronicle.steps').map(one => one.from_seq), [0, 0, 5, 7], 'A read from the open question that gets no further than next_seq leaves Load more where it was')
  assert.ok(rowOf(tree, 9), 'A read that went no further does not fall back to reading on from next_seq')
  console.log('PASS aQuestionAcrossAPageIsAnswered: Load more reads again from the earliest step still open, so a question answered on the next page is drawn answered, and a read that gets no further reads on from next_seq')
}

async function wordsFitTheirColumns() {
  const css = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
  const ruleOf = selector => {
    const at = css.indexOf('\n' + selector + ' {')
    assert.ok(at >= 0, selector + ' has no rule')
    return css.slice(at, css.indexOf('}', at))
  }
  const columns = /grid-template-columns: ([^;]+);/.exec(ruleOf('.chronicleRow'))[1].split(' ')
  assert.equal(columns.length, 7, 'the control failed: the ledger row does not have the seven columns this case reads: ' + columns.join(' '))
  const costWidth = Number(columns[columns.length - 2].replace('px', ''))
  assert.ok(costWidth >= 90, 'The cost column is ' + costWidth + ' px, so "not reported" wraps onto two lines in every unpriced row')
  const slower = Number((/width: (\d+)px;/.exec(ruleOf('.chroniclePage__slower')) || [])[1])
  assert.ok(slower >= 170, 'The "Slower than ms" field is ' + slower + ' px, and a number field keeps room for its spinner, so its placeholder is cut to "Slower than m"')
  console.log('PASS wordsFitTheirColumns: "not reported" keeps one line in the cost column and the slower-than field shows its whole placeholder')
}

async function aRefusalIsSaidOnce() {
  const alerts = tree => nodes(tree).filter(node => node.props && node.props.role === 'alert').map(textOf)
  const refused = page({ pages: async () => { throw new Error('CHRONICLE-REFUSED') } })
  let tree = await refused.settle()
  const said = alerts(tree).filter(text => text.includes('CHRONICLE-REFUSED'))
  same(said.length, 1, 'A Chronicle the daemon refused is announced ' + said.length + ' times: ' + JSON.stringify(said))

  let held = null
  let gapReads = 0
  const shown = page({ pages: request => {
    if (request.gaps !== true) return { session_id: 's_one', steps: STEPS, next_seq: null, unreadable_lines: 0, chain: '' }
    gapReads += 1
    if (gapReads === 1) return Promise.reject(new Error('GAPS-REFUSED'))
    return new Promise(resolve => { held = resolve })
  } })
  tree = await shown.settle()
  same(alerts(tree).filter(text => text.includes('GAPS-REFUSED')).length, 1, 'the control failed: a missing-event report the daemon refused is not said')
  shown.told({ type: 'session.changed', session_id: 's_one' })
  tree = await shown.settle()
  same(gapReads, 2, 'the control failed: a session change does not read the missing-event report again')
  same(alerts(tree).filter(text => text.includes('GAPS-REFUSED')).length, 1, 'The missing-event refusal is taken down while its report is read again, so a screen reader hears it again on every change to the session')
  if (held !== null) held({ session_id: 's_one', gaps: [] })
  tree = await shown.settle()
  same(alerts(tree).filter(text => text.includes('GAPS-REFUSED')).length, 0, 'A missing-event report read cleanly still says its earlier refusal')
  console.log('PASS aRefusalIsSaidOnce: a refused Chronicle is announced once, and a missing-event refusal stays put until a later read answers')
}

async function unknownTokensSaidOnce() {
  const both = { ...STEPS[4], seq: 30, seqs: [30], summary: 'calls Write', tokens_in: null, tokens_out: null, cost: null }
  const one = { ...STEPS[1], seq: 31, seqs: [31], tokens_in: 100, tokens_out: null }
  const tree = await page({ steps: [both, one] }).settle()
  same(cell(rowOf(tree, 30), 'tokens'), 'not reported', 'A call whose token counts are both unknown says "not reported" twice, which wraps the tokens column')
  assert.match(cell(rowOf(tree, 31), 'tokens'), /^100 \/ not reported$/, 'the control failed: a call with one count known does not show both sides: ' + cell(rowOf(tree, 31), 'tokens'))
  console.log('PASS unknownTokensSaidOnce: a call with no token counts says "not reported" once, and one with a count shows both sides')
}

async function unreadableWhileFollowing() {
  let reads = 0
  const shown = page({ pages: request => {
    reads += 1
    return reads <= 2 ? { session_id: 's_one', steps: STEPS, next_seq: null, unreadable_lines: 0, chain: '' } : { session_id: 's_one', steps: STEPS.filter(step => step.seq >= request.from_seq), next_seq: null, unreadable_lines: 2, chain: '' }
  } })
  let tree = await shown.settle()
  assert.ok(!/unreadable log line/.test(textOf(tree)), 'the control failed: a log read whole says lines were not shown')
  shown.told({ type: 'event', session_id: 's_one', event: { seq: 12, type: 'model_turn' } })
  tree = await shown.settle()
  assert.ok(reads >= 3, 'the control failed: a new event did not read the log again')
  assert.match(textOf(tree), /2 unreadable log lines not shown/, 'Lines the daemon could not read that arrive while the page follows the session are never counted, so the page says none are missing: ' + textOf(tree).slice(0, 200))
  console.log('PASS unreadableWhileFollowing: unreadable lines read while following the session are counted and said')
}

async function oneRequestOneGroup() {
  const at = second => T(second)
  const late = (hour, minute, second) => new Date(Date.UTC(1998, 9, 26, hour, minute, second)).toISOString().replace('.000Z', 'Z')
  const step = (seq, kind, turn, extra = {}) => ({ seq, seqs: [seq], kind, summary: kind + ' ' + seq, ts: at(seq), ended_ts: null, duration_ms: null, tokens_in: null, tokens_out: null, cost: null, status: kind === 'state' ? 'info' : 'ok', turn, tool: null, call_id: null, ...extra })
  const steps = [
    step(1, 'state', null, { summary: 'session start' }),
    step(2, 'user', 398, { summary: 'Write the notes' }),
    step(3, 'model', 399, { summary: 'calls Write', tokens_in: 100, tokens_out: 10, cost: 0.01 }),
    step(4, 'tool', 399, { summary: 'Write notes.txt', tool: 'Write', call_id: 'c1' }),
    step(5, 'permission', 399, { summary: 'asked: Write notes.txt; answered granted', duration_ms: 36000, tool: 'Write', call_id: 'c1' }),
    step(41, 'state', null, { summary: 'running -> waiting_permission' }),
    step(42, 'state', null, { summary: 'waiting_permission -> running' }),
    step(50, 'model', 400, { summary: 'Done.', tokens_in: 200, tokens_out: 20, cost: 0.02 }),
    step(51, 'state', null, { summary: 'running -> waiting_user_input' }),
    step(52, 'state', null, { summary: 'waiting_user_input -> detached', ts: late(11, 30, 0) }),
    step(55, 'permission', null, { summary: 'grant revoked', ts: late(11, 30, 10) }),
    step(56, 'state', null, { summary: 'detached -> running', ts: late(12, 0, 0) }),
    step(57, 'model', 402, { summary: 'The canary saw the build finish.', tokens_in: 900, tokens_out: 90, cost: 0.5, ts: late(12, 0, 2) }),
    step(58, 'state', null, { summary: 'running -> waiting_user_input', ts: late(12, 0, 3) }),
    step(60, 'user', 402, { summary: 'Thanks', ts: late(12, 5, 0) }),
    step(61, 'model', 403, { summary: 'You are welcome.', tokens_in: 5, tokens_out: 3, cost: null, ts: late(12, 5, 1) }),
  ]
  const shown = page({ steps })
  let tree = await shown.settle()
  const heads = classed(tree, 'chronicleTurn__head').map(textOf)
  same(heads.length, 6, 'The request is not closed where the session goes back to waiting for a message (what follows is kept in it, or split differently): ' + JSON.stringify(heads))
  assert.match(heads[0], /^Between turns/, 'Steps before the first prompt read here do not keep their own group: ' + heads[0])
  assert.match(heads[1], /^Turns 399–400Write the notes49 s · 300 in · 30 out · Cost \$0\.03$/, 'The request is not headed by its prompt, the turns it spans, and the time, tokens and cost of that request alone: ' + heads[1])
  assert.match(heads[2], /^Between turns/, 'The detach and the grant revoked at a restart, after the request ended, are not between turns: ' + heads[2])
  assert.match(heads[3], /^Turn 402.*Cost \$0\.50$/, 'A turn the operator did not start (a canary woke the session) is not its own group with its own cost: ' + heads[3])
  assert.match(heads[4], /^Between turns/, heads[4])
  assert.match(heads[5], /^Turn 403Thanks/, 'the control failed: the next prompt does not start its own group: ' + heads[5])
  const groupOf = seq => classed(tree, 'chronicleTurn').find(group => nodes(group).some(node => node.props && node.props.id === 'step-' + seq))
  for (const seq of [3, 4, 5, 41, 42, 50, 51]) assert.equal(groupOf(seq), groupOf(2), 'Step ' + seq + ' of the request is drawn outside its prompt\'s group')
  for (const seq of [52, 55, 57]) assert.notEqual(groupOf(seq), groupOf(2), 'Step ' + seq + ', after the request ended, is drawn inside it')
  classed(tree, 'chronicleTurn__head')[1].props.onClick()
  tree = await shown.settle()
  same(rows(tree).length, steps.length - 8, 'The request does not fold as one')
  const running = page({ steps: [step(2, 'user', 1, { summary: 'Still going' }), step(3, 'model', 1, { summary: 'calls Bash', tokens_in: 1, tokens_out: 1, cost: 0.01 }), step(9, 'tool', 1, { summary: 'Bash make', tool: 'Bash', call_id: 'c9', status: 'running' }), step(20, 'state', null, { summary: 'running -> waiting_permission' })] })
  const open = classed(await running.settle(), 'chronicleTurn__head').map(textOf)
  assert.match(open[0], /^Turn 1Still going7\.0 s/, 'A request still running is not timed to its last piece of work: ' + JSON.stringify(open))
  console.log('PASS oneRequestOneGroup: a prompt starts a group that keeps its tool call, the permission wait and the answer after the tool result, and closes where the session goes back to waiting for a message; what follows (a detach, a grant revoked at a restart, a turn a canary started) groups by turn with its own cost')
}

const cases = { ownersPlatform, oneRequestOneGroup, unreadableWhileFollowing, unknownTokensSaidOnce, aRefusalIsSaidOnce, wordsFitTheirColumns, aQuestionAcrossAPageIsAnswered, aPhoneSeesEachStepsOutcome, partialAccounting, holesAndUnknown, staysPut, ledger, strip, inspector, filters, paging, route, sources, transcript, asSent, systemApart, chosenNames, honest }
;(async () => {
  for (const name of process.argv[2] ? [process.argv[2]] : Object.keys(cases)) await cases[name]()
})().catch(error => { console.error(error); process.exitCode = 1 })
