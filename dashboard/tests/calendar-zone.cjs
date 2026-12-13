const assert = require('node:assert/strict')
const path = require('node:path')
const harness = require('./harness.cjs')
const { react, jsx, nodes, textOf, mount } = require('./render.cjs')

const offset = new Date(Date.UTC(2026, 9, 14, 15, 0)).getTimezoneOffset()
assert.notEqual(offset, 0, 'this check needs a local zone that is not UTC; run it with TZ=America/Denver')

const RealDate = Date
const pinned = Date.UTC(2026, 9, 14, 15, 0)
globalThis.Date = class extends RealDate {
  constructor(...given) {
    if (given.length === 0) super(pinned)
    else super(...given)
  }
  static now() {
    return pinned
  }
}
assert.equal(new Date().getTime(), pinned, 'the control failed: the clock is not pinned to the day of the entry this check draws')

const globals = {
  window: { setTimeout, clearTimeout, setInterval: () => 0, clearInterval() {}, addEventListener() {}, removeEventListener() {}, matchMedia: () => ({ matches: false }) },
  document: { addEventListener() {}, removeEventListener() {}, activeElement: null },
  Date, Math, Map, Set, JSON, Number, String, Promise, Object, Array, Error, Intl,
}
const startsAt = pinned / 1000
const theDay = new Date(startsAt * 1000).toISOString().slice(0, 10)
const occurrence = { event_id: 7, starts_at: startsAt, ends_at: startsAt + 3600, all_day: false, title: 'Standup', location: '', notes: '', color: '#3b82f6', repeat: 'never' }
const daemon = {
  reply: async () => ({}),
  store: async (which, action) => (action === 'between' ? { occurrences: [occurrence] } : action === 'get' ? { event: occurrence } : {}),
  watch: () => () => {},
}
const load = file => harness.load(path.join(harness.src, file), { level: 'admin', globals, imports: { react, 'react/jsx-runtime': jsx, './decideAsk': harness.placeholders(path.join(harness.src, 'components/decideAsk.ts'), { usePageGrantsForTheSession: () => true, usePageLevel: () => 'admin' }), '../daemon': daemon, './daemon': daemon, '../reachable': { useTimesReached: () => 0 }, '../submitOnce': { useSubmitOnce: () => work => () => work() } } })

;(async () => {
  const wrong = []
  const schedule = mount(load('components/Schedule.tsx').default, {})
  let tree = await schedule.settle()
  const chip = nodes(tree).find(node => node.props?.className === 'ev')
  if (!chip || !textOf(chip).includes('9a MDT')) wrong.push('a calendar entry\'s time does not say its zone: ' + (chip ? textOf(chip) : 'no entry drawn'))
  const day = mount(load('components/DayPanel.tsx').default, { date: theDay, heading: 'Wednesday', events: [{ id: 7, occurrenceAt: startsAt, date: theDay, allDay: false, time: '09:00', endTime: '10:00', title: 'Standup', location: '', notes: '', color: '', remind: '', repeat: 'never' }], onSave: async () => true, onDelete: async () => true, refused: null, onClose() {} })
  tree = await day.settle()
  if (!textOf(tree).includes('9:00 AM to 10:00 AM MDT')) wrong.push('a day\'s entry does not say the zone of its times: ' + textOf(tree).slice(0, 200))
  nodes(tree).find(node => node.type === 'button' && textOf(node).includes('Standup')).props.onClick()
  tree = await day.settle()
  const starts = nodes(tree).find(node => node.type === 'label' && node.props.htmlFor === 'ev-start')
  if (!starts || !textOf(starts).includes('MDT')) wrong.push('the Starts field does not say the zone the time is typed in: ' + (starts ? textOf(starts) : 'no Starts field'))
  if (!/Ends 10:00 AM MDT/.test(textOf(tree))) wrong.push('the end of an entry does not say its zone: ' + textOf(tree).slice(0, 400))
  const reminder = await mount(load('components/ReminderAsk.tsx').default, { reminder: { eventId: 7, occurrence: startsAt, title: 'Standup', location: '', notes: '', startsAt, snoozeLead: null }, waiting: 0, refused: null, onConfirm() {}, onIgnore() {}, onSnooze() {} }).settle()
  if (!textOf(reminder).includes('Starts at 09:00 MDT')) wrong.push('a reminder does not say the zone of the time it names: ' + textOf(reminder))
  assert.deepEqual(wrong, [], wrong.join('\n'))
  console.log('calendar times name their zone (MDT under a local offset of ' + offset + ' minutes): the month view, a day\'s entries, the Starts and Ends fields and a reminder')
})().catch(error => {
  console.error(error.message)
  process.exitCode = 1
})
