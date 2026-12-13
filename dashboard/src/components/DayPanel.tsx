import { PageActionButton } from './PageActions'
import { usePageGrantsForTheSession } from './decideAsk'
import { useRef, useState } from 'react'
import { CloseIcon, PlusIcon } from './Icons'
import { PROMPT_COLORS, glyphInkFor } from './PromptColors'
import type { CalendarEvent } from './Schedule'
import { writtenBySaid, zoneOn } from './schedule'
import { markedHidden } from '../hiddenMarks'
import { useSubmitOnce } from '../submitOnce'
import ConfirmAction from './ConfirmAction'
import { saidUnderneath, underneath } from '../underneath'
import { plural } from '../plural'

const TITLE_MAX = 80

const REMINDERS = [
  { id: '', label: 'No reminder' },
  { id: '5', label: '5 minutes before' },
  { id: '10', label: '10 minutes before' },
  { id: '15', label: '15 minutes before' },
  { id: '30', label: '30 minutes before' },
  { id: '60', label: '1 hour before' },
  { id: '120', label: '2 hours before' },
  { id: '1440', label: '1 day before' },
]

const REPEATS = [
  { id: 'never', label: 'Does not repeat' },
  { id: 'daily', label: 'Every day' },
  { id: 'weekly', label: 'Every week' },
  { id: 'monthly', label: 'Every month' },
  { id: 'yearly', label: 'Every year' },
]

const STEP = 15

const DURATIONS = [15, 30, 45, 60, 90, 120, 180, 240]

const CUSTOM = '__custom__'

function minutesOf(time: string): number {
  const [h, m] = time.split(':')
  const minutes = Number(h) * 60 + Number(m)
  return Number.isFinite(minutes) ? minutes : 0
}

function timeOf(minutes: number): string {
  const capped = Math.max(0, Math.min(23 * 60 + 59, minutes))
  const h = Math.floor(capped / 60)
  const m = capped % 60
  return (h < 10 ? '0' + h : String(h)) + ':' + (m < 10 ? '0' + m : String(m))
}

function durationLabel(minutes: number): string {
  if (minutes < 60) return minutes + ' min'
  const h = Math.floor(minutes / 60)
  const m = minutes % 60
  const hours = h + ' hr'
  return m === 0 ? hours : hours + ' ' + m + ' min'
}

const SLOTS = Array.from({ length: (24 * 60) / STEP }, (_, index) => timeOf(index * STEP))

function clock(time: string): string {
  const [h, m] = time.split(':')
  const hour = Number(h)
  const suffix = hour < 12 ? 'AM' : 'PM'
  const twelve = hour % 12 === 0 ? 12 : hour % 12
  return twelve + ':' + m + ' ' + suffix
}

function blank(date: string): CalendarEvent {
  return {
    id: 0,
    date,
    allDay: false,
    time: '09:00',
    endTime: '10:00',
    title: '',
    location: '',
    notes: '',
    color: PROMPT_COLORS[0].hex,
    remind: '30',
    repeat: 'never',
  }
}

