process.env.TZ = 'UTC'
const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

assert.equal(new Date(Date.UTC(2026, 9, 14, 12, 0)).getTimezoneOffset(), 0, 'the control failed: this check runs the browser in UTC')

const OPERATOR_ZONE = 'America/Denver'
const inDenver = at => Object.fromEntries(new Intl.DateTimeFormat('en-US', { timeZone: OPERATOR_ZONE, year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' }).formatToParts(new Date(at * 1000)).map(part => [part.type, part.value]))
const RealDate = Date
const INSTANTS = [
  ['an ordinary afternoon', Date.UTC(2026, 9, 14, 18, 0)],
  ['the evening of the last day of a month in the operator\'s zone, already the first of the next month in the browser\'s, whose grid holds no day of the month before', Date.UTC(2026, 10, 1, 2, 15)],
]
let now, theDay, evening, occurrence
function pin(instant) {
  const fixed = instant
  globalThis.Date = class extends RealDate {
    constructor(...given) {
      if (given.length === 0) super(fixed)
      else super(...given)
    }
    static now() {
      return fixed
    }
  }
  now = Math.floor(Date.now() / 1000)
  const today = inDenver(now)
  theDay = today.year + '-' + today.month + '-' + today.day
  evening = denverAt(theDay, '18:30')
  occurrence = { event_id: 7, starts_at: evening, ends_at: evening + 3600, all_day: false, title: 'Standup', location: '', notes: '', color: '#3b82f6', repeat: 'never' }
}
const denverAt = (date, time) => {
  const [y, m, d] = date.split('-').map(Number)
  const [h, mi] = time.split(':').map(Number)
  for (let at = Date.UTC(y, m - 1, d, h, mi) / 1000 - 14 * 3600; at <= Date.UTC(y, m - 1, d, h, mi) / 1000 + 14 * 3600; at += 900) {
    const seen = inDenver(at)
    if (seen.year + '-' + seen.month + '-' + seen.day === date && seen.hour + ':' + seen.minute === time) return at
  }
  throw new Error('no ' + time + ' on ' + date + ' in ' + OPERATOR_ZONE)
}

function calendar(zone, inEffect = '', failing = false) {
  const created = []
  const daemon = {
    reply: async message => {
      if (message.type !== 'settings') return {}
      if (failing) throw new Error('the daemon did not answer')
      return { settings: [{ key: 'operator.time_zone', value: zone, secret: false, held: false, set: zone.length > 0, ...(inEffect.length > 0 ? { in_effect: inEffect } : {}) }] }
    },
    store: async (which, action, args) => {
      if (action === 'create') { created.push(args); return { id: 9 } }
      return action === 'between' ? { occurrences: [occurrence] } : action === 'get' ? { event: occurrence } : {}
    },
    watch: () => () => {},
  }
  const globals = {
    window: { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, addEventListener() {}, removeEventListener() {}, matchMedia: () => ({ matches: false }) },
    document: { addEventListener() {}, removeEventListener() {}, activeElement: null },
    Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, Error, Intl,
  }
  const load = file => harness.load(path.join(harness.src, file), { level: 'admin', globals, imports: { react, 'react/jsx-runtime': jsx, '../daemon': daemon, './daemon': daemon, './decideAsk': harness.placeholders(path.join(harness.src, 'components/decideAsk.ts'), { usePageGrantsForTheSession: () => true, usePageLevel: () => 'admin' }) } })
  return { created, load }
}

async function check() {
  const wrong = []
  const set = calendar(OPERATOR_ZONE)
  const schedule = mount(set.load('components/Schedule.tsx').default, {})
  let tree = await schedule.settle()
  tree = await schedule.settle()
  const chip = nodes(tree).find(node => node.props?.className === 'ev')
  if (!chip || !textOf(chip).includes('6:30p MDT') && !textOf(chip).includes('6:30p MST')) wrong.push('an event at 18:30 in the operator\'s zone is not drawn at 18:30 there under a browser in UTC: ' + (chip ? textOf(chip) : 'no entry drawn'))
  if (textOf(tree).includes("this browser's zone")) wrong.push('a page with the operator\'s zone set says it uses the browser\'s')
  const cell = nodes(tree).find(node => node.props?.role === 'gridcell' && nodes(node).some(one => one.props?.className === 'ev'))
  if (!cell) wrong.push('the event is drawn on no day')
  else {
    cell.props.onClick()
    tree = await schedule.settle()
    const add = nodes(tree).find(node => node.type === 'button' && textOf(node).includes('Add event'))
    if (!add) wrong.push('no day panel opened')
    else {
      add.props.onClick()
      tree = await schedule.settle()
      const starts = nodes(tree).find(node => node.type === 'label' && node.props.htmlFor === 'ev-start')
      if (!starts || !/M[DS]T/.test(textOf(starts))) wrong.push('the Starts field does not name the operator\'s zone: ' + (starts ? textOf(starts) : 'no Starts field'))
      nodes(tree).find(node => node.props?.id === 'ev-title').props.onChange({ target: { value: 'Made here' } })
      tree = await schedule.settle()
      const save = nodes(tree).filter(node => node.type === 'button' && textOf(node).trim() === 'Save').pop()
      await save.props.onClick()
      await schedule.settle()
      const made = set.created[0]
      if (!made) wrong.push('the page made no event')
      else {
        if (made.starts_at !== denverAt(theDay, '09:00')) wrong.push('a 09:00 event made on the page is not stored at 09:00 ' + OPERATOR_ZONE + ': starts_at ' + made.starts_at + ', 09:00 there is ' + denverAt(theDay, '09:00'))
        if (made.zone !== OPERATOR_ZONE) wrong.push('a page-made event is not sent with the operator\'s zone: ' + made.zone)
      }
    }
  }
  const reminder = mount(set.load('components/ReminderAsk.tsx').default, { reminder: { eventId: 7, occurrence: evening, title: 'Standup', location: '', startsAt: evening, snoozeLead: null, madeBy: null }, waiting: 0, refused: null, onConfirm() {}, onIgnore() {}, onSnooze() {} })
  await reminder.settle()
  const said = textOf(await reminder.settle())
  if (!/Starts at 18:30 M[DS]T/.test(said)) wrong.push('a reminder does not name 18:30 in the operator\'s zone: ' + said)

  const unset = calendar('')
  const fallback = mount(unset.load('components/Schedule.tsx').default, {})
  await fallback.settle()
  const told = textOf(await fallback.settle())
  if (!told.includes("this browser's zone")) wrong.push('a calendar with no operator zone set does not say it uses the browser\'s zone: ' + told.slice(0, 200))
  const unsetChip = nodes(await fallback.settle()).find(node => node.props?.className === 'ev')
  if (!unsetChip || !textOf(unsetChip).includes('UTC')) wrong.push('the control failed: with no operator zone the calendar does not use the browser\'s: ' + (unsetChip ? textOf(unsetChip) : 'no entry'))

  const machine = calendar('', 'Asia/Tokyo')
  const served = mount(machine.load('components/Schedule.tsx').default, {})
  await served.settle()
  const servedTree = await served.settle()
  if (!textOf(servedTree).includes('the zone Resolute is using, Asia/Tokyo')) wrong.push('a calendar with no zone chosen does not use or name the zone the daemon uses: ' + textOf(servedTree).slice(0, 200))
  const servedChip = nodes(servedTree).find(node => node.props?.className === 'ev')
  if (!servedChip || !/GMT\+9|JST/.test(textOf(servedChip))) wrong.push('an event is not drawn in the zone the daemon uses when none is chosen: ' + (servedChip ? textOf(servedChip) : 'no entry'))

  const offsetOnly = calendar('', 'UTC-05:00')
  const fixed = mount(offsetOnly.load('components/Schedule.tsx').default, {})
  await fixed.settle()
  const fixedChip = nodes(await fixed.settle()).find(node => node.props?.className === 'ev')
  if (!fixedChip || !textOf(fixedChip).includes('GMT-5')) wrong.push('an old fixed offset in effect is not the zone the calendar draws in: ' + (fixedChip ? textOf(fixedChip) : 'no entry'))

  const misspelled = calendar('America/Denvr', 'Asia/Tokyo')
  const typo = mount(misspelled.load('components/Schedule.tsx').default, {})
  await typo.settle()
  const typoChip = nodes(await typo.settle()).find(node => node.props?.className === 'ev')
  if (!typoChip || !/GMT\+9|JST/.test(textOf(typoChip))) wrong.push('a setting the daemon could not use outranks the zone the daemon uses: ' + (typoChip ? textOf(typoChip) : 'no entry'))

  const unread = calendar(OPERATOR_ZONE, '', true)
  const blind = mount(unread.load('components/Schedule.tsx').default, {})
  await blind.settle()
  let blindTree = await blind.settle()
  if (!textOf(blindTree).includes('could not be read')) wrong.push('a calendar whose zone could not be read says nothing about it: ' + textOf(blindTree).slice(0, 200))
  if (textOf(blindTree).includes('No time zone is set')) wrong.push('a time zone that could not be read is told as not set')
  const blindCell = nodes(blindTree).find(node => node.props?.role === 'gridcell')
  blindCell.props.onClick()
  blindTree = await blind.settle()
  const blindAdd = nodes(blindTree).find(node => node.type === 'button' && textOf(node).includes('Add event'))
  blindAdd.props.onClick()
  blindTree = await blind.settle()
  nodes(blindTree).find(node => node.props?.id === 'ev-title').props.onChange({ target: { value: 'Made blind' } })
  blindTree = await blind.settle()
  await nodes(blindTree).filter(node => node.type === 'button' && textOf(node).trim() === 'Save').pop().props.onClick()
  await blind.settle()
  if (unread.created.length > 0) wrong.push('an event was saved in the browser\'s zone while the operator\'s zone could not be read: ' + JSON.stringify(unread.created[0]))

  return wrong
}

;(async () => {
  const wrong = []
  for (const [said, instant] of INSTANTS) {
    pin(instant)
    assert.equal(Date.now(), instant, 'the control failed: the clock is not pinned to ' + new RealDate(instant).toISOString())
    assert.equal(new Date().getTime(), instant, 'the control failed: a new Date is not the pinned instant ' + new RealDate(instant).toISOString())
    wrong.push(...(await check()).map(one => new RealDate(instant).toISOString() + ' (' + said + '): ' + one))
  }
  globalThis.Date = RealDate
  assert.deepEqual(wrong, [], wrong.join('\n'))
  console.log('PASS operatorzone: with no zone chosen the calendar uses and names the zone the daemon uses, and a zone it could not read saves nothing; under a browser in UTC with the operator zone ' + OPERATOR_ZONE + ', an 18:30 event there is drawn at 18:30 and a reminder names 18:30, a page-made 09:00 event is stored at 09:00 there with that zone, and with no zone set the calendar says it uses the browser\'s')
})().catch(error => {
  console.error(error.message)
  process.exitCode = 1
})
