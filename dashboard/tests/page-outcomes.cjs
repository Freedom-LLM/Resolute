const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount, button } = require('./render.cjs')

const globals = {
  window: { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, addEventListener() {}, removeEventListener() {}, matchMedia: () => ({ matches: false }) },
  document: { addEventListener() {}, removeEventListener() {}, activeElement: null },
  Date, Intl, Math, Map, Set, JSON, Number, String, Promise, Object, Array,
}
const child = type => props => ({ type, props })
function load(file, daemon, extra = {}) {
  return harness.load(path.join(harness.src, 'components', file + '.tsx'), {
    level: 'admin', globals,
    imports: {
      react, 'react/jsx-runtime': jsx,
      '../daemon': harness.placeholders(path.join(harness.src, 'daemon.ts'), daemon),
      '../reachable': { useTimesReached: () => 0 },
      '../changes': { useTimesChanged: () => 0 },
      './PageActions': harness.placeholders(path.join(harness.src, 'components/PageActions.tsx'), {
        PageActionScope: props => props.children,
        PageActionButton: child('button'),
      }),
      ...extra,
    },
  })
}

async function canaries() {
  for (const action of ['stop', 'seen', 'stop_job']) {
    let acted = false
    const module = load('Canaries', {
      reply: async request => {
        if (request.type === 'canaries') {
          if (acted) throw new Error('list unavailable')
          return { canaries: [{ canary_id: 'c_watch', name: 'Watch', session_id: 's_watch', state: 'active', job: 'job', alerts: [{ alert: 'runtime_over', seen: false }] }] }
        }
        assert.equal(request.action, action)
        acted = true
        return { done: 'Action kept.' }
      },
    })
    const page = mount(module.default, { watching: 's_watch', onWatch: async () => {} })
    let tree = await page.settle()
    const labels = { stop: 'Stop the canary', seen: 'Mark seen', stop_job: 'Stop the job' }
    button(tree, labels[action]).props.onClick()
    tree = await page.settle()
    assert.ok(textOf(tree).includes('Action kept.'), action + ' lost its result after failed listing: ' + textOf(tree))
    assert.ok(textOf(tree).includes('list unavailable'))
  }
}

async function schedule() {
  const operator = { read: false, failed: false, zone: '', inEffect: '' }
  const writes = []
  const module = load('Schedule', {
    store: async (which, action, args) => {
      if (action === 'between') return { occurrences: [] }
      writes.push({ action, args })
      return { id: 1 }
    },
  }, {
    '../operatorZone': { useOperatorZone: () => operator, ZONE_UNREAD_SAID: 'Zone unread.' },
    './DayPanel': { default: child('day-panel') },
  })
  const page = mount(module.default, {})
  let tree = await page.settle()
  nodes(tree).find(node => node.props.role === 'gridcell').props.onClick()
  tree = await page.settle()
  const panel = nodes(tree).find(node => node.type === 'day-panel')
  const event = { id: 0, date: panel.props.date, allDay: false, time: '12:00', endTime: '13:00', title: 'Check', location: '', notes: '', color: '', repeat: 'never', remind: '' }
  assert.equal(await panel.props.onSave(event), false)
  tree = await page.settle()
  assert.equal(writes.length, 0, 'an unread operator zone allowed a write')
  assert.ok(textOf(tree).includes('Nothing was saved.') || nodes(tree).some(node => String(node.props.refused).includes('Nothing was saved.')))
  operator.read = true
  operator.zone = 'UTC'
  tree = await page.settle()
  assert.equal(await nodes(tree).find(node => node.type === 'day-panel').props.onSave(event), true)
  assert.equal(writes.length, 1)
  assert.equal(writes[0].args.zone, 'UTC')
}

async function automations() {
  for (const action of ['save', 'toggle', 'delete']) {
    let refused = false
    const module = load('Automations', {
      store: async (which, called) => {
        if (called === 'list') return { automations: [{ id: 1, name: 'Check', enabled: false, cron: '* * * * *', instructions: 'Check', next_fires: [] }] }
        if (called === 'runs') return { runs: [] }
        if (refused) throw new Error('Action refused.')
        return {}
      },
    }, {
      './AutomationEditor': { default: child('automation-editor') },
      './Switch': { default: child('switch') },
      './MagneticCard': { default: props => props.children },
      '../submitOnce': { useSubmitOnce: () => work => () => work() },
    })
    const page = mount(module.default, {})
    let tree = await page.settle()
    const edit = () => nodes(tree).find(node => node.props['aria-label'] === 'Edit Check').props.onClick()
    edit()
    tree = await page.settle()
    await nodes(tree).find(node => node.type === 'automation-editor').props.onDelete(1)
    tree = await page.settle()
    assert.ok(textOf(tree).includes('Automation removed.'))
    refused = true
    if (action === 'toggle') {
      await nodes(tree).find(node => node.type === 'switch').props.onChange(true)
    } else {
      edit()
      tree = await page.settle()
      const editor = nodes(tree).find(node => node.type === 'automation-editor')
      if (action === 'delete') await editor.props.onDelete(1)
      else await editor.props.onSave(editor.props.automation)
    }
    tree = await page.settle()
    if (action !== 'toggle') {
      assert.equal(nodes(tree).find(node => node.type === 'automation-editor').props.refused, 'Action refused.')
      nodes(tree).find(node => node.type === 'automation-editor').props.onCancel()
      tree = await page.settle()
    }
    assert.ok(!textOf(tree).includes('Automation removed.'), action + ' retained a previous deletion result')
    assert.ok(textOf(tree).includes('Action refused.'))
  }
}

async function control() {
  let failed = true
  let notify
  const module = load('TakeControl', {
    reply: async () => { if (failed) throw new Error('status unavailable'); return { in_control: 'terminal' } },
    watch: listener => { notify = listener; return () => {} },
    call: async () => [],
  }, {
    './decideAsk': harness.placeholders(path.join(harness.src, 'components/decideAsk.ts'), { usePageLevel: () => 'admin' }),
  })
  const page = mount(module.default, { session: 's_watch' })
  let tree = await page.settle()
  assert.ok(textOf(tree).includes('Who controls this session could not be read: status unavailable'))
  failed = false
  notify({ type: 'attached', session_id: 's_watch' })
  tree = await page.settle()
  assert.ok(!textOf(tree).includes('could not be read'))
  assert.ok(textOf(tree).includes('A terminal on this machine is in control'))
}

async function main() {
  const cases = { canaries, schedule, automations, control }
  for (const name of process.argv[2] ? [process.argv[2]] : Object.keys(cases)) {
    await cases[name]()
    console.log('PASS ' + name)
  }
}
main().catch(err => { console.error(err); process.exitCode = 1 })
