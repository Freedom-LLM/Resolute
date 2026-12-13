const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { running } = require('./versions.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')
const sent = []
const schedule = harness.load(path.join(harness.src, 'components/schedule.ts'))
function shown(status) {
  const module = harness.load(path.join(harness.src, 'components/SettingsUpdates.tsx'), {
    level: 'admin',
    globals: { String, Number, Date, window: { setInterval: () => 1, clearInterval: () => {} } },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { reply: async request => { sent.push(request); return status }, watch: () => () => {} },
      '../reachable': { useTimesReached: () => 0 },
    },
  })
  return mount(module.default, {})
}
async function main() {
  const stopped = 'The check for a newer release could not reach the release location: connection refused. It is tried again within the hour.'
  let tree = await shown({ mode: 'prompted', current: running, available: null, checked_at: 1791400000, check_failed: stopped }).settle()
  const alert = nodes(tree).find(node => node.props?.role === 'alert')
  assert.ok(alert, 'a check that could not reach the release location is not said')
  assert.ok(textOf(alert).includes(stopped), 'the failed check is not said in the daemon\'s words: ' + textOf(alert))
  assert.equal(textOf(alert), stopped, 'the failed check is not said once, in the daemon\'s words: ' + textOf(alert))
  assert.doesNotMatch(textOf(tree), /Last checked:/, 'a check time the daemon set back after the failure is shown beside it as when it last checked: ' + textOf(tree))
  assert.doesNotMatch(textOf(tree), /up to date/i, 'a check that failed reads as up to date')
  tree = await shown({ mode: 'prompted', current: running, available: null, checked_at: 1791400000, check_failed: null }).settle()
  assert.equal(nodes(tree).filter(node => node.props?.role === 'alert').length, 0, 'a check that worked is said to have failed')
  assert.ok(textOf(tree).includes('Version: ' + running), 'the control failed: the version this daemon runs is not shown: ' + textOf(tree))
  assert.match(textOf(tree), /Last checked: /, 'the control failed: a check that worked does not say when it was made')
  const checked = new Date(1791400000 * 1000)
  const asTheRestOfThePage = schedule.formatWhen(checked, new Date())
  assert.ok(textOf(tree).includes('Last checked: ' + asTheRestOfThePage), 'the last check is written another way than every other time on the page (' + asTheRestOfThePage + '): ' + textOf(tree))
  tree = await shown({}).settle()
  const unanswered = nodes(tree).find(node => node.props?.role === 'alert')
  assert.ok(unanswered && textOf(unanswered).includes('The daemon answered without the update status'), 'a reply with no update status in it is drawn as no update mode chosen: ' + textOf(tree))
  assert.ok(sent.every(request => request.type === 'update.status'), 'the section sent something other than update.status')
  for (const request of sent) console.log('SENT ' + JSON.stringify(request))
  console.log('PASS settings_updates: a check that could not reach the release location is said once in the daemon\'s words without a back-dated check time, and a quiet status is not read as up to date')
}
main().catch(error => { console.error(error); process.exitCode = 1 })
