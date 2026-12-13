const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount, button } = require('./render.cjs')

function panel() {
  const sent = []
  let book = []
  const reply = async message => {
    sent.push(message)
    const args = message.args
    if (message.action === 'add') {
      if (book.some(row => row.name === args.name)) throw new Error('A device is already named ' + args.name + '.')
      book = [...book, { name: args.name, type: args.type, security: args.security, configured_unix: 1792540800 }]
    }
    if (message.action === 'remove') book = book.filter(row => row.name !== args.name)
    return { devices: book.map(row => ({ ...row, connected: false })) }
  }
  const module = harness.load(path.join(harness.src, 'components/SmartHomeDevices.tsx'), {
    level: 'admin',
    globals: { Date, TextEncoder },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { reply },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      './Reading': { Reading: 'reading' },
      '../reachable': { useTimesReached: () => 0 },
    },
  })
  return { module, sent, mounted: mount(module.default, {}) }
}

async function theListsAreTheDaemons() {
  const { module } = panel()
  assert.equal(JSON.stringify(module.TYPES), JSON.stringify(JSON.parse(process.env.RESOLUTE_SMART_TYPES)), 'the page offers device types the daemon does not take')
  assert.equal(JSON.stringify(module.SECURITY.map(one => one.level)), JSON.stringify(JSON.parse(process.env.RESOLUTE_SMART_SECURITY)), 'the page offers security levels the daemon does not take')
  assert.equal(JSON.stringify(module.TYPES), JSON.stringify(['light', 'tv', 'thermostat', 'voice assistant', 'lock', 'alarm']), 'the types are not the declared ones')
  console.log('PASS lists: the device types and security levels offered are the daemon\'s, in the daemon order')
}

async function aDeviceIsSetUpAndListed() {
  const { sent, mounted } = panel()
  let tree = await mounted.settle()
  assert.ok(textOf(tree).includes('No smart home device is set up.'), 'an empty list is not said: ' + textOf(tree))
  button(tree, 'Set up new device').props.onClick()
  tree = await mounted.settle()
  const setup = nodes(tree).find(node => node.props['aria-label'] === 'Set up new device')
  assert.ok(setup !== undefined, 'Set up new device opens no form')
  const said = textOf(setup)
  for (const step of ['Name device', 'Device type', 'Security level']) assert.ok(said.includes(step), 'the setup form has no ' + step + ': ' + said)
  const select = nodes(setup).find(node => node.type === 'select')
  assert.deepEqual([...nodes(select).filter(node => node.type === 'option').map(node => node.props.value).filter(value => value !== '')], ['light', 'tv', 'thermostat', 'voice assistant', 'lock', 'alarm'], 'the type dropdown is not the device type list')
  assert.equal(button(tree, 'Save device').props.disabled, true, 'an empty device can be saved')
  nodes(setup).find(node => node.type === 'input' && node.props.type === 'text').props.onChange({ target: { value: ' Front door ' } })
  select.props.onChange({ target: { value: 'lock' } })
  tree = await mounted.settle()
  assert.equal(button(tree, 'Save device').props.disabled, true, 'a device with no security level can be saved')
  const radios = nodes(tree).filter(node => node.type === 'input' && node.props.type === 'radio')
  assert.deepEqual([...radios.map(node => node.props.value)], ['low', 'high'], 'the security levels are not low and high')
  assert.ok(textOf(tree).includes('High: asks permission') && textOf(tree).includes('Low: does not ask'), 'the security levels do not say what they do')
  assert.ok(textOf(tree).includes('The level applies when the device is connected.'), 'the security level is offered as if it already did something: ' + textOf(tree))
  radios[1].props.onChange()
  tree = await mounted.settle()
  button(tree, 'Save device').props.onClick()
  tree = await mounted.settle()
  const added = sent.find(message => message.action === 'add')
  assert.deepEqual(JSON.parse(JSON.stringify(added)), { type: 'store', store: 'home_devices', action: 'add', args: { name: 'Front door', type: 'lock', security: 'high' } }, 'the device was sent in another shape')
  const table = nodes(tree).find(node => node.type === 'table')
  assert.ok(table !== undefined, 'a saved device is not listed in a table')
  const heads = nodes(table).filter(node => node.type === 'th').map(node => textOf(node)).filter(head => head.length > 0)
  assert.deepEqual([...heads], ['Device name', 'Device type', 'Security', 'Date configured', 'Status'], 'the table columns are not the declared columns')
  const row = textOf(nodes(table).find(node => node.type === 'tr' && node.props['aria-label'] === 'Front door'))
  assert.ok(row.includes('Front door') && row.includes('lock') && row.includes('high') && row.includes('10-21-2026') && row.includes('not connected'), 'the row does not say name, type, level, the MM-DD-YYYY date and its status: ' + row)
  assert.equal(nodes(tree).some(node => node.props && node.props['aria-label'] === 'Set up new device'), false, 'the form stays open after a save')
  button(tree, 'Remove').props.onClick()
  tree = await mounted.settle()
  assert.ok(textOf(tree).includes('No smart home device is set up.'), 'Remove left the device listed')
  console.log('PASS setup: a device is named, typed from the dropdown and given low or high; it is listed by name, type, date configured and status, and removed')
}

async function main() {
  await theListsAreTheDaemons()
  await aDeviceIsSetUpAndListed()
}

main().catch(err => {
  console.error(err)
  process.exit(1)
})
