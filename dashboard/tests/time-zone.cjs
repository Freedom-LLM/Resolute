const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

const ZONE = 'operator.time_zone'
const OLD = 'operator.utc_offset'

function panel(held) {
  const sent = []
  const daemon = {
    reply: async request => {
      sent.push(request)
      if (request.type === 'settings') {
        return { settings: request.keys.map(key => ({ key, declared: true, value: held[key] ?? (key === OLD ? 'UTC+00:00' : null), secret: false, set: key in held })) }
      }
      return { key: request.key, daemon_restart: false }
    },
  }
  const fields = harness.load(path.join(harness.src, 'components/SettingsFields.ts'), { imports: { '../daemon': daemon } })
  let saver = null
  const module = harness.load(path.join(harness.src, 'components/SettingsTimeZone.tsx'), {
    level: 'admin',
    globals: { Number, String, Array, Error, Promise, Object, Set, JSON, Intl },
    imports: {
      react, 'react/jsx-runtime': jsx,
      './CouldNotRead': { CouldNotRead: () => null },
      './Reading': { Reading: () => null },
      '../reachable': { useTimesReached: () => 0 },
      './SettingsDraft': { useDraft: () => ({ markDirty() {}, register: save => { saver = save; return () => {} } }) },
      './SettingsFields': fields,
      './RestartNotice': { default: () => null },
    },
  })
  return { mounted: mount(module.default, {}), sent, save: () => saver(), module }
}

const picker = tree => nodes(tree).find(node => node.type === 'select')
const offered = tree => nodes(picker(tree)).filter(node => node.type === 'option').map(node => String(node.props.value))

async function main() {
  const old = panel({ [OLD]: 'UTC+05:30' })
  let tree = await old.mounted.settle()
  assert.ok(picker(tree), 'the control failed: no time zone list was drawn')
  const values = offered(tree)
  assert.ok(values.includes('America/Denver') && values.includes('Europe/London'), 'the list offers no named zones: ' + values.slice(0, 5))
  assert.ok(!values.some(value => /^UTC[+-]/.test(value)), 'the list offers offsets, which are wrong half the year')
  assert.equal(values[0], '', 'the first choice is not the machine\'s own zone')
  assert.ok(textOf(tree).includes('UTC+05:30, a fixed offset that does not follow daylight saving'), 'an old offset in use is not said: ' + textOf(tree).slice(0, 300))
  console.log('PASS old offset: named zones only, the machine zone first, the old offset said')

  picker(tree).props.onChange({ target: { value: 'America/Denver' } })
  tree = await old.mounted.settle()
  assert.ok(!textOf(tree).includes('a fixed offset'), 'the old-offset notice stays after a named zone is chosen')
  await old.save()
  const write = old.sent.find(request => request.type === 'setting.set')
  assert.ok(write && write.key === ZONE && write.value === 'America/Denver', 'the save did not write the named zone: ' + JSON.stringify(old.sent))
  console.log('PASS save: a chosen zone is written as operator.time_zone')

  const fresh = panel({})
  tree = await fresh.mounted.settle()
  assert.equal(picker(tree).props.value, '', 'a home with no zone written does not show the machine zone as chosen')
  assert.ok(!textOf(tree).includes('a fixed offset'), 'the built-in default offset, which the daemon does not use, is said to be in use: ' + textOf(tree).slice(0, 300))
  await fresh.save()
  assert.ok(!fresh.sent.some(request => request.type === 'setting.set'), 'a fresh home wrote a zone nobody chose')
  console.log('PASS fresh: the unwritten default offset is not said to be in use')

  const leaving = panel({ [OLD]: 'UTC-06:00' })
  tree = await leaving.mounted.settle()
  assert.notEqual(picker(tree).props.value, '', 'the machine zone is shown as chosen while an old offset is in use')
  await leaving.save()
  assert.ok(!leaving.sent.some(request => request.type === 'setting.set'), 'an old offset left alone was written over')
  picker(tree).props.onChange({ target: { value: '' } })
  tree = await leaving.mounted.settle()
  assert.ok(!textOf(tree).includes('a fixed offset'), 'the old-offset notice stays after the machine zone is chosen')
  await leaving.save()
  const cleared = leaving.sent.find(request => request.type === 'setting.set')
  assert.ok(cleared && cleared.key === ZONE && cleared.value === '', 'choosing the machine zone over an old offset saved nothing: ' + JSON.stringify(leaving.sent))
  console.log('PASS machine zone: choosing it over an old offset is a change that is saved')

  const unknown = panel({ [ZONE]: 'Etc/Unlisted' })
  tree = await unknown.mounted.settle()
  assert.equal(picker(tree).props.value, 'Etc/Unlisted', 'a zone the daemon holds is not shown as chosen')
  assert.ok(offered(tree).includes('Etc/Unlisted'), 'a zone the browser does not list is dropped from the list, so the page shows another')
  await unknown.save()
  assert.ok(!unknown.sent.some(request => request.type === 'setting.set'), 'a save with nothing changed wrote the zone again')
  console.log('PASS held: the daemon\'s zone is shown and not rewritten')
}

main().catch(err => { console.error(err); process.exit(1) })
