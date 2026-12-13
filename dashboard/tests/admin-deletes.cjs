const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, mount, nodes, textOf, button } = require('./render.cjs')

async function library(level, categories) {
  const asked = []
  let prompts = [{ id: 7, name: 'Kept prompt', category: 'General', description: 'A kept row', icon: 'spark', body: 'Keep this text.', color: '', favorite: false, uses: 0, version: 'v1' }]
  const daemon = harness.placeholders(path.join(harness.src, 'daemon.ts'), {
    DaemonError: Error,
    devices: async () => ({ paired: [], waiting: [], this_page: { device: 'd_test', level } }),
    thisDevice: () => 'd_test',
    watch: () => () => {},
    store: async (which, action, args = {}) => {
      asked.push({ which, action, args })
      if (action === 'list') return { prompts }
      if (action === 'categories') return { categories: [{ name: 'General', count: 1 }] }
      if (action === 'delete') { prompts = []; return { deleted: args.id } }
      if (action === 'category.delete') return { cleared: 1, deleted_prompts: 0 }
      throw new Error('Unexpected store action ' + action)
    },
  })
  const window = { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {} }
  const module = harness.load(path.join(harness.src, 'components/Library.tsx'), {
    globals: { window, document: { addEventListener() {}, removeEventListener() {}, activeElement: null } },
    imports: { react, 'react/jsx-runtime': jsx, 'react-dom': { createPortal: node => node }, '../daemon': daemon, './daemon': daemon, '../reachable': { useTimesReached: () => 0 } },
  })
  const shown = mount(module.default, { onUse() {} })
  let tree = await shown.settle()
  if (categories) button(tree, 'Categories').props.onClick()
  else {
    const edit = nodes(tree).find(node => node.props?.['aria-label'] === 'Edit Kept prompt')
    assert.ok(edit, 'The control prompt was not rendered')
    edit.props.onClick()
  }
  tree = await shown.settle()
  assert.ok(nodes(tree).some(node => /^h[1-6]$/.test(node.type) && textOf(node).includes(categories ? 'Categories' : 'Edit prompt')), 'The expected editor did not open')
  const deletes = nodes(tree).filter(node => node.type === 'button' && (/^Delete/.test(textOf(node).trim()) || /^Delete/.test(node.props?.['aria-label'] ?? '')))
  if (level !== 'admin') {
    assert.ok(deletes.every(node => node.props.disabled === true), level + ' can delete ' + (categories ? 'a category' : 'a prompt') + ' from the page')
    assert.equal(asked.filter(row => row.action.endsWith('delete')).length, 0)
  } else {
    assert.ok(deletes.some(node => !node.props.disabled), 'Admin has no delete control')
  }
  console.log('PASS ' + level + ' ' + (categories ? 'categories' : 'prompts'))
}
async function editor(level, kind) {
  const event = { id: 7, date: [2040, '02', '20'].join('-'), allDay: false, time: '09:00', endTime: '10:00', title: 'Kept event', location: '', notes: '', color: '', remind: '', repeat: 'never', version: 'v1' }
  const automation = { id: 7, name: 'Kept automation', icon: 'spark', description: '', cron: '0 9 * * *', reading: '09:00 UTC', nextFires: [], instructions: 'Keep this task.', color: '', mode: '', notify: 'dashboard', destination: '', enabled: true, version: 'v1' }
  const asked = []
  const daemon = harness.placeholders(path.join(harness.src, 'daemon.ts'), {
    DaemonError: Error,
    devices: async () => ({ this_page: { device: 'd_test', level }, paired: [], waiting: [] }),
    thisDevice: () => 'd_test', watch: () => () => {},
    reply: async () => ({ modes: [], models: [], providers: [], agents: [], platforms: [] }),
    store: async (which, action, args = {}) => {
      asked.push({ which, action, args })
      if (which === 'notes' && action === 'list') return { notes: [{ title: 'Kept note', folder: '', modified: 1791300000, path: '/tmp/kept/Kept note.md' }] }
      if (which === 'notes' && action === 'folders') return { folders: [] }
      if (which === 'notes' && action === 'read') return { title: 'Kept note', folder: '', version: 'v1', body: 'Keep this text.' }
      if (action === 'deliveries') return { deliveries: [] }
      throw new Error('Unexpected store read ' + which + ' ' + action)
    },
  })
  const window = { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, requestAnimationFrame() {}, matchMedia: () => ({ matches: false }), addEventListener() {}, removeEventListener() {}, innerHeight: 900, innerWidth: 1200 }
  const names = { notes: 'Notes', events: 'DayPanel', automations: 'AutomationEditor', sessions: 'SessionMenu' }
  const props = kind === 'notes' ? { onDirty() {}, onCloseOverlay() {} }
    : kind === 'events' ? { date: event.date, heading: 'Monday', events: [event], known: [event], refused: null, onSave: async () => true, onDelete: async () => true, onClose() {} }
    : kind === 'automations' ? { automation, onSave: async () => {}, onCancel() {}, onDelete() {} }
    : { session: { id: 's_kept', label: 'Kept session', named: '', directory: '', running: false, pinned: false }, onViewLog() {}, onChanged() {}, onRemoved() {} }
  const module = harness.load(path.join(harness.src, 'components/' + names[kind] + '.tsx'), {
    globals: { window, document: { addEventListener() {}, removeEventListener() {}, activeElement: null } },
    imports: { react, 'react/jsx-runtime': jsx, 'react-dom': { createPortal: node => node }, '../daemon': daemon, './daemon': daemon, '../reachable': { useTimesReached: () => 0 } },
  })
  const shown = mount(module.default, props)
  let tree = await shown.settle()
  if (kind === 'notes' || kind === 'events') {
    const wanted = kind === 'notes' ? 'Kept note' : 'Kept event'
    const open = nodes(tree).find(node => node.type === 'button' && textOf(node).includes(wanted))
    assert.ok(open, 'The ' + kind + ' fixture was not rendered: ' + textOf(tree))
    open.props.onClick()
    tree = await shown.settle()
    assert.ok(nodes(tree).some(node => node.type === 'input' && node.props.value === wanted), 'The ' + kind + ' editor did not open: ' + textOf(tree))
  } else if (kind === 'sessions') {
    const open = nodes(tree).find(node => node.type === 'button' && node.props['aria-haspopup'] === 'menu')
    assert.ok(open, 'The session menu did not render')
    open.props.onClick()
    tree = await shown.settle()
    assert.ok(nodes(tree).some(node => node.props.role === 'menu'), 'The session menu did not open')
  } else {
    assert.ok(nodes(tree).some(node => node.type === 'input' && node.props.value === automation.name), 'The automation editor did not render')
  }
  const deletes = nodes(tree).filter(node => node.type === 'button' && /^Delete/.test(textOf(node).trim()))
  if (level !== 'admin') assert.ok(deletes.every(node => node.props.disabled === true), level + ' can delete ' + kind + ' from the page')
  else assert.ok(deletes.some(node => !node.props.disabled), 'Admin has no ' + kind + ' delete control')
  console.log('PASS ' + level + ' ' + kind)
}
const level = process.argv[2] ?? 'write'
const kind = process.argv[3] ?? 'prompts'
const run = kind === 'prompts' || kind === 'categories' ? library(level, kind === 'categories') : editor(level, kind)
run.catch(error => { console.error(error); process.exitCode = 1 })
