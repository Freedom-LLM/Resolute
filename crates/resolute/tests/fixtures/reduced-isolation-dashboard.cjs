const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const root = process.argv[2]
const harness = require(path.join(root, 'dashboard/tests/harness.cjs'))
const payload = JSON.parse(fs.readFileSync(0, 'utf8'))
const updates = []
const effects = []
const jsx = (type, props) => ({ type, props })
const react = {
  useState(initial) { return [typeof initial === 'function' ? initial() : initial, value => updates.push(value)] },
  useRef: value => ({ current: value }), useEffect: effect => effects.push(effect), useLayoutEffect() {},
  useCallback: value => value, useMemo: value => value(),
}
const daemon = harness.placeholders(path.join(root, 'dashboard/src/daemon.ts'), {
  DaemonError: Error, watch: () => () => {}, call: async () => [],
  reply: async message => message.type === 'session.events' ? { events: payload === null ? [] : [{ type: 'error', payload }], older: 0, unreadable: 0 } : {},
})
const module_ = harness.load(path.join(root, 'dashboard/src/components/Canvas.tsx'), {
  globals: { window: { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {} }, document: { addEventListener() {}, removeEventListener() {}, activeElement: null } },
  imports: { react, 'react/jsx-runtime': { jsx, jsxs: jsx }, '../daemon': daemon, '../submitOnce': { useSubmitOnce: () => work => work }, '../reachable': { useTimesReached: () => 0 } },
})
;(async () => {
  module_.default({ session: 's_gate', connection: 'connected', drivable: true, refused: null, model: 'test/model', onChooseModel() {}, injection: null, ask: null, onAnswered() {}, onOpenOverlay() {} })
  for (const effect of effects) effect()
  for (let step = 0; step < 12; step++) await new Promise(resolve => setImmediate(resolve))
  let turns = []
  for (const value of updates) {
    if (typeof value === 'function') {
      const next = value(turns)
      if (Array.isArray(next)) turns = next
    }
  }
  const notices = turns.filter(turn => turn.role === 'notice').map(turn => turn.body)
  if (payload === null) assert.ok(!notices.some(body => body.includes('Protection is reduced')))
  else assert.ok(notices.includes(payload.message), JSON.stringify(turns))
  console.log('Dashboard rendered the measured isolation state.')
})().catch(error => { console.error(error); process.exitCode = 1 })
