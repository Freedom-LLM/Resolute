const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

const TRIM = 'context_management.tool_output_trim_chars'
const DEFAULT_SAID = "Default (a model's own value applies until set)."

function limits(set) {
  const sent = []
  const daemon = {
    reply: async request => {
      sent.push(request)
      if (request.type === 'settings') {
        return { settings: request.keys.map(key => ({ key, declared: true, value: key === TRIM ? 12000 : null, secret: false, set: key === TRIM ? set : false })) }
      }
      return { key: request.key, daemon_restart: false }
    },
  }
  const fields = harness.load(path.join(harness.src, 'components/SettingsFields.ts'), { imports: { '../daemon': daemon } })
  let saver = null
  const module = harness.load(path.join(harness.src, 'components/SettingsLimits.tsx'), {
    level: 'admin',
    globals: { Number, String, Array, Error, Promise, Object, Set, JSON },
    imports: {
      react, 'react/jsx-runtime': jsx,
      './CouldNotRead': { CouldNotRead: () => null },
      './Reading': { Reading: () => null },
      '../reachable': { useTimesReached: () => 0 },
      './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: save => { saver = save; return () => {} } }) },
      './SettingsFields': fields,
      './Switch': { default: () => null },
      './RestartNotice': { default: () => null },
    },
  })
  return { mounted: mount(module.default, {}), sent, save: () => saver() }
}

const trimRow = tree => nodes(tree).find(node => node.type === 'input' && String(node.props.value) === '12000')

async function main() {
  const unset = limits(false)
  let tree = await unset.mounted.settle()
  assert.ok(trimRow(tree), 'the control failed: the limit did not show the value the daemon gave')
  assert.ok(textOf(tree).includes(DEFAULT_SAID), 'a limit nobody set reads as if it were the value in force: ' + textOf(tree).slice(0, 400))
  console.log('PASS unset: the limit nobody set says it is the default and that a model can override it')

  const set = limits(true)
  tree = await set.mounted.settle()
  assert.ok(!textOf(tree).includes(DEFAULT_SAID), 'a limit someone set is called the default')
  console.log('PASS set: a limit written in a layer is not called the default')

  const changed = limits(false)
  tree = await changed.mounted.settle()
  const input = trimRow(tree)
  input.props.onChange({ target: { value: '5000' } })
  tree = await changed.mounted.settle()
  await changed.save()
  tree = await changed.mounted.settle()
  assert.ok(changed.sent.some(request => request.type === 'setting.set' && request.key === TRIM), 'the control failed: the save did not write the limit')
  assert.ok(!textOf(tree).includes(DEFAULT_SAID), 'a limit just saved is still called the default')
  console.log('PASS saved: once saved, the limit is no longer called the default')
}

main().catch(err => {
  console.error(err)
  process.exit(1)
})
