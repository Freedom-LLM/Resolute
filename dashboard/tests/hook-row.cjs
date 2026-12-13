const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')

const root = path.resolve(__dirname, '../src')
const tick = () => new Promise(resolve => setImmediate(resolve))

const failed = { type: 'hook_fired', payload: { hook: 'probe', event: 'pre_user_msg', response: 'failed', reason: 'the hook stopped without answering (it exited 7)' } }
const dead = { type: 'hook_fired', payload: { hook: 'probe', event: 'pre_user_msg', response: 'failed', reason: 'the hook stopped without answering (it exited 7). It has now failed 4 times, so it is off for the rest of this session and will not be asked again' } }
const allowed = { type: 'hook_fired', payload: { hook: 'probe', event: 'pre_user_msg', response: 'allow' } }
const stopped = { type: 'hook_fired', payload: { hook: 'guard', event: 'pre_tool_call', response: 'failed', stopped: true, reason: 'the hook stopped without answering (it exited 7)' } }

async function rowsFor(events) {
  const updates = []
  const effects = []
  const jsx = (type, props) => ({ type, props })
  const react = {
    useState(initial) { const at = updates.length; return [typeof initial === 'function' ? initial() : initial, value => updates.push(value)] },
    useRef(value) { return { current: value } },
    useEffect: effect => effects.push(effect),
    useLayoutEffect() {},
    useCallback: value => value,
    useMemo: value => value(),
  }
  const daemon = harness.placeholders(path.join(root, 'daemon.ts'), {
    DaemonError: Error,
    reply: async request => (request.type === 'session.events' ? { events } : {}),
    watch: () => () => {},
  })
  const canvas = harness.load(path.join(root, 'components/Canvas.tsx'), {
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
  canvas.default({ session: 's_1', connection: 'connected', drivable: true, refused: null, attachedState: null, model: 'test/model', onChooseModel() {}, injection: null, ask: null, settledElsewhere: null, onAnswering() {}, onAnswered() {}, onOpenOverlay() {} })
  for (const effect of effects) effect()
  await tick(); await tick(); await tick()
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
  const rows = await rowsFor([failed, allowed, dead])
  assert.equal(rows.length, 2, 'a hook that did not answer puts a row on the page each time, and one that answered puts none: ' + JSON.stringify(rows))
  assert.match(rows[0], /Hook `probe` on `pre_user_msg` did not answer; the action went ahead: the hook stopped without answering \(it exited 7\)\./)
  assert.match(rows[0], /\[hooks\.custom\.probe\]/)
  assert.match(rows[1], /off for the rest of this session and will not be asked again/, 'the failure that turned the hook off does not say so on the page')
  console.log('a page watching the session is told each time a hook did not answer, and when it was turned off: ' + rows.length + ' rows')
  const guarded = await rowsFor([stopped])
  assert.equal(guarded.length, 1, 'a guard hook that did not answer put no row on the page: ' + JSON.stringify(guarded))
  assert.match(guarded[0], /Hook `guard` on `pre_tool_call` did not answer; the action was stopped: the hook stopped without answering \(it exited 7\)\./)
  assert.doesNotMatch(guarded[0], /went ahead/, 'the page says a guard hook that stopped the call did not object')
  assert.match(guarded[0], /fail_open = true/, 'the page does not say how to let a guard hook fail open')
  console.log('a page is told a guard hook that did not answer stopped what it guards')
}

main().catch(err => { console.error(err); process.exit(1) })
