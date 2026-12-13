import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { ChevronIcon } from './Icons'
import { tileStyle } from './PromptColors'
import DayPanel from './DayPanel'
import { BROWSER_ZONE_SAID, browserZone, calendarZone, machineZoneSaid, zoneTheBrowserReads, epochIn, wallClockAt, wallClockExists, writtenBySaid, zoneOn } from './schedule'
import { useOperatorZone, ZONE_UNREAD_SAID } from '../operatorZone'
import { markedHidden } from '../hiddenMarks'
import { store } from '../daemon'
import { listIn } from '../answered'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { carried } from '../carry'
import { PageCard, PageEmpty, PageFrame, counted } from './PageFrame'

export type CalendarEvent = {
  id: number
  occurrenceAt?: number
  date: string
  allDay: boolean
  time: string
  endTime: string
  title: string
  location: string
  notes: string
  color: string
  remind: string
  remindAsRead?: string
  repeat: string
  isRepeat?: boolean
  version?: string
  madeBy?: string | null
}

const WEEKDAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat']

function pad(n: number): string {
  return n < 10 ? '0' + n : String(n)
}

function asOccurrence(raw: unknown, zone: string): CalendarEvent {
  const row = raw as Record<string, unknown>
  const starts = wallClockAt(Number(row.starts_at ?? 0), zone)
  const ends = wallClockAt(Number(row.ends_at ?? 0), zone)
  const lead = row.reminder_secs
  return {
    id: Number(row.event_id ?? 0),
    occurrenceAt: Number(row.starts_at ?? 0),
    date: starts.date,
    allDay: row.all_day === true,
    time: starts.time,
    endTime: ends.time,
    title: String(row.title ?? ''),
    location: String(row.location ?? ''),
    notes: String(row.notes ?? ''),
    color: String(row.color ?? ''),
    remind: typeof lead === 'number' ? String(Math.round(lead / 60)) : '',
    remindAsRead: typeof lead === 'number' ? String(Math.round(lead / 60)) : '',
    repeat: String(row.repeat ?? 'never'),
    isRepeat: row.is_repeat === true,
    version: row.version === undefined ? undefined : String(row.version),
    madeBy: typeof row.made_by_session === 'string' ? row.made_by_session : null,
  }
}

export function calendarDraftProblem(value: CalendarEvent, zone: string = calendarZone()): string | null {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value.date)) return 'Date is invalid.'
  const [year, month, day] = value.date.split('-').map(Number)
  const date = new Date(year, month - 1, day)
  if (date.getFullYear() !== year || date.getMonth() !== month - 1 || date.getDate() !== day) return 'Date does not exist.'
  if (!value.allDay) {
    for (const [field, time] of [['Start time', value.time], ['End time', value.endTime]]) {
      if (!/^(?:[01]\d|2[0-3]):[0-5]\d$/.test(time)) return field + ' must be 00:00 to 23:59.'
      if (!wallClockExists(value.date, time, zone)) return field + ' does not exist on this date in this time zone.'
    }
    if (value.endTime < value.time) return 'End time is before Start time.'
  }
  if (value.remind !== '' && (!/^\d+$/.test(value.remind) || !Number.isSafeInteger(Number(value.remind)))) return 'Reminder must be whole minutes.'
  return null
}

function epochOf(date: string, time: string, zone: string): number {
  return Math.floor(epochIn(date, time, zone))
}

function key(date: Date): string {
  return date.getFullYear() + '-' + pad(date.getMonth() + 1) + '-' + pad(date.getDate())
}

function shifted(from: Date, days: number): Date {
  const out = new Date(from)
  out.setDate(out.getDate() + days)
  return out
}

function clock(time: string): string {
  const [h, m] = time.split(':')
  const hour = Number(h)
  const suffix = hour < 12 ? 'a' : 'p'
  const twelve = hour % 12 === 0 ? 12 : hour % 12
  return m === '00' ? twelve + suffix : twelve + ':' + m + suffix
}

