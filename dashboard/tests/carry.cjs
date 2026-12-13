const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, button, mount } = require('./render.cjs')

const root = path.resolve(__dirname, '../src')

async function run(carry, work, reload) {
  const said = { failed: 'unset', readFailed: 'unset' }
  const kept = await carry.carried(work, reload, why => { said.failed = why }, why => { said.readFailed = why })
  return { kept, ...said }
}

async function aCategoryRefusalStaysInItsEditor(action, refuse, reread = false) {
  let prompts = [{ id: 1, name: 'Shared', category: 'Drafts', body: 'one' }, { id: 2, name: 'Shared', category: action === 'rename' ? 'Kept' : '', body: 'two' }]
  const failure = action === 'rename' ? 'Merging these categories would leave duplicate prompt names.' : 'Deleting this category would leave duplicate prompt names.'
  let sent = 0
  let changed = false
  const readFailure = 'The prompt list could not be read after the category change.'
  const daemon = harness.placeholders(path.join(harness.src, 'daemon.ts'), {
    store: async (which, called, args) => {
      if (called === 'list') {
        if (changed && reread) throw new Error(readFailure)
        return { prompts }
      }
      sent++
      assert.equal(called, 'category.' + action)
      if (refuse) throw new Error(failure)
      changed = true
      prompts = prompts.map(row => row.category === args.from || row.category === args.name ? { ...row, category: action === 'rename' ? args.to : '' } : row)
      return {}
    },
  })
  const module = harness.load(path.join(harness.src, 'components/Library.tsx'), {
    level: 'admin',
    globals: { window: { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {} }, document: { addEventListener() {}, removeEventListener() {} }, navigator: { userAgent: 'test' } },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': daemon, '../reachable': { useTimesReached: () => 0 }, '../changes': { useTimesChanged: () => 0 }, './decideAsk': harness.placeholders(path.join(harness.src, 'components/decideAsk.ts'), { usePageGrantsForTheSession: () => true, usePageLevel: () => 'admin' }) },
  })
  const page = mount(module.default, { onUse() {} })
  let tree = await page.settle()
  button(tree, 'Drafts').props.onClick()
  tree = await page.settle()
  button(tree, 'Categories').props.onClick()
  tree = await page.settle()
  const label = (name) => nodes(tree).find(node => node.props['aria-label'] === name)
  if (action === 'rename') {
    label('Rename Drafts').props.onClick()
    tree = await page.settle()
    label('New name for Drafts').props.onChange({ target: { value: 'Kept' } })
    tree = await page.settle()
    label('Confirm rename').props.onClick()
  } else {
    label('Delete Drafts').props.onClick()
    tree = await page.settle()
    button(tree, 'Delete category').props.onClick()
  }
  tree = await page.settle()
  assert.equal(sent, 1, 'the category action was not sent exactly once')
  if (refuse) {
    assert.ok(textOf(tree).includes(failure), 'the category ' + action + ' refusal is not shown in the category manager')
    if (action === 'rename') assert.equal(label('New name for Drafts')?.props.value, 'Kept', 'a refused rename discarded the typed name')
    else assert.ok(textOf(tree).includes('Delete category'), 'a refused delete dismissed its confirmation')
  } else {
    assert.ok(!label('New name for Drafts'), 'a kept rename left its edit open')
    assert.ok(!nodes(tree).some(node => node.type === 'button' && textOf(node) === 'Delete category'), 'a kept delete left its confirmation open')
  }
  if (reread) assert.ok(textOf(tree).includes(readFailure), 'a kept category change hid the refused list reread')
  button(tree, 'Back to library').props.onClick()
  tree = await page.settle()
  const active = nodes(tree).find(node => node.props.className === 'chip chip--on')
  assert.equal(textOf(active), refuse ? 'Drafts' : action === 'rename' ? 'Kept' : 'All', 'the category filter moved before the daemon kept the action')
}
async function main() {
  if (process.argv[2] === 'categories') {
    for (const action of (process.argv[3] ? [process.argv[3]] : ['rename', 'delete'])) for (const refuse of [true, false]) await aCategoryRefusalStaysInItsEditor(action, refuse)
    return
  }
  for (const action of ['rename', 'delete']) for (const refuse of [true, false]) await aCategoryRefusalStaysInItsEditor(action, refuse)
  for (const action of ['rename', 'delete']) await aCategoryRefusalStaysInItsEditor(action, false, true)
  const carry = harness.load(path.join(root, 'carry.ts'))
  const created = await run(carry, Promise.resolve({ id: 7 }), () => Promise.reject(new Error('The daemon did not answer within 30 seconds')))
  assert.equal(created.kept, true, 'a create that the daemon kept was reported as not kept because the list could not be read after it, so saving again makes a second one')
  assert.equal(created.failed, null, 'a create that the daemon kept is shown as refused: ' + created.failed)
  assert.match(String(created.readFailed), /^Done; the list could not be read again/, 'a list that could not be read after a kept change is not said: ' + created.readFailed)
  assert.match(String(created.readFailed), /did not answer within 30 seconds/)

  const refused = await run(carry, Promise.reject(new Error('A prompt by that name exists.')), () => Promise.resolve())
  assert.equal(refused.kept, false, 'the control failed: a refused change was reported as kept')
  assert.equal(refused.failed, 'A prompt by that name exists.')

  const plain = await run(carry, Promise.resolve({}), () => Promise.resolve())
  assert.deepEqual([plain.kept, plain.failed, plain.readFailed], [true, null, null], 'the control failed: a kept change that was read back is not clean')

  const panels = ['components/Library.tsx', 'components/Automations.tsx', 'components/Schedule.tsx']
  for (const panel of panels) {
    const text = fs.readFileSync(path.join(root, panel), 'utf8')
    assert.match(text, /carried\(work, reload, setFailed, setReadFailed\)/, panel + ' does not carry its changes through carried(), so a kept change can read as refused there')
  }
  const devices = fs.readFileSync(path.join(root, 'components/SettingsDevices.tsx'), 'utf8')
  assert.match(devices, /reload\(\)\.catch\([^]*?DONE_BUT_NOT_REREAD/, 'the Devices panel shows a list that could not be read after an approval as the approval failing')
  console.log('a change the daemon kept is kept on the page when the list cannot be read after it: ' + panels.length + ' panels, and the Devices panel')
}

main().catch(err => { console.error(err); process.exit(1) })
