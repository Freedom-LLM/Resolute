const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount, button } = require('./render.cjs')

function panel(held) {
  const sent = []
  const reply = async message => {
    sent.push(JSON.parse(JSON.stringify(message)))
    if (message.action === 'get') return held
    if (message.action === 'set') return { saved: true, text: message.args.text }
    return {}
  }
  const module = harness.load(path.join(harness.src, 'components/SettingsIdentity.tsx'), {
    level: 'admin',
    globals: { TextEncoder },
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': { reply },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
      '../reachable': { useTimesReached: () => 0 },
      './Reading': { Reading: 'reading' },
    },
  })
  return { module, sent, mounted: mount(module.default, {}) }
}

async function identityIsEditedAsPlainText() {
  const { module, sent, mounted } = panel({ text: 'Name: Spark', file: '/home/op/.resolute/identity.md', most_chars: 8000 })
  let tree = await mounted.settle()
  assert.ok(textOf(tree).includes(module.IDENTITY_SAYS), 'Settings does not say what identity.md is and when it is read')
  assert.ok(/group chats included/.test(module.IDENTITY_SAYS) && /private/.test(module.IDENTITY_SAYS), 'Settings does not say that every chat, group chats included, sees identity.md, so nothing private belongs in it: ' + module.IDENTITY_SAYS)
  assert.ok(/every session/.test(module.IDENTITY_SAYS) && /name of the agent, its role, its personality and your standing instructions/.test(module.IDENTITY_SAYS), 'the identity section does not say what goes in it')
  const field = () => nodes(tree).find(node => node.type === 'textarea')
  assert.equal(field().props.value, 'Name: Spark', 'the text identity.md holds is not shown to edit')
  assert.ok(textOf(tree).includes('/home/op/.resolute/identity.md'), 'the page does not name the file it edits')
  assert.equal(button(tree, 'Save identity').props.disabled, true, 'an unchanged identity can be saved')
  field().props.onChange({ target: { value: 'Name: Spark\nPersonality: dry, brief.' } })
  tree = await mounted.settle()
  button(tree, 'Save identity').props.onClick()
  tree = await mounted.settle()
  assert.deepEqual(sent.at(-1), { type: 'store', store: 'identity', action: 'set', args: { text: 'Name: Spark\nPersonality: dry, brief.' } }, 'the identity was not sent whole as plain text')
  assert.ok(textOf(tree).includes(module.SAVED), 'a save is not said')
  assert.equal(button(tree, 'Save identity').props.disabled, true, 'what was saved still reads as unsaved')
  const broken = panel({ file: 'x' })
  const failed = textOf(await broken.mounted.settle())
  assert.ok(failed.includes('The daemon answered without the text of identity.md.'), 'a reply without the text is drawn as an empty identity: ' + failed)
  console.log('PASS identity: identity.md is shown, named, edited and saved whole as plain text, and a reply without it is said')
}

identityIsEditedAsPlainText().catch(err => {
  console.error(err)
  process.exit(1)
})
