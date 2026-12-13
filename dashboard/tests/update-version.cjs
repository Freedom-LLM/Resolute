const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { running, newer } = require('./versions.cjs')
const { react, jsx, mount } = require('./render.cjs')

async function main() {
  let reached = 0
  let reads = 0
  let reloads = 0
  const module = harness.load(process.argv[2] && process.argv[2] !== 'version' ? process.argv[2] : path.join(harness.src, 'components/UpdateAlert.tsx'), {
    level: 'admin',
    globals: {
      window: { location: { reload: () => { reloads += 1 } } },
      setTimeout: () => 0, clearTimeout() {}, setInterval: () => 0, clearInterval() {},
    },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { reply: async () => ({ mode: 'automatic', current: ++reads === 1 ? running : newer(), installed: false, outcome: null, outcome_at: null }), watch: () => () => {} },
      '../reachable': { useTimesReached: () => reached },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    },
  })
  const page = mount(module.default, {})
  await page.settle()
  assert.equal(reloads, 0, 'The first status reloaded a freshly loaded page')
  reached += 1
  await page.settle()
  assert.equal(reloads, 1, 'A version installed by a package manager leaves the old script when the updater has no outcome')
  reached += 1
  await page.settle()
  assert.equal(reloads, 1, 'The same changed version reloaded the document twice')
  console.log('PASS a changed daemon version reloads once without an updater outcome')
}
main().catch(error => { console.error(error); process.exitCode = 1 })
