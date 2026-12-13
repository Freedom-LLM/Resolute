const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, textOf, mount, button, classed } = require('./render.cjs')

const sent = []
const order = []
let actRefused = null
let waitingNow = []
let waitingRefused = null
const LISTED = {
  canaries: [
    {
      canary_id: 'c_live', name: 'j_train', session_id: 's_live', job: 'j_train', target_type: 'job', target: 'j_train',
      rules: ['runtime_over=3600', 'process_exit'], state: 'active', stopped_by: null, reason: null,
      last_sample: { at: '10:00:00Z', metrics: { runtime_sec: 75 } },
      alerts: [{ at: '10:00:00Z', alert: 'runtime_over', alert_value: 'runtime_sec=75', seen: false }],
    },
    {
      canary_id: 'c_left', name: 'j_left', session_id: 's_gone', job: 'j_left', target_type: 'job', target: 'j_left',
      rules: ['runtime_over=60'], state: 'ended', stopped_by: null, reason: null, last_sample: null, alerts: [],
    },
    {
      canary_id: 'c_parked', name: 'build_watch', session_id: 's_parked', job: null, target_type: 'file', target: 'build.log',
      rules: ['runtime_over=60'], state: 'active', session_live: false, stopped_by: null, reason: null, last_sample: null, alerts: [],
    },
  ],
  unreadable: [],
}

const daemon = {
  reply: async request => {
    sent.push(request)
    if (request.type === 'canaries') return LISTED
    if (request.type === 'canary.act') {
      order.push('act ' + request.action)
      if (actRefused !== null) throw new Error(actRefused)
      return { done: 'Job `j_train` is being stopped; its canary sees it end and tells its session.' }
    }
    if (request.type === 'waiting') {
      if (waitingRefused !== null) throw new Error(waitingRefused)
      return { waiting: waitingNow }
    }
    return {}
  },
  watch: () => () => {},
}

let level = 'write'
function load() {
  return harness.load(path.join(harness.src, 'components/Canaries.tsx'), {
    level: () => level,
    globals: { String, Array, JSON, Promise, Object, Number, document: { addEventListener() {}, removeEventListener() {} } },
    imports: { react, 'react/jsx-runtime': jsx, '../daemon': daemon, '../reachable': { useTimesReached: () => 0 } },
  })
}

function inRow(tree, name, label) {
  const row = classed(tree, 'plugs__row').concat(classed(tree, 'plugs__row--off')).find(node => textOf(node).includes(name))
  assert.ok(row, 'no row shows the canary ' + name)
  return button(row, label)
}

function ruleBody(styles, selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  const found = new RegExp('(^|\\n|,)\\s*' + escaped + '\\s*(,[^{]*)?\\{([^}]*)\\}').exec(styles)
  return found ? found[3] : null
}

function fitsAPhone() {
  const styles = require('node:fs').readFileSync(path.join(harness.src, 'styles.css'), 'utf8')
  const wanted = [
    ['.confirm__actions', /flex-wrap:\s*wrap/, 'the Stop question\'s two buttons, each naming a session id, stay on one line and run past a phone\'s edge'],
    ['.confirm__actions .btn', /overflow-wrap:\s*anywhere/, 'a button naming a session id cannot break, so it is wider than a phone'],
    ['.confirm__actions .btn', /flex:\s*0 1 auto|flex-shrink:\s*1/, 'a button naming a session id keeps its whole width and cannot shrink to a phone'],
    ['.plugs__desc', /overflow-wrap:\s*anywhere/, 'a canary\'s long target (a path or an address) runs past a phone\'s edge'],
    ['.plugs__why', /overflow-wrap:\s*anywhere/, 'why a canary stopped, naming a path, runs past a phone\'s edge'],
    ['.plugs__tools .chip', /overflow-wrap:\s*anywhere/, 'an alert chip with a long value runs past a phone\'s edge'],
  ]
  const missing = wanted.filter(([selector, rule]) => !rule.test(ruleBody(styles, selector) ?? '')).map(([selector, , why]) => selector + ': ' + why)
  assert.deepEqual(missing, [], 'At phone width the Canaries view does not fit:\n' + missing.join('\n'))
  console.log('PASS phonewidth: the Canaries view and its Stop question break long ids, targets and alert values instead of running past a phone\'s edge')
}

