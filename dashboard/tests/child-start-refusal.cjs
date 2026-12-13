const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const harness = require('./harness.cjs')

async function noticesFor(row, live) {
  const updates = []
  const effects = []
  let receive = null
  const jsx = (type, props) => ({ type, props })
  const react = {
    useState(initial) { return [typeof initial === 'function' ? initial() : initial, value => updates.push(value)] },
    useRef(value) { return { current: value } },
    useEffect: effect => effects.push(effect),
    useLayoutEffect() {},
    useCallback: value => value,
    useMemo: value => value(),
  }
  const session = row.events[0].session
  const daemon = harness.placeholders(path.join(harness.src, 'daemon.ts'), {
    DaemonError: Error,
    reply: async request => request.type === 'session.events' ? { events: live ? [] : row.events } : {},
    watch: callback => { receive = callback; return () => {} },
  })
  const canvas = harness.load(path.join(harness.src, 'components/Canvas.tsx'), {
    level: 'admin',
    globals: { window: { setTimeout, clearTimeout, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {} } },
    imports: {
      react,
      'react/jsx-runtime': { jsx, jsxs: jsx },
      '../reachable': { useTimesReached: () => 0 },
      '../submitOnce': { useSubmitOnce: () => work => work },
      '../daemon': daemon,
      './SettingsFields': { readSettings: async () => ({}) },
    },
  })
  canvas.default({ session, connection: 'connected', drivable: true, refused: null, attachedState: null, model: 'test/model', onChooseModel() {}, injection: null, ask: null, settledElsewhere: null, onAnswering() {}, onAnswered() {}, onOpenOverlay() {} })
  for (const effect of effects) effect()
  for (let n = 0; n < 4; n++) await new Promise(resolve => setImmediate(resolve))
  if (live) {
    assert.equal(typeof receive, 'function')
    for (const event of row.events) receive({ type: 'event', session_id: session, event })
  }
  let turns = []
  for (const update of updates) {
    if (typeof update !== 'function') continue
    let next
    try { next = update(turns) } catch { continue }
    if (Array.isArray(next) && next.every(turn => turn && typeof turn.role === 'string')) turns = next
  }
  return turns.filter(turn => turn.role === 'notice').map(turn => turn.body)
}

async function main() {
  assert.ok(process.argv[2], 'pass the directory of actual refusal events produced by the Rust rows')
  const failures = []
  for (const name of ['missing-mode']) {
    const row = JSON.parse(fs.readFileSync(path.join(process.argv[2], name + '.json'), 'utf8'))
    assert.ok(row.events.length > 0, name + ' has no actual events')
    for (const live of [false, true]) {
      const notices = await noticesFor(row, live)
      if (!notices.some(message => message.includes(row.message))) failures.push(name + ' is missing its refusal on ' + (live ? 'the live page' : 'replay'))
    }
    console.log('CHECK ' + name + ': replay and live page')
  }
  assert.deepEqual(failures, [], 'actual refusal words must appear as notices on replay and the live page')
  console.log('PASS child-start refusal on replay and the live page')
}
main().catch(error => { console.error(error); process.exitCode = 1 })
