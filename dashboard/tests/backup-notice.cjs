const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')
async function main() {
  let receive = null
  const module = harness.load(path.join(harness.src, 'components/BackupNoticeBanner.tsx'), {
    level: 'admin',
    globals: { String },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': { watch: fn => { receive = fn; return () => {} } } },
  })
  const page = mount(module.default, {})
  let tree = await page.settle()
  assert.equal(textOf(tree), '')
  assert.equal(typeof receive, 'function', 'the page does not watch backup notices')
  receive({ type: 'backup.notice', status: { notice: 'Backup skipped: the backup drive has too little free space.' } })
  tree = await page.settle()
  const alert = nodes(tree).find(node => node.props?.role === 'alert')
  assert.ok(alert, 'a skipped backup is not visible on the page')
  assert.match(textOf(alert), /too little free space/)
  receive({ type: 'backup.notice', status: { notice: null } })
  tree = await page.settle()
  assert.equal(textOf(tree), '', 'a successful backup did not clear the old skip notice')
  console.log('PASS a live backup skip appears on the page and a successful copy clears it')
}
main().catch(error => { console.error(error); process.exitCode = 1 })