export default function DayPanel({
  date,
  heading,
  events: read,
  known = null,
  onSave,
  refused,
  onDelete,
  onClose,
  zone,
}: {
  zone?: string
  date: string
  heading: string
  events: CalendarEvent[] | null
  known?: CalendarEvent[] | null
  onSave: (event: CalendarEvent) => Promise<boolean>
  onDelete: (id: number, version?: string) => Promise<boolean>
  refused?: string | null
  onClose: () => void
}) {
  const canDelete = usePageGrantsForTheSession()
  const [confirming, setConfirming] = useState(false)
  const events = read ?? []
  const [draft, setDraft] = useState<CalendarEvent | null>(null)
  const drafting = useRef(0)
  const onceSave = useSubmitOnce()
  const onceDelete = useSubmitOnce()
  const [customStart, setCustomStart] = useState(false)
  const [customEnd, setCustomEnd] = useState(false)

  const held = underneath(draft, known)
  const notice = saidUnderneath(
      'event',
      held,
    'Event deleted or moved somewhere else. Saving will not restore it; copy what you need.',
  )
  const span = draft ? minutesOf(draft.endTime) - minutesOf(draft.time) : 0

  function moveStart(next: string) {
    setDraft((current) =>
      current
        ? {
            ...current,
            time: next,
            endTime: timeOf(
              minutesOf(next) + Math.max(STEP, minutesOf(current.endTime) - minutesOf(current.time)),
            ),
          }
        : current,
    )
  }

  function openDraft(value: CalendarEvent) {
    drafting.current += 1
    setCustomStart(!SLOTS.includes(value.time))
    setCustomEnd(!DURATIONS.includes(minutesOf(value.endTime) - minutesOf(value.time)))
    setDraft(value)
  }

  function closeDraft() {
    drafting.current += 1
    setCustomStart(false)
    setCustomEnd(false)
    setDraft(null)
  }

  function set<K extends keyof CalendarEvent>(field: K, value: CalendarEvent[K]) {
    setDraft((current) => (current ? { ...current, [field]: value } : current))
  }

  const ready = draft !== null && draft.title.trim().length > 0

  return (
    <aside className="day">
      <header className="day__bar">
        <h3 className="day__title">{heading}</h3>
        <button type="button" className="iconBtn" aria-label="Close day" onClick={onClose}>
          <CloseIcon />
        </button>
      </header>

      {draft === null ? (
        <>
          <div className="day__list">
            {events.map((event) => (
              <button
                key={event.id}
                type="button"
                className="dayEv"
                onClick={() => openDraft(event)}
              >
                <span
                  className="dayEv__stripe"
                  style={{ background: event.color }}
                  aria-hidden
                />
                <span className="dayEv__text">
                  <span className="dayEv__title">{markedHidden(event.title)}</span>
                  <span className="dayEv__when">
                    {event.allDay
                      ? 'All day'
                      : clock(event.time) + ' to ' + clock(event.endTime) + ' ' + zoneOn(event.date, event.time, zone)}
                    {event.location ? ', ' + markedHidden(event.location) : ''}
                  </span>
                  {writtenBySaid(event.madeBy) === null ? null : <span className="dayEv__by">{writtenBySaid(event.madeBy)}.</span>}
                </span>
              </button>
            ))}

            {read === null ? (
              refused ? null : <p className="day__empty">Reading the calendar.</p>
            ) : events.length === 0 ? (
              <p className="day__empty">Nothing scheduled.</p>
            ) : null}
          </div>

          <div className="day__foot">
            <button
              type="button"
              className="btn btn--save"
              onClick={() => openDraft(blank(date))}
            >
              <PlusIcon />
              <span>Add event</span>
            </button>
          </div>
        </>
      ) : (
        <>
          <div className="day__form">
            {writtenBySaid(draft.madeBy) === null ? null : (
              <p className="hint dayEv__by" role="note">
                {writtenBySaid(draft.madeBy) + ": its title, place and notes are that session's words."}
              </p>
            )}
            <div className="editor__field">
              <label className="editor__label" htmlFor="ev-title">
                Title
              </label>
              <input
                id="ev-title"
                className="field"
                autoFocus
                maxLength={TITLE_MAX}
                value={draft.title}
                onChange={(event) => set('title', event.target.value)}
              />
            </div>

            <label className="editor__check">
              <input
                type="checkbox"
                checked={draft.allDay}
                onChange={(event) => set('allDay', event.target.checked)}
              />
              <span>All day</span>
            </label>

            <div className="editor__field">
              <label className="editor__label" htmlFor="ev-date">
                Date
              </label>
              <input
                id="ev-date"
                type="date"
                className="field"
                value={draft.date}
                onChange={(event) => set('date', event.target.value)}
              />
            </div>

            {draft.allDay ? null : (
              <>
                <div className="editor__field">
                  <label className="editor__label" htmlFor="ev-start">
                    {'Starts (' + zoneOn(draft.date, draft.time, zone) + ')'}
                  </label>
                  {draft.isRepeat ? (
                    <span className="hint">
                      Changed only on the first date of the series.
                    </span>
                  ) : null}
                  {customStart ? (
                    <input
                      id="ev-start"
                      type="time"
                      className="field"
                      autoFocus
                      value={draft.time}
                      onChange={(event) => moveStart(event.target.value)}
                    />
                  ) : (
                    <select
                      id="ev-start"
                      className="field select"
                      value={draft.time}
                      onChange={(event) => {
                        if (event.target.value === CUSTOM) {
                          setCustomStart(true)
                          return
                        }
                        moveStart(event.target.value)
                      }}
                    >
                      {SLOTS.map((slot) => (
                        <option key={slot} value={slot}>
                          {clock(slot)}
                        </option>
                      ))}
                      {SLOTS.includes(draft.time) ? null : (
                        <option value={draft.time}>{clock(draft.time)}</option>
                      )}
                      <option value={CUSTOM}>Custom time...</option>
                    </select>
                  )}
                </div>

                <div className="editor__field">
                  <label className="editor__label" htmlFor="ev-len">
                    Lasts
                  </label>
                  {customEnd ? (
                    <input
                      id="ev-len"
                      type="time"
                      className="field"
                      autoFocus
                      value={draft.endTime}
                      onChange={(event) => set('endTime', event.target.value)}
                    />
                  ) : (
                    <select
                      id="ev-len"
                      className="field select"
                      value={DURATIONS.includes(span) ? String(span) : CUSTOM}
                      onChange={(event) => {
                        if (event.target.value === CUSTOM) {
                          setCustomEnd(true)
                          return
                        }
                        set('endTime', timeOf(minutesOf(draft.time) + Number(event.target.value)))
                      }}
                    >
                      {DURATIONS.map((minutes) => (
                        <option key={minutes} value={minutes}>
                          {durationLabel(minutes)}
                        </option>
                      ))}
                      <option value={CUSTOM}>Custom end time...</option>
                    </select>
                  )}
                  <span className="editor__count">
                    {customEnd
                      ? 'Ends ' + clock(draft.endTime) + ' ' + zoneOn(draft.date, draft.endTime, zone)
                      : 'Ends ' + clock(draft.endTime) + ' ' + zoneOn(draft.date, draft.endTime, zone) + ', ' + durationLabel(span) + ' long'}
                  </span>
                </div>
              </>
            )}

            <div className="editor__field">
              <label className="editor__label" htmlFor="ev-where">
                Location
              </label>
              <input
                id="ev-where"
                className="field"
                placeholder="Optional"
                value={draft.location}
                onChange={(event) => set('location', event.target.value)}
              />
            </div>

            <div className="editor__field">
              <label className="editor__label" htmlFor="ev-remind">
                Remind me
              </label>
              <select
                id="ev-remind"
                className="field select"
                value={draft.remind}
                onChange={(event) => set('remind', event.target.value)}
              >
                {REMINDERS.map((option) => (
                  <option key={option.id} value={option.id}>
                    {option.label}
                  </option>
                ))}
                {REMINDERS.some((option) => option.id === draft.remind) ? null : (
                  <option value={draft.remind}>{plural(Number(draft.remind), 'minute')} before</option>
                )}
              </select>
              {draft.remind === '' ? null : (
                <span className="hint">
                  Shown on this page only.
                </span>
              )}
            </div>

            <div className="editor__field">
              <label className="editor__label" htmlFor="ev-repeat">
                Repeats
              </label>
              {draft.isRepeat ? (
                <span className="hint">
                  Saving changes every date in the series.
                </span>
              ) : null}
              <select
                id="ev-repeat"
                className="field select"
                value={draft.repeat}
                onChange={(event) => set('repeat', event.target.value)}
              >
                {REPEATS.map((option) => (
                  <option key={option.id} value={option.id}>
                    {option.label}
                  </option>
                ))}
              </select>
            </div>

            <div className="editor__field">
              <span className="editor__label">Color</span>
              <div className="dots">
                {PROMPT_COLORS.map((option) => (
                  <button
                    key={option.id}
                    type="button"
                    className={draft.color === option.hex ? 'dotOpt dotOpt--on' : 'dotOpt'}
                    style={{ background: option.hex, color: glyphInkFor(option.hex) }}
                    aria-label={option.label}
                    aria-pressed={draft.color === option.hex}
                    title={option.label}
                    onClick={() => set('color', option.hex)}
                  />
                ))}
              </div>
            </div>

            <div className="editor__field">
              <label className="editor__label" htmlFor="ev-notes">
                Notes
              </label>
              <textarea
                id="ev-notes"
                className="field field--area"
                value={draft.notes}
                onChange={(event) => set('notes', event.target.value)}
              />
            </div>
          </div>

          <div className="day__foot">
            {notice ? <p className="hint">{notice}</p> : null}
            {refused ? <p className="hint" role="alert">{refused}</p> : null}
            <PageActionButton
              type="button"
              className="btn btn--save"
              disabled={!ready}
              onClick={onceSave(() => {
                const mine = drafting.current
                return onSave({ ...draft, title: draft.title.trim(), version: held.version }).then((kept) => {
                  if (kept && mine === drafting.current) closeDraft()
                })
              })}
            >
              Save
            </PageActionButton>
            <button type="button" className="btn btn--cancel" onClick={closeDraft}>
              Cancel
            </button>
            {draft.id && canDelete ? (
              <button
                type="button"
                className="btn btn--danger day__delete"
                onClick={() => setConfirming(true)}
              >
                {draft.repeat !== 'never' ? 'Delete every date' : 'Delete'}
              </button>
            ) : null}
          </div>

          {confirming && canDelete ? (
            <ConfirmAction
              needed="admin"
              title={`Delete ${draft.title}?`}
              body={
                draft.repeat !== 'never'
                  ? 'Every date in the series. It cannot be undone.'
                  : 'It cannot be undone.'
              }
              confirmLabel={
                draft.repeat !== 'never' ? 'Delete every date' : 'Delete it'
              }
              onConfirm={onceDelete(() => {
                if (!canDelete) return Promise.resolve(false)
                setConfirming(false)
                const mine = drafting.current
                return onDelete(draft.id, draft.version).then((kept) => {
                  if (kept && mine === drafting.current) closeDraft()
                })
              })}
              onCancel={() => setConfirming(false)}
            />
          ) : null}
        </>
      )}
    </aside>
  )
}