async function stopping(module) {
  const watchedBy = (refusal = null) => ({
    watching: null,
    onWatch: async session => {
      order.push('watch ' + session)
      await new Promise(resolve => setImmediate(resolve))
      if (refusal !== null) throw new Error(refusal)
      order.push('watched ' + session)
    },
  })
  order.length = 0
  let page = mount(module.default, watchedBy())
  let tree = await page.settle()
  button(tree, 'Stop the job').props.onClick()
  tree = await page.settle()
  assert.deepEqual(order, ['watch s_live', 'watched s_live', 'act stop_job'], 'Stop from the Canaries view did not take the watch on the canary\'s session before acting: ' + JSON.stringify(order))
  assert.ok(!textOf(tree).includes('Continue?'), 'a page watching no session was asked before Stop: ' + textOf(tree))
  assert.ok(textOf(tree).includes('is being stopped') && textOf(tree).includes('now watches session s_live'), 'the owner is not told what stopping did and that the page now watches its session: ' + textOf(tree))
  console.log('PASS watchfirst: Stop takes the watch on the canary\'s session before it sends canary.act, and says the page now watches it')

  order.length = 0
  page = mount(module.default, { watching: 's_live', onWatch: async session => { order.push('watch ' + session) } })
  tree = await page.settle()
  inRow(tree, 'j_train', 'Stop the canary').props.onClick()
  tree = await page.settle()
  assert.deepEqual(order, ['act stop'], 'a page already watching the session took the watch again: ' + JSON.stringify(order))
  assert.ok(!textOf(tree).includes('Continue?'), 'a page already watching the canary\'s session was asked before Stop: ' + textOf(tree))

  order.length = 0
  page = mount(module.default, { watching: 's_other', onWatch: watchedBy().onWatch })
  tree = await page.settle()
  inRow(tree, 'j_train', 'Stop the job').props.onClick()
  tree = await page.settle()
  const asked = textOf(tree)
  assert.deepEqual(order, [], 'Stop from a page watching another session acted before asking: ' + JSON.stringify(order))
  assert.ok(asked.includes('Stopping this job opens session s_live and leaves session s_other.'), 'a page watching another session is not asked before Stop moves it: ' + asked)
  button(tree, 'Stay on session s_other').props.onClick()
  tree = await page.settle()
  assert.deepEqual(order, [], 'staying on the session still stopped something: ' + JSON.stringify(order))
  assert.ok(!textOf(tree).includes('Continue?'), 'the question stays up after the operator chose to stay')
  inRow(tree, 'j_train', 'Stop the job').props.onClick()
  tree = await page.settle()
  button(tree, 'Open session s_live and stop').props.onClick()
  tree = await page.settle()
  assert.deepEqual(order, ['watch s_live', 'watched s_live', 'act stop_job'], 'a Stop the operator confirmed did not take the watch before acting: ' + JSON.stringify(order))
  console.log('PASS asksfirst: Stop from a page watching another session asks first, does nothing if told to stay, and takes the watch then acts once confirmed; a page watching nothing or the same session is not asked')

  for (const watching of [null, 's_other', 's_gone']) {
    order.length = 0
    page = mount(module.default, { watching, onWatch: watchedBy().onWatch })
    tree = await page.settle()
    inRow(tree, 'j_left', 'Stop the canary').props.onClick()
    tree = await page.settle()
    assert.deepEqual(order, ['act stop'], 'Stop on a canary whose session has ended tried to open that session first, which cannot be done, from a page watching ' + watching + ': ' + JSON.stringify(order))
    assert.ok(!textOf(tree).includes('Continue?'), 'Stop on a canary whose session has ended asked before leaving the session on screen, though it opens nothing: ' + textOf(tree))
    assert.ok(!textOf(tree).includes('now watches session'), 'Stop on a canary whose session has ended says the page now watches that session: ' + textOf(tree))
  }
  for (const watching of [null, 's_other']) {
    order.length = 0
    page = mount(module.default, { watching, onWatch: watchedBy().onWatch })
    tree = await page.settle()
    inRow(tree, 'build_watch', 'Stop the canary').props.onClick()
    tree = await page.settle()
    assert.deepEqual(order, ['act stop'], 'Stop on a canary whose session the daemon says is not live opened that session first, which resumes it only to stop the canary, from a page watching ' + watching + ': ' + JSON.stringify(order))
    assert.ok(!textOf(tree).includes('Continue?'), 'Stop on a canary whose session is not live asked before leaving the session on screen, though it opens nothing: ' + textOf(tree))
    assert.ok(!textOf(tree).includes('now watches session'), 'Stop on a canary whose session is not live says the page now watches that session: ' + textOf(tree))
  }
  console.log('PASS parkedstop: Stop on a canary whose session is not live is sent straight away, without resuming the session or asking')
  console.log('PASS endedstop: Stop on a canary whose session has ended is sent straight away, without opening the session or asking, from a page watching nothing, another session or that one')

  order.length = 0
  const unwatched = 'The session s_live could not be opened here.'
  page = mount(module.default, watchedBy(unwatched))
  tree = await page.settle()
  inRow(tree, 'j_train', 'Stop the canary').props.onClick()
  tree = await page.settle()
  assert.deepEqual(order, ['watch s_live'], 'a Stop whose watch was refused still sent canary.act: ' + JSON.stringify(order))
  assert.ok(textOf(tree).includes(unwatched) && textOf(tree).includes('nothing was stopped'), 'a refused watch is not shown with its reason: ' + textOf(tree))

  order.length = 0
  actRefused = 'This page is not watching that session, so it cannot act on it or read what is in it.'
  page = mount(module.default, { watching: 's_live', onWatch: async () => {} })
  tree = await page.settle()
  button(tree, 'Stop the job').props.onClick()
  tree = await page.settle()
  actRefused = null
  assert.ok(textOf(tree).includes('This page is not watching that session'), 'a daemon refusal of Stop is not shown: ' + textOf(tree))
  console.log('PASS stoprefused: a watch the daemon refused sends no Stop, and a Stop the daemon refused is shown with its reason')
}

