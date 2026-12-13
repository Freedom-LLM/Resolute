const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, textOf, mount } = require('./render.cjs')

const HELD = 'Automation store schema v99 is newer than this build reads. The daemon started without automations, and it is refused until this is fixed; everything else is served. See "When a session record cannot be used" in the manual.'
let status = { held_out: [HELD] }
const asked = []

const daemon = {
  reply: async request => {
    asked.push(request.type)
    if (request.type === 'daemon.status') {
      if (status === null) throw new Error('the daemon is busy')
      return status
    }
    if (request.type === 'update.status') return {}
    return {}
  },
  watch: () => () => {},
}

let reached = 0
async function main() {
  const module = harness.load(path.join(harness.src, 'components/DaemonNoticeBanner.tsx'), {
    globals: { String, Array, JSON, Promise, Object, Number },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': daemon, '../reachable': { useTimesReached: () => reached } },
  })
  assert.equal(typeof module.HeldOutBanner, 'function', 'the page has no banner for a store the daemon holds out')
  const page = mount(module.HeldOutBanner, {})
  let shown = textOf(await page.settle())
  assert.ok(asked.includes('daemon.status'), 'the banner never asked the daemon what it holds out: ' + JSON.stringify(asked))
  assert.ok(shown.includes('schema v99') && shown.includes('When a session record cannot be used'), 'a store the daemon holds out is not shown with where the manual says what to do: ' + shown)
  status = { held_out: [] }
  reached += 1
  shown = textOf(await page.settle())
  assert.ok(!shown.includes('schema v99'), 'the banner stays after the daemon stopped holding the store out: ' + shown)
  status = null
  reached += 1
  shown = textOf(await page.settle())
  assert.ok(shown.includes('could not be read') && shown.includes('the daemon is busy'), 'a status read that failed is shown as nothing held out: ' + shown)
  console.log('PASS held_out: each store the daemon holds out is shown with the manual procedure, leaves when it is served again, and a failed read is said')
}
main().catch(error => { console.error(error); process.exitCode = 1 })
