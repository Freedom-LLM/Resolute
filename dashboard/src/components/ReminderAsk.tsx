import { PageActionButton } from './PageActions'
import { useEffect, useRef } from 'react'
import { useSubmitOnce } from '../submitOnce'
import { browserZone, wallClockAt, writtenBySaid, zoneAt, zoneTheBrowserReads } from './schedule'
import { useOperatorZone } from '../operatorZone'
import { markedHidden } from '../hiddenMarks'
import { plural } from '../plural'

export type Reminder = {
  eventId: number
  occurrence: number
  title: string
  location: string
  firesAt: number
  startsAt: number
  snoozeLead: number | null
  madeBy: string | null
}

export const ANSWERS = ['confirm', 'ignore', 'snooze'] as const

export type Answer = (typeof ANSWERS)[number]

export const LEADS: { seconds: number; reading: string }[] = [
  { seconds: 86400, reading: 'a day' },
  { seconds: 7200, reading: 'two hours' },
  { seconds: 3600, reading: 'an hour' },
  { seconds: 1800, reading: 'thirty minutes' },
  { seconds: 900, reading: 'fifteen minutes' },
  { seconds: 600, reading: 'ten minutes' },
  { seconds: 300, reading: 'five minutes' },
]

export function leadReading(seconds: number): string {
  const known = LEADS.find((rung) => rung.seconds === seconds)
  if (known !== undefined) return known.reading
  const some = (count: number, unit: string) => String(count) + ' ' + unit + (count === 1 ? '' : 's')
  if (seconds % 3600 === 0) return some(seconds / 3600, 'hour')
  return some(Math.round(seconds / 60), 'minute')
}

export function asReminder(raw: unknown): Reminder {
  const row = raw as Record<string, unknown>
  const lead = row.snooze_lead
  const starts = Number(row.starts_at ?? 0)
  return {
    eventId: Number(row.event_id ?? 0),
    occurrence: starts,
    title: String(row.title ?? ''),
    location: String(row.location ?? ''),
    firesAt: Number(row.fires_at ?? 0),
    startsAt: starts,
    snoozeLead: typeof lead === 'number' ? lead : null,
    madeBy: typeof row.made_by_session === 'string' ? row.made_by_session : null,
  }
}

function whenItStarts(startsAt: number, zone: string): string {
  return wallClockAt(startsAt, zone).time + ' ' + zoneAt(new Date(startsAt * 1000), zone)
}

function howLong(startsAt: number): string {
  const away = Math.round((startsAt * 1000 - Date.now()) / 1000)
  const inSome = (count: number, unit: string) => 'in ' + String(count) + ' ' + unit + (count === 1 ? '' : 's')
  if (away <= 0) return 'now'
  if (away < 3600) return inSome(Math.max(1, Math.round(away / 60)), 'minute')
  if (away < 86400) return inSome(Math.round(away / 3600), 'hour')
  return inSome(Math.round(away / 86400), 'day')
}

export default function ReminderAsk({
  reminder,
  waiting,
  refused,
  onConfirm,
  onIgnore,
  onSnooze,
}: {
  reminder: Reminder
  waiting: number
  refused: string | null
  onConfirm: () => unknown
  onIgnore: () => unknown
  onSnooze: () => unknown
}) {
  const first = useRef<HTMLButtonElement>(null)
  const onceAnswer = useSubmitOnce()
  const operator = useOperatorZone()
  const zone = zoneTheBrowserReads(operator.inEffect) || zoneTheBrowserReads(operator.zone) || browserZone()

  useEffect(() => {
    first.current?.focus()
  }, [reminder.eventId, reminder.occurrence])

  return (
    <section className="reminder" role="alert" aria-labelledby="reminder-title">
      <h3 className="reminder__title" id="reminder-title">
        {markedHidden(reminder.title)}
      </h3>
      {writtenBySaid(reminder.madeBy) === null ? null : <p className="reminder__by">{writtenBySaid(reminder.madeBy)}.</p>}
      <p className="reminder__when">
        Starts at {whenItStarts(reminder.startsAt, zone)}, {howLong(reminder.startsAt)}.
      </p>
      {reminder.location.length > 0 ? (
        <p className="reminder__where">{markedHidden(reminder.location)}</p>
      ) : null}

      <div className="reminder__actions">
        <PageActionButton type="button" className="btn btn--primary" ref={first} onClick={onceAnswer(onConfirm)}>
          Confirm
        </PageActionButton>
        {reminder.snoozeLead === null ? null : (
          <PageActionButton type="button" className="btn" onClick={onceAnswer(onSnooze)}>
            Snooze to {leadReading(reminder.snoozeLead)} before
          </PageActionButton>
        )}
        <PageActionButton type="button" className="btn" onClick={onceAnswer(onIgnore)}>
          Ignore
        </PageActionButton>
      </div>

      {waiting > 0 ? (
        <p className="reminder__where">
          {`${plural(waiting, 'more reminder', 'more reminders')} waiting.`}
        </p>
      ) : null}

      {refused === null ? null : (
        <p className="reminder__refused" role="status">
          {refused}
        </p>
      )}
    </section>
  )
}