async function main() {
  const module = load()
  fitsAPhone()
  await stopping(module)
  const page = mount(module.default, { watching: 's_live', onWatch: async () => {} })
  let tree = await page.settle()
  const shown = textOf(tree)
  for (const said of ['j_train', 's_live', 'runtime_over=3600', 'runtime_sec=75', 'not yet seen', module.ENDED_SAID]) {
    assert.ok(shown.includes(said), 'the Canaries view does not show ' + JSON.stringify(said) + ': ' + shown)
  }
  button(tree, 'Stop the job').props.onClick()
  tree = await page.settle()
  assert.ok(sent.some(request => request.type === 'canary.act' && request.canary_id === 'c_live' && request.action === 'stop_job'), 'stopping the job sent nothing the daemon acts on: ' + JSON.stringify(sent))
  assert.ok(textOf(tree).includes('is being stopped'), 'the owner is not told what stopping the job did: ' + textOf(tree))
  button(tree, 'Mark seen').props.onClick()
  tree = await page.settle()
  const marked = sent.find(request => request.type === 'canary.act' && request.action === 'seen')
  assert.ok(marked && marked.through === '10:00:00Z', 'Mark seen did not say which alert the owner was shown: ' + JSON.stringify(marked))
  assert.ok(sent.filter(request => request.type === 'canaries').length >= 3, 'the view did not read the canaries again after acting: ' + JSON.stringify(sent))

  level = 'read'
  const watched = await mount(module.default, { watching: 's_live', onWatch: async () => {} }).settle()
  assert.throws(() => button(watched, 'Stop the job').props.onClick(), /disabled/, 'a page at read can stop a job')

  const waiting = module.waitingCanaryAlerts({ waiting: [
    { kind: 'permission', session_id: 's_live', request: {} },
    { kind: 'canary', canary_id: 'c_live', name: 'j_train', session_id: 's_live', job: 'j_train', at: '10:00:00Z', alert: 'runtime_over', alert_value: 'runtime_sec=75', more: 2, what_to_do: 'On the dashboard, Canaries shows it.' },
  ] })
  assert.equal(waiting.length, 1, 'a question was taken for a canary alert, or the alert was dropped: ' + JSON.stringify(waiting))
  let opened = 0
  waitingNow = [{ kind: 'canary', canary_id: 'c_live', name: 'j_train', session_id: 's_live', job: 'j_train', at: '10:00:00Z', alert: 'runtime_over', alert_value: 'runtime_sec=75', more: 2, what_to_do: 'On the dashboard, Canaries shows it.' }]
  const noticeProps = { open: false, onOpen: () => { opened += 1 } }
  const noticed = mount(module.CanaryAlertsWaiting, noticeProps)
  const notice = await noticed.settle()
  const told = textOf(notice)
  for (const said of ['j_train', 's_live', '10:00:00Z', 'runtime_over', '2 earlier alert', 'Canaries shows it']) {
    assert.ok(told.includes(said), 'the window that opened does not say ' + JSON.stringify(said) + ': ' + told)
  }
  button(notice, 'Open Canaries').props.onClick()
  assert.equal(opened, 1, 'Open Canaries does not open the view')
  noticeProps.open = true
  assert.equal(textOf(await noticed.settle()), '', 'the notice stays over the Canaries view')
  waitingNow = []
  noticeProps.open = false
  assert.ok(!textOf(await noticed.settle()).includes('j_train'), 'alerts the owner marked seen in the view are shown again when it closes')
  waitingRefused = 'the daemon is busy'
  noticeProps.open = true
  await noticed.settle()
  noticeProps.open = false
  const refusedNotice = textOf(await noticed.settle())
  assert.ok(refusedNotice.includes('Canary alerts not read') && refusedNotice.includes('the daemon is busy'), 'a waiting read that failed is shown as no alerts: ' + refusedNotice)
  for (const request of sent.slice(0, 2)) console.log('SENT ' + JSON.stringify(request))
  console.log('PASS canaries: the Canaries view shows each canary, its rules, last sample, alerts and an ended session, stops a job at write and not at read, and a window that opens names the alert and how to act')
}
main().catch(error => { console.error(error); process.exitCode = 1 })
