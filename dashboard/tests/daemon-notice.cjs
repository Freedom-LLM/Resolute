const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')
async function main() {
  let receive = null
  let reached = 0
  let updateNotice = null
  let warnings = []
  const sent = []
  const module = harness.load(path.join(harness.src, 'components/DaemonNoticeBanner.tsx'), {
    level: 'admin',
    globals: { String },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': { watch: fn => { receive = fn; return () => {} }, reply: async request => { sent.push(request); return request.type === 'daemon.status' ? { warnings } : { notice: updateNotice } } }, '../reachable': { useTimesReached: () => reached } },
  })
  const page = mount(module.default, {})
  let tree = await page.settle()
  assert.equal(textOf(tree), '')
  assert.equal(typeof receive, 'function', 'the page does not watch what the daemon tells every page')
  const stopped = 'The configuration could not be read, so reminders, automation deliveries and scheduled backups wait until it can be: config.toml line 3'
  receive({ type: 'notice', message: stopped })
  tree = await page.settle()
  let shown = nodes(tree).filter(node => node.props?.role === 'status')
  assert.equal(shown.length, 1, 'a notice the daemon sent every page is not shown')
  assert.match(textOf(shown[0]), /wait until it can be: config\.toml line 3/)
  receive({ type: 'notice', session_id: 's_other', message: 'A session stopped.' })
  tree = await page.settle()
  assert.match(textOf(tree), /wait until it can be/, 'a scoped notice replaced the global banner')
  assert.doesNotMatch(textOf(tree), /A session stopped/)
  receive({ type: 'reply', data: {} })
  tree = await page.settle()
  assert.match(textOf(tree), /wait until it can be/, 'a frame that is not a notice cleared the notice')
  const resumed = 'The configuration reads again, so reminders, automation deliveries and scheduled backups resume.'
  receive({ type: 'notice', message: resumed })
  tree = await page.settle()
  shown = nodes(tree).filter(node => node.props?.role === 'status')
  assert.equal(shown.length, 1, 'a second notice was stacked instead of replacing the first')
  assert.match(textOf(shown[0]), /reads again/)
  assert.doesNotMatch(textOf(tree), /wait until it can be/, 'the notice the daemon moved past is still shown')
  const dismiss = nodes(tree).find(node => node.type === 'button' && textOf(node) === 'Dismiss')
  assert.ok(dismiss, 'the notice cannot be dismissed')
  dismiss.props.onClick()
  tree = await page.settle()
  assert.equal(textOf(tree), '', 'Dismiss did not take the notice away')
  updateNotice = 'The release failed and the previous binary was put back; retry resolute update --yes.'
  reached += 1
  tree = await page.settle()
  assert.match(textOf(tree), /previous binary was put back/, 'a stored update failure was lost when the operator page reconnected')
  assert.match(textOf(tree), /resolute update --yes/, 'the stored update notice lost its retry instruction')
  const updateReads = sent.filter(request => request.type === 'update.status').length
  assert.ok(updateReads >= 2, 'the notice banner did not reread its stored failure on reconnect')
  assert.ok(sent.every(request => request.type === 'update.status' || request.type === 'daemon.status'), 'the notice banner asked the daemon for something it does not show')
  const unscanned = 'Some project credential locations could not be scanned or exceeded the redaction limits. The operator keeps sensitive credentials in readable regular files within the project and outside dependency and build folders, or uses external credential storage; skipped values may remain visible.'
  const retention = 'Project credential retention limit: 11 new values were not added; earlier held values remain protected. The operator reduces active credential files or uses external credential storage, then starts a new session to collect them.'
  warnings = [unscanned, retention]
  const statusReads = sent.filter(request => request.type === 'daemon.status').length
  reached += 1
  tree = await page.settle()
  assert.ok(sent.filter(request => request.type === 'daemon.status').length > statusReads, 'the notice banner did not reread the daemon warnings on reconnect')
  let standing = nodes(tree).filter(node => node.props?.role === 'alert')
  assert.equal(standing.length, 2, 'every warning the daemon status holds is not shown: ' + textOf(tree))
  assert.match(textOf(tree), /could not be scanned/, 'a credential scan that skipped files reached only the daemon log')
  assert.match(textOf(tree), /retention limit/, 'a credential retention overflow reached only the daemon log')
  assert.match(textOf(tree), /previous binary was put back/, 'a daemon warning replaced the stored update notice')
  receive({ type: 'notice', message: retention })
  tree = await page.settle()
  assert.equal(textOf(tree).split('retention limit').length - 1, 1, 'a warning the daemon also pushed to the page is shown twice')
  const dismissWarning = nodes(tree).filter(node => node.props?.role === 'alert').map(node => nodes(node).find(inner => inner.type === 'button' && textOf(inner) === 'Dismiss')).find(Boolean)
  assert.ok(dismissWarning, 'a daemon warning cannot be dismissed')
  dismissWarning.props.onClick()
  tree = await page.settle()
  assert.doesNotMatch(textOf(tree), /could not be scanned/, 'Dismiss did not take the warning away')
  reached += 1
  tree = await page.settle()
  assert.match(textOf(tree), /could not be scanned/, 'a dismissed warning the daemon still holds did not come back on reconnect')
  warnings = []
  reached += 1
  tree = await page.settle()
  assert.doesNotMatch(textOf(tree), /could not be scanned/, 'a warning the daemon no longer holds is still shown after reconnect')
  console.log('PASS a notice the daemon sends every page is shown, replaced by the next, and dismissed; the daemon status warnings are listed, reread on reconnect and shown once')
}
main().catch(error => { console.error(error); process.exitCode = 1 })
