const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

async function main() {
  const name = process.argv[2]
  const copy = { at: 1234, snapshot: 'retained-copy' }
  const status = name === 'older' ? { enabled: true, space_used: 10, at: 5678, snapshot: null, last_copy: copy, overdue: true, notice: 'Backup failed: storage unavailable. Overdue: a scheduled copy is missing.' } : name === 'none' ? { enabled: true, space_used: 0, at: 5678, snapshot: null, last_copy: null } : { enabled: true, space_used: 10, ...copy }
  const module = harness.load(path.join(harness.src, 'components/SettingsBackups.tsx'), {
    level: 'admin',
    globals: { window: {}, Date },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': { watch: () => () => {}, reply: async request => request.type === 'backup.status' ? status : { settings: [] } }, '../submitOnce': { useSubmitOnce: () => work => () => work() } },
  })
  const page = mount(module.default, {})
  const tree = await page.settle()
  const times = nodes(tree).filter(node => node.type === 'time')
  if (name === 'none') {
    assert.match(textOf(tree), /No successful backup is recorded/)
    assert.equal(times.length, 0, 'a failed attempt is presented as a copy time')
  } else {
    assert.match(textOf(tree), /Last copy/)
    assert.ok(textOf(tree).includes(copy.snapshot), 'the last copy is not named')
    assert.equal(times.length, 1)
    assert.equal(times[0].props.dateTime, new Date(copy.at * 1000).toISOString(), 'the shown time belongs to the attempt instead of the retained copy')
    assert.ok(textOf(times[0]).includes(String(new Date(copy.at * 1000).getUTCFullYear())), 'an old copy is shown without the year it was made')
    if (name === 'older') assert.match(textOf(tree), /Overdue/)
  }
  console.log('PASS backup history ' + name)
}
main().catch(error => { console.error(error); process.exitCode = 1 })
