const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, mount } = require('./render.cjs')

const ZONE = 'operator.time_zone'
const OLD = 'operator.utc_offset'

function panel(held, saving) {
  const sent = []
  const daemon = {
    reply: async request => {
      sent.push(request)
      if (request.type === 'settings') {
        return { settings: request.keys.map(key => ({ key, declared: true, value: held[key] ?? null, secret: false, set: key in held })) }
      }
      return saving(request)
    },
  }
  const fields = harness.load(path.join(harness.src, 'components/SettingsFields.ts'), { imports: { '../daemon': daemon } })
  let saver = null
  let pending = null
  const module = harness.load(path.join(harness.src, 'components/SettingsTimeZone.tsx'), {
    level: 'admin',
    globals: { Number, String, Array, Error, Promise, Object, Set, JSON, Intl },
    imports: {
      react, 'react/jsx-runtime': jsx,
      './CouldNotRead': { CouldNotRead: () => null },
      './Reading': { Reading: () => null },
      '../reachable': { useTimesReached: () => 0 },
      './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: (save, waiting) => { saver = save; pending = waiting; return () => {} } }) },
      './SettingsFields': fields,
      './RestartNotice': { default: () => null },
    },
  })
  return { mounted: mount(module.default, {}), sent, save: () => saver(), pending: () => pending() }
}

const picker = tree => nodes(tree).find(node => node.type === 'select')

async function main() {
  const held = { [OLD]: 'UTC+05:30' }
  const half = panel(held, async request => {
    held[request.key] = request.value
    throw new Error('The time zone was saved, but the old offset `operator.utc_offset` could not be removed from config.toml: denied')
  })
  let tree = await half.mounted.settle()
  picker(tree).props.onChange({ target: { value: 'America/Denver' } })
  tree = await half.mounted.settle()
  assert.ok(half.pending(), 'the control failed: a chosen zone is not a pending change')
  const said = await half.save().then(() => '', err => err.message)
  assert.ok(said.includes('The time zone was saved, but'), 'the daemon\'s own words were not passed on: ' + said)
  assert.ok(!half.pending(), 'a zone the daemon saved is still shown as an unsaved change after it said the old offset could not be removed')
  console.log('PASS saved, but: a zone the daemon kept is not left pending')

  const refusedHeld = {}
  const refused = panel(refusedHeld, async () => {
    throw new Error('`operator.time_zone = Mars/Olympus` is not a time zone. Nothing was saved.')
  })
  tree = await refused.mounted.settle()
  picker(tree).props.onChange({ target: { value: 'America/Denver' } })
  tree = await refused.mounted.settle()
  await refused.save().catch(() => {})
  assert.ok(refused.pending(), 'the control failed: a zone the daemon refused and did not keep is no longer pending')
  console.log('PASS refused: a zone the daemon did not keep stays pending')
}

main().catch(err => { console.error(err); process.exit(1) })