export function thisPagesZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone ?? ''
  } catch {
    return ''
  }
}

export default function Schedule() {
  const [today, setToday] = useState(() => new Date())
  const [chosen, setView] = useState<{ year: number; month: number } | null>(null)
  const todayInTheZone = wallClockAt(Math.floor(today.getTime() / 1000), calendarZone())
  const view = chosen ?? { year: todayInTheZone.year, month: todayInTheZone.month - 1 }

  useEffect(() => {
    const timer = window.setInterval(() => {
      setToday((held) => {
        const next = new Date()
        const dayOf = (at: Date) => wallClockAt(Math.floor(at.getTime() / 1000), calendarZone()).date
        return dayOf(next) === dayOf(held) ? held : next
      })
    }, 60_000)
    return () => window.clearInterval(timer)
  }, [])

  const [held, setEvents] = useState<{ month: string; rows: unknown[] } | null>(null)
  const viewed = view.year + '-' + view.month
  const read = held !== null && held.month === viewed
  const [selected, setSelected] = useState<string | null>(null)
  const [actionFailed, setFailed] = useState<string | null>(null)
  const [readFailed, setReadFailed] = useState<string | null>(null)
  const [picking, setPicking] = useState(false)
  const [pickedYear, setPickedYear] = useState(String(view.year))
  const operator = useOperatorZone()
  const zone = zoneTheBrowserReads(operator.inEffect) || zoneTheBrowserReads(operator.zone) || browserZone()
  const events = useMemo(() => (held?.rows ?? []).map((row) => asOccurrence(row, zone)), [held, zone])
  const failed = actionFailed ?? readFailed

  const showing = useRef(0)
  const reload = useCallback(async () => {
    const mine = showing.current + 1
    showing.current = mine
    const from = Math.floor(Date.UTC(view.year, view.month - 1, 1) / 1000)
    const to = Math.floor(Date.UTC(view.year, view.month + 2, 1) / 1000)
    const shown = await store('schedule', 'between', { from, to })
    if (mine !== showing.current) return
    const rows = listIn(shown, 'occurrences', 'events on these dates')
    setEvents({ month: view.year + '-' + view.month, rows })
  }, [view.year, view.month])

  const refresh = useCallback(
    () =>
      reload()
        .then(() => setReadFailed(null))
        .catch((err: unknown) => setReadFailed(err instanceof Error ? err.message : String(err))),
    [reload],
  )

  const reached = useTimesReached()
  const changed = useTimesChanged('schedule')
  const carry = useCallback(
    (work: Promise<unknown>): Promise<boolean> => carried(work, reload, setFailed, setReadFailed),
    [reload],
  )

  useEffect(() => {
    void refresh()
  }, [refresh, reached, changed])

  const byDay = useMemo(() => {
    const map = new Map<string, CalendarEvent[]>()
    events.forEach((event) => {
      const list = map.get(event.date) ?? []
      list.push(event)
      map.set(event.date, list)
    })
    map.forEach((list) => list.sort((a, b) => a.time.localeCompare(b.time)))
    return map
  }, [events])

  const cells = useMemo(() => {
    const first = new Date(view.year, view.month, 1)
    const start = new Date(view.year, view.month, 1 - first.getDay())
    return Array.from({ length: 42 }, (_, index) => shifted(start, index))
  }, [view])

  const label = new Date(view.year, view.month, 1).toLocaleDateString(undefined, {
    month: 'long',
    year: 'numeric',
  })

  function step(delta: number) {
    setView((current) => {
      const from = current ?? view
      const next = new Date(from.year, from.month + delta, 1)
      return { year: next.getFullYear(), month: next.getMonth() }
    })
  }

  const todayHere = wallClockAt(Math.floor(today.getTime() / 1000), zone)
  const onToday = view.year === todayHere.year && view.month === todayHere.month - 1

  const selectedDate = selected ? new Date(selected + 'T00:00:00') : null
  const selectedHeading = selectedDate
    ? selectedDate.toLocaleDateString(undefined, {
        weekday: 'long',
        month: 'long',
        day: 'numeric',
      })
    : ''

  async function anchorOf(value: CalendarEvent): Promise<number> {
    const held = await store('schedule', 'get', { id: value.id })
    const starts = Number(held.starts_at ?? 0)
    if (starts <= 0) {
      throw new Error(
        'The series could not be read. Nothing was saved.',
      )
    }
    return starts
  }

  function saveEvent(value: CalendarEvent): Promise<boolean> {
    if (operator.failed) { setFailed(ZONE_UNREAD_SAID); return Promise.resolve(false) }
    if (!operator.read) { setFailed('The time zone is still being read; save again in a moment. Nothing was saved.'); return Promise.resolve(false) }
    const problem = calendarDraftProblem(value, zone)
    if (problem) { setFailed(problem); return Promise.resolve(false) }
    const typed = epochOf(value.date, value.allDay ? '00:00' : value.time, zone)
    const ends = value.allDay
      ? typed + 86400
      : epochOf(value.date, value.endTime || value.time, zone)
    const lead = value.remind.trim()
    const leadWasChanged = value.id <= 0 || value.remindAsRead === undefined || lead !== value.remindAsRead
    const rest = {
      title: value.title,
      location: value.location,
      notes: value.notes,
      color: value.color,
      duration_secs: ends - typed,
      all_day: value.allDay,
      repeat: value.repeat,
      zone,
      ...(lead.length > 0 && leadWasChanged ? { reminder_secs: Number(lead) * 60 } : {}),
    }
    return carry(
      (async () => {
        if (value.id <= 0) {
          return store('schedule', 'create', { starts_at: typed, ...rest })
        }
        const held = Math.floor(Number(value.occurrenceAt ?? 0) / 60) * 60
        if (value.isRepeat && typed !== held) {
          throw new Error(
            'Open the first date to move the series. Nothing was saved.',
          )
        }
        const starts = value.isRepeat ? await anchorOf(value) : typed
        return store('schedule', 'update', { id: value.id, starts_at: starts, ...rest, ...(value.version === undefined ? {} : { version: value.version }) })
      })(),
    )
  }

  const todayCount = read ? (byDay.get(todayHere.date) ?? []).length : null
  return (
    <PageFrame
      label="Schedule at a glance"
      stripe={false}
      stat={counted(todayCount)}
      statSaid="today"
      heading={read ? `${events.length.toLocaleString()} in ${label}` : 'Schedule'}
      line="Events you and your sessions keep; a reminder is raised before each one that asks for it."
    >
    <PageCard title="Calendar">
    <div className="cal">
      <div className="cal__main">
      {operator.failed ? (
        <p className="hint cal__zone" role="note">
          {ZONE_UNREAD_SAID}
        </p>
      ) : operator.read && operator.zone.length === 0 ? (
        <p className="hint cal__zone" role="note">
          {operator.inEffect.length > 0 ? machineZoneSaid(operator.inEffect) : BROWSER_ZONE_SAID}
        </p>
      ) : null}
      {failed !== null ? (
        <p className="rail__empty">{failed}</p>
      ) : read ? null : (
        <p className="rail__empty" role="status">Reading the calendar.</p>
      )}
      {failed === null && read && events.length === 0 ? (
        <PageEmpty>
          <p className="hint" role="status">No events.</p>
        </PageEmpty>
      ) : null}
      <div className="cal__bar">
        <h3 className="cal__month">
          <button
            type="button"
            className="cal__monthPick"
            aria-expanded={picking}
            aria-label={`${label}: choose a month and year`}
            onClick={() => {
              setPickedYear(String(view.year))
              setPicking(!picking)
            }}
          >
            {label}
          </button>
        </h3>
        {picking ? (
          <div className="cal__picker" role="dialog" aria-label="Choose a month and year">
            <input
              type="number"
              className="field cal__pickYear"
              aria-label="Year"
              value={pickedYear}
              onChange={(event) => setPickedYear(event.target.value)}
            />
            <div className="cal__pickMonths">
              {Array.from({ length: 12 }, (_, month) => (
                <button
                  key={month}
                  type="button"
                  className={month === view.month && Number(pickedYear) === view.year ? 'btn btn--primary' : 'btn'}
                  onClick={() => {
                    const year = Math.trunc(Number(pickedYear))
                    if (!Number.isFinite(year) || year < 1 || year > 9999) return
                    setView({ year, month })
                    setPicking(false)
                  }}
                >
                  {new Date(2000, month, 1).toLocaleDateString(undefined, { month: 'short' })}
                </button>
              ))}
            </div>
          </div>
        ) : null}

        <div className="cal__nav">
          <button
            type="button"
            className="iconBtn cal__step"
            aria-label="Previous month"
            onClick={() => step(-1)}
          >
            <ChevronIcon className="cal__prev" />
          </button>
          <button
            type="button"
            className="iconBtn cal__step"
            aria-label="Next month"
            onClick={() => step(1)}
          >
            <ChevronIcon className="cal__next" />
          </button>
        </div>

        <button
          type="button"
          className="btn"
          disabled={onToday}
          onClick={() => setView({ year: todayHere.year, month: todayHere.month - 1 })}
        >
          Today
        </button>
      </div>

      <div className="cal__grid" role="grid" aria-label={label}>
        {WEEKDAYS.map((day) => (
          <div key={day} className="cal__head" role="columnheader">
            {day}
          </div>
        ))}

        {cells.map((date) => {
          const id = key(date)
          const outside = date.getMonth() !== view.month
          const isToday = id === todayHere.date
          const list = byDay.get(id) ?? []
          const shown = list.slice(0, 3)
          const hidden = list.length - shown.length

          return (
            <div
              key={id}
              role="gridcell"
              tabIndex={0}
              className={
                'cal__day' +
                (outside ? ' cal__day--outside' : '') +
                (isToday ? ' cal__day--today' : '') +
                (id === selected ? ' cal__day--picked' : '')
              }
              onClick={() => setSelected(id)}
              onKeyDown={(event) => {
                if (event.key === 'Enter' || event.key === ' ') {
                  event.preventDefault()
                  setSelected(id)
                }
              }}
            >
              <span className="cal__date">{date.getDate()}</span>

              <div className="cal__events">
                {shown.map((event) => (
                  <span
                    key={event.id}
                    className="ev"
                    style={tileStyle(event.color)}
                    title={clock(event.time) + ' ' + zoneOn(event.date, event.time, zone) + ' ' + markedHidden(event.title) + (writtenBySaid(event.madeBy) === null ? '' : ' (' + writtenBySaid(event.madeBy) + ')')}
                    data-written-by={event.madeBy ?? undefined}
                  >
                    <span className="ev__time">{clock(event.time) + ' ' + zoneOn(event.date, event.time, zone)}</span>
                    {event.madeBy ? <span className="ev__by">by a session</span> : null}
                    <span className="ev__title">{markedHidden(event.title)}</span>
                  </span>
                ))}
                {hidden > 0 ? <span className="cal__more">{hidden} more</span> : null}
              </div>
            </div>
          )
        })}
      </div>
      </div>

      {selected ? (
        <DayPanel
          date={selected}
          heading={selectedHeading}
          events={read ? (byDay.get(selected) ?? []) : null}
          known={read ? events : null}
          refused={failed}
          onSave={saveEvent}
          onDelete={(id, version) => carry(store('schedule', 'delete', { id, ...(version === undefined ? {} : { version }) }))}
          onClose={() => setSelected(null)}
          zone={zone}
        />
      ) : null}
    </div>
    </PageCard>
    </PageFrame>
  )
}
