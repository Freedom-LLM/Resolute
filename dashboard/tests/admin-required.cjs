const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

const levels = harness.load(path.join(harness.src, 'components/pageLevel.ts'), { imports: { react } })

function box({ level }) {
  const sent = []
  const module = harness.load(path.join(harness.src, 'components/AdminRequired.tsx'), {
    globals: { Promise },
    imports: {
      react, 'react/jsx-runtime': jsx,
      './decideAsk': { usePageLevel: () => level() },
      './pageLevel': levels,
    },
  })
  const mounted = mount(module.default, { command: 'resolute setup model' })
  return { module, mounted, sent }
}

async function aPageShortOfFullAccessIsToldHowToGetIt() {
  for (const at of ['read', 'write']) {
    const held = box({ level: () => at })
    const tree = await held.mounted.settle()
    const text = textOf(tree)
    assert.ok(text.includes('Full access needed') && text.includes('This page') && text.includes(at[0].toUpperCase() + at.slice(1)), 'a page at ' + at + ' is not told it needs full access: ' + text)
    assert.ok(text.includes(held.module.FULL_ACCESS_NEEDED) && /user password/.test(held.module.FULL_ACCESS_NEEDED), 'the page is not told the user password gives full access: ' + text)
    const commands = nodes(tree).filter(node => node.type === 'code').map(node => textOf(node))
    assert.deepEqual([...commands], ['resolute setup model'], 'the command on the machine is not the only command named: ' + JSON.stringify(commands))
    assert.ok(!nodes(tree).some(node => node.type === 'input'), 'a password field is offered where the lock screen asks for it')
    assert.ok(!/administrator|devices level|PIN/.test(text), 'the box names a password, a command or a level the product does not have: ' + text)
  }
  console.log('PASS short: a page short of full access is told to reload and enter the user password, or to run the command on the machine')
}

async function anAdminPageShowsNothing() {
  const held = box({ level: () => 'admin', page: {} })
  assert.equal(textOf(await held.mounted.settle()), '', 'a page at Admin is shown the box')
  assert.equal(held.sent.length, 0, 'a page at Admin asked for the device list to draw nothing')
  const providers = fs.readFileSync(path.join(harness.src, 'components/SettingsProviders.tsx'), 'utf8')
  assert.ok(/<AdminRequired command="resolute setup model" \/>/.test(providers), 'Settings, Providers does not carry the box')
  assert.ok(providers.indexOf('<AdminRequired ') < providers.indexOf('<SettingsModels '), 'Settings, Providers does not draw its models below the box that gates them')
  const composer = fs.readFileSync(path.join(harness.src, 'components/ModelSelect.tsx'), 'utf8')
  assert.ok(composer.includes('<PageActionButton'), 'the control failed: the composer model menu was not read')
  assert.ok(!/AdminRequired|model\.add|model\.catalog/.test(composer), 'the composer model menu carries model setup')
  console.log('PASS admin: a page at Admin shows nothing, and Providers carries the box above its models')
}

async function main() {
  await aPageShortOfFullAccessIsToldHowToGetIt()
  await anAdminPageShowsNothing()
}
main().catch(error => { console.error(error); process.exitCode = 1 })
