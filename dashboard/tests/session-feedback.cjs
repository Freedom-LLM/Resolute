const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')

async function page(events = [], attachedState = null) {
  const updates = []
  const effects = []
  const hooks = []
  let hook = 0
  let rendering = true
  let receive
  const stops = []
  const jsx = (type, props) => ({ type, props })
  const held = make => {
    const at = hook++
    if (!(at in hooks)) hooks[at] = make()
    return at
  }
  const react = {
    useState: initial => {
      const at = held(() => (typeof initial === 'function' ? initial() : initial))
      return [hooks[at], update => {
        updates.push(update)
        try { hooks[at] = typeof update === 'function' ? update(hooks[at]) : update } catch {}
      }]
    },
    useRef: current => hooks[held(() => ({ current }))], useEffect: effect => { if (rendering) effects.push(effect) }, useLayoutEffect() {},
    useCallback: value => value, useMemo: make => make(),
  }
  const daemon = harness.placeholders(path.join(harness.src, 'daemon.ts'), {
    DaemonError: Error,
    reply: async request => request.type === 'session.events' ? { events } : {},
    watch: callback => { receive = callback; return () => {} },
    call: async request => { stops.push(request); return [] },
  })
  const module = harness.load(path.join(harness.src, 'components/Canvas.tsx'), {
    level: 'admin',
    globals: { window: { setTimeout, clearTimeout, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {} } },
    imports: { react, 'react/jsx-runtime': { jsx, jsxs: jsx }, '../reachable': { useTimesReached: () => 0 }, '../submitOnce': { useSubmitOnce: () => work => work }, '../daemon': daemon, './SettingsFields': { readSettings: async () => ({}) } },
  })
  const render = () => {
    hook = 0
    return module.default({ session: 's_watch', connection: 'connected', drivable: true, refused: null, attachedState, model: 'test/model', onChooseModel() {}, injection: null, ask: null, settledElsewhere: null, onAnswering() {}, onAnswered() {}, onOpenOverlay() {} })
  }
  render()
  rendering = false
  for (const effect of effects) effect()
  for (let n = 0; n < 4; n++) await new Promise(resolve => setImmediate(resolve))
  const labeled = (node, label) => {
    if (node === null || typeof node !== 'object') return null
    if (Array.isArray(node)) {
      for (const child of node) { const found = labeled(child, label); if (found) return found }
      return null
    }
    if (node.props && node.props['aria-label'] === label) return node
    return labeled(node.props && node.props.children, label)
  }
  return {
    updates,
    stops,
    press: async label => {
      const button = labeled(render(), label)
      assert.ok(button, 'the page drew no ' + label + ' button')
      await button.props.onClick()
    },
    send: frame => receive(frame),
    turns: () => {
      let turns = []
      for (const update of updates) {
        if (typeof update !== 'function') continue
        let next
        try { next = update(turns) } catch { continue }
        if (Array.isArray(next) && next.every(turn => turn && typeof turn.role === 'string')) turns = next
      }
      return turns
    },
  }
}
const event = (seq, type, payload) => ({ seq, type, payload })
const frame = event => ({ type: 'event', session_id: 's_watch', event })
const lengthWarning = "The model's reply stopped at its output limit (`max_tokens`), so what it said may end mid-sentence and a tool call it was writing was not made. Ask it to go on, or raise `max_tokens` under `[model]`."
const filterWarning = "The provider's content filter stopped the model's reply, so what it said may be incomplete. The provider decides this, not Resolute."
const compacted = 'Context compacted: seqs 2-8 summarized to keep the session going.'
async function stopAndJoin() {
  const stopped = await page()
  stopped.send({ type: 'state', session_id: 's_watch', state: 'running' })
  stopped.send({ type: 'text.delta', session_id: 's_watch', text: 'Half an ', reset: false })
  stopped.send({ type: 'text.delta', session_id: 's_watch', text: 'answer', reset: false })
  await stopped.press('Stop')
  assert.deepEqual(stopped.stops.map(request => request.type), ['turn.stop'])
  stopped.send({ type: 'text.delta', session_id: 's_watch', text: '', reset: true })
  stopped.send({ type: 'state', session_id: 's_watch', state: 'waiting_user_input' })
  assert.equal(stopped.turns().filter(turn => turn.provisional).length, 0, 'Stop left provisional text')
  assert.equal(stopped.turns().filter(turn => turn.role === 'notice' && turn.body === 'Stopped mid-answer: Half an answer').length, 1, 'Stop dropped the words the page had shown: ' + JSON.stringify(stopped.turns()))
  stopped.send({ type: 'state', session_id: 's_watch', state: 'running' })
  stopped.send({ type: 'text.delta', session_id: 's_watch', text: 'Next answer', reset: false })
  stopped.send({ type: 'text.delta', session_id: 's_watch', text: '', reset: true })
  assert.equal(stopped.turns().filter(turn => turn.role === 'notice' && turn.body.startsWith('Stopped mid-answer: ')).length, 1, 'a rollback after an earlier Stop was kept as stopped words')
  const joined = await page([], 'running')
  joined.send({ type: 'text.delta', session_id: 's_watch', text: 'the tail of a sentence', reset: false })
  assert.equal(joined.turns().filter(turn => turn.provisional).length, 1)
  assert.equal(joined.turns().find(turn => turn.provisional).body, '', 'a page that attached mid-stream drew the tail of the answer')
  joined.send({ type: 'text.delta', session_id: 's_watch', text: ' and more', reset: false })
  assert.equal(joined.turns().find(turn => turn.provisional).body, '', 'a page that attached mid-stream drew the tail of the answer')
  joined.send(frame(event(7, 'model_turn', { content: 'The whole answer', finish_reason: 'stop' })))
  assert.equal(joined.turns().filter(turn => turn.provisional).length, 0)
  assert.equal(joined.turns().find(turn => turn.role === 'agent').body, 'The whole answer')
  joined.send({ type: 'text.delta', session_id: 's_watch', text: 'Next call', reset: false })
  assert.equal(joined.turns().find(turn => turn.provisional).body, 'Next call', 'the answer after the page joined was not drawn as it arrived')
  console.log('PASS session feedback: words kept at Stop, a stream joined part-way')
}
async function callNotices() {
  for (const message of [
    'This model request has taken more than 60 s; it is still running.',
    'The provider finished with unrecognized finish_reason `end_turn`. Its text is kept as the answer; no tool calls were supplied.',
  ]) {
    for (const live of [false, true]) {
      const row = event(1, 'call_notice', { kind: 'model', after_secs: 60, call_id: 'model_1', message })
      const held = await page(live ? [] : [row])
      if (live) held.send(frame(row))
      const occurrences = () => held.turns().filter(turn => turn.role === 'notice' && turn.body === message).length
      assert.equal(occurrences(), 1, 'a recorded model notice disappeared on live or replay')
      held.send({ type: 'said', session_id: 's_watch', text: message })
      assert.equal(occurrences(), 1, 'the paired said frame duplicated a model notice')
      held.send({ type: 'said', session_id: 's_watch', text: 'Another model notice.' })
      assert.ok(held.turns().some(turn => turn.body === 'Another model notice.'), 'a different notice was suppressed')
      held.send(frame(event(2, 'user_msg', { content: 'Continue' })))
      held.send({ type: 'said', session_id: 's_watch', text: message })
      assert.equal(occurrences(), 2, 'matching a paired notice suppressed a later independent notice')
    }
  }
  console.log('PASS session feedback: model call notices drawn once live and on replay, paired said suppressed once')
}
async function main() {
  await callNotices()
  await stopAndJoin()
  for (const live of [false, true]) {
    for (const [finish_reason, warning] of [['length', lengthWarning], ['content_filter', filterWarning]]) {
      const row = event(1, 'model_turn', { content: 'Partial answer', finish_reason })
      const held = await page(live ? [] : [row])
      if (live) held.send(frame(row))
      assert.equal(held.turns().filter(turn => turn.role === 'notice' && turn.body === warning).length, 1)
      held.send({ type: 'said', session_id: 's_watch', text: warning })
      assert.equal(held.turns().filter(turn => turn.body === warning).length, 1, 'incomplete warning duplicated')
      assert.equal(held.turns().filter(turn => turn.role === 'agent').length, 1)
    }
    const row = event(2, 'context_compacted', { from_seq: 2, to_seq: 8 })
    const held = await page(live ? [] : [row])
    if (live) held.send(frame(row))
    assert.equal(held.turns().filter(turn => turn.body === compacted).length, 1)
    held.send({ type: 'said', session_id: 's_watch', text: compacted })
    assert.equal(held.turns().filter(turn => turn.body === compacted).length, 1, 'compaction notice duplicated')
  }
  for (const live of [false, true]) {
    const rejected = event(1, 'call_notice', { call_id: 'c_bad', kind: 'refusal', message: 'Read: tool arguments could not be read; send one JSON object.' })
    const recovered = event(2, 'model_turn', { content: 'done', finish_reason: 'stop' })
    const shown = await page(live ? [] : [rejected, recovered])
    if (live) { shown.send(frame(rejected)); shown.send(frame(recovered)) }
    assert.ok(shown.turns().some(turn => turn.role === 'notice' && turn.body === rejected.payload.message), 'an early rejection without a tool card disappeared')
  }
  const held = await page()
  held.send({ type: 'notice', session_id: 's_other', message: 'Wrong session.' })
  held.send({ type: 'notice', message: 'Global notice.' })
  assert.equal(held.turns().length, 0)
  held.send({ type: 'notice', session_id: 's_watch', message: 'Ctrl-C stopped this turn.' })
  assert.equal(held.turns().filter(turn => turn.body === 'Ctrl-C stopped this turn.').length, 1)
  for (const ending of ['complete', 'rollback', 'error', 'wire-error', 'closed', 'state']) {
    const streamed = await page()
    streamed.send({ type: 'text.delta', session_id: 's_other', text: 'Other', reset: false })
    assert.equal(streamed.turns().length, 0)
    const before = streamed.updates.length
    streamed.send({ type: 'text.delta', session_id: 's_watch', text: 'First ', reset: false })
    assert.ok(!streamed.updates.slice(before).includes(null), 'a streamed answer stopped the page offering Stop')
    assert.equal(streamed.turns().filter(turn => turn.provisional).length, 1)
    streamed.send({ type: 'text.delta', session_id: 's_watch', text: 'second', reset: false })
    assert.equal(streamed.turns().filter(turn => turn.role === 'agent').length, 1)
    assert.equal(streamed.turns().find(turn => turn.provisional).body, 'First second')
    if (ending === 'complete') streamed.send(frame(event(5, 'model_turn', { content: 'First second complete', finish_reason: 'stop' })))
    if (ending === 'rollback') streamed.send({ type: 'text.delta', session_id: 's_watch', text: '', reset: true })
    if (ending === 'error') streamed.send(frame(event(5, 'error', { message: 'Stream failed.' })))
    if (ending === 'wire-error') streamed.send({ type: 'error', session_id: 's_watch', message: 'Stream failed.' })
    if (ending === 'closed') streamed.send({ type: 'closed', session_id: 's_watch', state: 'failed', reason: 'Stream failed.' })
    if (ending === 'state') streamed.send({ type: 'state', session_id: 's_watch', state: 'failed' })
    assert.equal(streamed.turns().filter(turn => turn.provisional).length, 0, ending + ' left provisional text')
    assert.equal(streamed.turns().filter(turn => turn.role === 'agent').length, ending === 'complete' ? 1 : 0)
    if (ending === 'complete') {
      streamed.send({ type: 'text.delta', session_id: 's_watch', text: 'Tail', reset: false })
      streamed.send({ type: 'text.delta', session_id: 's_watch', text: '', reset: true })
      assert.equal(streamed.turns().filter(turn => turn.role === 'agent').length, 1)
      assert.equal(streamed.turns().find(turn => turn.role === 'agent').body, 'First second complete')
    }
  }
  const frames = harness.load(path.join(harness.src, 'askFrames.ts'), { imports: {} })
  assert.equal(frames.toolCallOf({ callId: 'call_7:question:' + 'ab'.repeat(32) }), 'call_7', 'a question id is matched against tool cards as itself, not as the call it asks about')
  assert.equal(frames.toolCallOf({ callId: 'call_7' }), 'call_7')
  console.log('PASS session feedback: replay, live, deduplication, scoped notices, provisional streams')
}
main().catch(err => { console.error(err); process.exitCode = 1 })
