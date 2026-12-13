import { PageActionButton, PageActionScope } from './PageActions'
import { usePageGrantsForTheSession } from './decideAsk'
import { useCallback, useEffect, useState } from 'react'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { ICON_GROUPS, PROMPT_ICONS, PromptGlyph } from './PromptIcons'
import { PROMPT_COLORS, normalizeHex, tileStyle } from './PromptColors'
import Switch from './Switch'
import {
  DEFAULT_SCHEDULE,
  FREQUENCIES,
  WEEKDAYS,
  formatWhenIn,
  scheduleFromCron,
  untilText,
} from './schedule'
import { reply, store } from '../daemon'
import { listIn } from '../answered'
import ConfirmAction from './ConfirmAction'
import { useSubmitOnce } from '../submitOnce'
import { characters, roughTokens } from '../measure'
import type { Automation } from './Automations'
import { plural } from '../plural'

const MONTH_DAYS = Array.from({ length: 31 }, (_, index) => index + 1)

const NAME_MAX = 48
const DESC_MAX = 200
const AUDIT_NOTE =
  'Each run writes a markdown record to the automation results directory.'

type Channel = {
  id: string
  label: string
  note: string
  needsADestination: boolean
}

export const RUN_THE_SAVED_ONE = 'Run it now runs the saved automation, so save these changes first.'

export default function AutomationEditor({
  automation,
  onSave,
  onCancel,
  onDelete,
  refused,
  notice,
}: {
  automation: Automation | null
  onSave: (value: Automation) => Promise<void>
  onCancel: () => void
  onDelete?: (id: number) => void
  refused?: string | null
  notice?: string | null
}) {
  const canDelete = usePageGrantsForTheSession()
  const [name, setName] = useState(automation?.name ?? '')
  const [confirming, setConfirming] = useState(false)
  const [channelsFailed, setChannelsFailed] = useState<string | null>(null)
  const onceSubmit = useSubmitOnce()
  const [icon, setIcon] = useState(automation?.icon ?? 'schedule')
  const [description, setDescription] = useState(automation?.description ?? '')
  const known = automation === null ? null : scheduleFromCron(automation.cron)
  const [schedule, setSchedule] = useState(known ?? DEFAULT_SCHEDULE)
  const [composed, setComposed] = useState<{
    cron: string
    reading: string
    next: number[]
    zone?: string
  }>({ cron: automation?.cron ?? '', reading: automation?.reading ?? '', next: automation?.nextFires ?? [], zone: automation?.zone })
  const [composedFor, setComposedFor] = useState(
    automation === null ? '' : JSON.stringify(known ?? DEFAULT_SCHEDULE),
  )
  const [scheduleFailed, setScheduleFailed] = useState<string | null>(null)
  const [instructions, setInstructions] = useState(automation?.instructions ?? '')
  const [mode, setMode] = useState(automation?.mode ?? '')
  const [installed, setInstalled] = useState<{ id: string; label: string }[] | null>(null)
  const reached = useTimesReached()
  const changed = useTimesChanged('settings')
  const [modesRefused, setModesRefused] = useState<string | null>(null)
  const [unreadable, setUnreadable] = useState<string[]>([])

  useEffect(() => {
    let dropped = false
    reply({ type: 'modes', session_id: '' })
      .then((data) => {
        if (dropped) return
        const unread = (data as { unreadable?: unknown }).unreadable
        const rows = listIn(data, 'installed', 'modes')
        setUnreadable(Array.isArray(unread) ? unread.map(String) : [])
        setInstalled(
          rows.map((raw) => {
            const row = raw as Record<string, unknown>
            const name = String(row.name ?? '')
            return { id: name, label: name }
          }),
        )
        setModesRefused(null)
      })
      .catch((err: unknown) => {
        if (dropped) return
        setModesRefused(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached])

  const offered = [{ id: '', label: 'The default mode' }, ...(installed ?? [])]
  const modes = offered.some((option) => option.id === mode)
    ? offered
    : [
        ...offered,
        {
          id: mode,
          label:
            installed === null
              ? mode
              : unreadable.length > 0
                ? mode + ' (unreadable)'
                : mode + ' (not installed)',
        },
      ]
  const [notify, setNotify] = useState(automation?.notify ?? 'dashboard')
  const [enabled, setEnabled] = useState(automation?.enabled ?? true)
  const [color, setColor] = useState(automation?.color ?? '')
  const [hexDraft, setHexDraft] = useState('')
  const [destination, setDestination] = useState(automation?.destination ?? '')
  const [readChannels, setChannels] = useState<Channel[] | null>(null)
  const held: Channel = {
    id: notify,
    label: readChannels === null ? notify : notify + ' (not offered)',
    note: '',
    needsADestination: destination.length > 0,
  }
  const channels =
    readChannels === null
      ? [held]
      : readChannels.some((option) => option.id === notify)
        ? readChannels
        : [...readChannels, held]
  const [test, setTest] = useState<'idle' | 'running' | 'done' | 'refused'>('idle')
  const [testSaid, setTestSaid] = useState('')

  useEffect(() => {
    let dropped = false
    store('automations', 'deliveries')
      .then((data) => {
        if (dropped) return
        const rows = listIn(data, 'deliveries', 'places a run can be sent')
        setChannels(
          rows.map((raw) => {
            const row = raw as Record<string, unknown>
            return {
              id: String(row.id ?? ''),
              label: String(row.label ?? ''),
              note: String(row.note ?? ''),
              needsADestination: row.needs_a_destination === true,
            }
          }),
        )
        setChannelsFailed(null)
      })
      .catch((err: unknown) => {
        if (dropped) return
        setChannelsFailed(
          'Where a run can be sent could not be read: ' +
            (err instanceof Error ? err.message : String(err)),
        )
      })
    return () => {
      dropped = true
    }
  }, [reached, changed])

  function runTest() {
    if (automation === null) return
    setTest('running')
    setTestSaid('')
    reply({ type: 'automation.test', id: automation.id })
      .then((data) => {
        const held = data as { outcome?: unknown; refused?: unknown }
        setTest(held.refused === true ? 'refused' : 'done')
        setTestSaid(String(held.outcome ?? ''))
      })
      .catch((err: unknown) => {
        setTest('refused')
        setTestSaid(err instanceof Error ? err.message : String(err))
      })
  }

  const now = new Date()
  const upcoming = composed.next
  const ready =
    name.trim().length > 0 && instructions.trim().length > 0 && composed.cron.length > 0 &&
    composedFor === JSON.stringify(schedule) && !scheduleFailed && (!hexDraft || !!normalizeHex(hexDraft))

  const compose = useCallback(async (asked: typeof DEFAULT_SCHEDULE) => {
    const answered = await store('automations', 'schedule.compose', {
      every: asked.frequency,
      at: asked.time,
      weekday: asked.weekday,
      day: asked.day,
    })
    const fires = Array.isArray(answered.next_fires) ? answered.next_fires : []
    return {
      cron: String(answered.cron ?? ''),
      reading: String(answered.reading ?? ''),
      next: fires.map((at: unknown) => Number(at)),
      zone: typeof answered.zone === 'string' && answered.zone.length > 0 ? answered.zone : undefined,
    }
  }, [])

  useEffect(() => {
    if (JSON.stringify(schedule) === composedFor) return
    let dropped = false
    compose(schedule)
      .then((answer) => {
        if (dropped) return
        setComposed(answer)
        setComposedFor(JSON.stringify(schedule))
        setScheduleFailed(null)
      })
      .catch((err: unknown) => {
        if (dropped) return
        setScheduleFailed(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [schedule, compose, composedFor])

  function set<K extends keyof typeof schedule>(key: K, value: (typeof schedule)[K]) {
    setSchedule({ ...schedule, [key]: value })
  }

  const edited =
    automation !== null &&
    (name !== automation.name || icon !== automation.icon || description !== automation.description ||
      instructions !== automation.instructions || mode !== automation.mode || notify !== automation.notify ||
      enabled !== automation.enabled || color !== automation.color || destination !== automation.destination ||
      hexDraft.length > 0 || JSON.stringify(schedule) !== JSON.stringify(known ?? DEFAULT_SCHEDULE))

  function submit() {
    if (!ready) return
    return onSave({
      id: automation?.id ?? 0,
      name: name.trim(),
      icon,
      description: description.trim(),
      cron: composed.cron,
      reading: composed.reading,
      nextFires: composed.next,
      zone: composed.zone,
      instructions,
      color,
      mode,
      notify,
      destination,
      enabled,
    })
  }

  return (
    <PageActionScope needed="admin"><div className="editor">
      <div className="editor__head">
        <h3 className="editor__title">
          {automation ? 'Edit automation' : 'New automation'}
        </h3>
      </div>

      <div className="editor__body">
        <div className="editor__row">
          <div className="editor__field">
            <label className="editor__label" htmlFor="au-name">
              Name
            </label>
            <input
              id="au-name"
              className="field"
              maxLength={NAME_MAX}
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          </div>

          <div className="editor__field">
            <span className="editor__label">Enabled</span>
            <Switch checked={enabled} onChange={setEnabled} labelledBy="au-name" />
          </div>
        </div>

        <div className="editor__field">
          <label className="editor__label" htmlFor="au-desc">
            Description
          </label>
          <input
            id="au-desc"
            className="field"
            maxLength={DESC_MAX}
            placeholder="One line"
            value={description}
            onChange={(event) => setDescription(event.target.value)}
          />
        </div>

        <div className="editor__field">
          <span className="editor__label">Schedule</span>

          <div className="sched">
            <div className="sched__chips">
              {FREQUENCIES.map((option) => (
                <button
                  key={option.id}
                  type="button"
                  className={schedule.frequency === option.id ? 'chip chip--on' : 'chip'}
                  onClick={() => set('frequency', option.id)}
                >
                  {option.label}
                </button>
              ))}
            </div>

            <div className="sched__row">
              {schedule.frequency === 'weekly' ? (
                <>
                  <label className="editor__label" htmlFor="au-weekday">
                    on
                  </label>
                  <select
                    id="au-weekday"
                    className="field select sched__select"
                    value={schedule.weekday}
                    onChange={(event) => set('weekday', Number(event.target.value))}
                  >
                    {WEEKDAYS.map((day, index) => (
                      <option key={day} value={index}>
                        {day}
                      </option>
                    ))}
                  </select>
                </>
              ) : null}

              {schedule.frequency === 'monthly' ? (
                <>
                  <label className="editor__label" htmlFor="au-day">
                    on the
                  </label>
                  <select
                    id="au-day"
                    className="field select sched__select"
                    value={schedule.day}
                    onChange={(event) => set('day', Number(event.target.value))}
                  >
                    {MONTH_DAYS.map((day) => (
                      <option key={day} value={day}>
                        {day}
                      </option>
                    ))}
                  </select>
                  {schedule.day > 28 ? (
                    <span className="hint">
                      Months with fewer than {plural(schedule.day, 'day')} are skipped.
                    </span>
                  ) : null}
                </>
              ) : null}

              <label className="editor__label" htmlFor="au-time">
                {schedule.frequency === 'hourly' ? 'at minute' : `at (${composed.zone ?? 'your time zone'})`}
              </label>
              <input
                id="au-time"
                type="time"
                className="field sched__time"
                value={schedule.time}
                onChange={(event) => set('time', event.target.value)}
              />
            </div>

            <div className="sched__proof">
              <p className="sched__plain">{scheduleFailed ?? composed.reading}</p>
              {automation !== null && known === null && composed.cron.length > 0 ? (
                <p className="sched__plain">
                  Custom schedule, kept until a control is changed.
                </p>
              ) : null}
              <code className="sched__cron">{composed.cron}</code>
              <ul className="sched__next">
                {upcoming.map((at, index) => (
                  <li key={index}>
                    <span>{formatWhenIn(new Date(at * 1000), now, composed.zone)}</span>
                    <span className="sched__until">
                      {untilText(new Date(at * 1000), now)}
                    </span>
                  </li>
                ))}
              </ul>
            </div>
          </div>
        </div>

        <div className="editor__field">
          <label className="editor__label" htmlFor="au-instructions">
            Instructions
          </label>
          <textarea
            id="au-instructions"
            className="field field--body"
            placeholder="What to do on each run"
            value={instructions}
            onChange={(event) => setInstructions(event.target.value)}
          />
          <span className="editor__count">
            {plural(characters(instructions), 'character')}, roughly{' '}
            {plural(roughTokens(instructions), 'token')}
          </span>
        </div>

        <div className="editor__row">
          <div className="editor__field">
            <label className="editor__label" htmlFor="au-mode">
              Mode
            </label>
            <select
              id="au-mode"
              className="field select"
              value={mode}
              onChange={(event) => setMode(event.target.value)}
            >
              {modes.map((option) => (
                <option key={option.id} value={option.id}>
                  {option.label}
                </option>
              ))}
            </select>
            {modesRefused !== null ? (
              <p className="hint" role="status">
                {modesRefused} Default mode only.
              </p>
            ) : installed === null ? (
              <p className="hint" role="status">Reading the modes.</p>
            ) : unreadable.length > 0 ? (
              <p className="hint" role="status">
                {unreadable.length.toLocaleString()} installed mode
              {unreadable.length === 1 ? '' : 's'} could not be read: {unreadable.join('; ')}
              </p>
            ) : null}
          </div>

          <div className="editor__field">
            <label className="editor__label" htmlFor="au-notify">
              Deliver results
            </label>
            <select
              id="au-notify"
              className="field select"
              value={notify}
              onChange={(event) => setNotify(event.target.value)}
            >
              {channels.map((option) => (
                <option key={option.id} value={option.id}>
                  {option.label}
                </option>
              ))}
            </select>
          </div>
        </div>

        {channelsFailed !== null ? (
          <p className="hint" role="alert">{channelsFailed}</p>
        ) : readChannels === null ? (
          <p className="hint" role="status">Reading destinations.</p>
        ) : null}

        <p className="hint">
          {channels.find((option) => option.id === notify)?.note ?? ''} {AUDIT_NOTE}
        </p>

        {channels.find((option) => option.id === notify)?.needsADestination ? (
          <div className="editor__field">
            <label className="editor__label" htmlFor="au-destination">
              Where it goes (required)
            </label>
            <input
              id="au-destination"
              className="field"
              spellCheck={false}
              autoComplete="off"
              placeholder="Channel or chat id"
              value={destination}
              onChange={(event) => setDestination(event.target.value)}
            />
          </div>
        ) : null}

        <div className="editor__field">
          <span className="editor__label">Tile color</span>
          <div className="swatches">
            <button
              type="button"
              className={color === '' ? 'swatch swatch--on' : 'swatch'}
              aria-label="No color"
              aria-pressed={color === ''}
              title="No color"
              onClick={() => {
                setColor('')
                setHexDraft('')
              }}
            >
              <span className="swatch__chip swatch__chip--none">
                <PromptGlyph id={icon} />
              </span>
            </button>

            {PROMPT_COLORS.map((c) => (
              <button
                key={c.id}
                type="button"
                className={color === c.hex ? 'swatch swatch--on' : 'swatch'}
                aria-label={c.label}
                aria-pressed={color === c.hex}
                title={c.label + ' ' + c.hex}
                onClick={() => {
                  setColor(c.hex)
                  setHexDraft('')
                }}
              >
                <span className="swatch__chip" style={tileStyle(c.hex)}>
                  <PromptGlyph id={icon} />
                </span>
              </button>
            ))}
          </div>

          <div className="hexRow">
            <label className="editor__label" htmlFor="au-hex">
              Or a hex code
            </label>
            <input
              id="au-hex"
              className={
                hexDraft && !normalizeHex(hexDraft)
                  ? 'field hexRow__input field--idle'
                  : 'field hexRow__input'
              }
              placeholder="#4A5158"
              spellCheck={false}
              value={hexDraft}
              onChange={(event) => {
                const next = event.target.value
                setHexDraft(next)
                const parsed = normalizeHex(next)
                if (parsed) setColor(parsed)
              }}
            />
            <span className="editor__count">
              {hexDraft && !normalizeHex(hexDraft)
                ? 'Needs three or six hex digits'
                : color || 'No color'}
            </span>
          </div>
        </div>

        <div className="editor__field">
          <span className="editor__label">Icon</span>
          <div className="iconPick">
            {ICON_GROUPS.map((group) => (
              <div key={group} className="iconPick__group">
                <span className="iconPick__groupName">{group}</span>
                <div className="iconPick__grid">
                  {PROMPT_ICONS.filter((i) => i.group === group).map((i) => (
                    <button
                      key={i.id}
                      type="button"
                      className={i.id === icon ? 'iconOpt iconOpt--on' : 'iconOpt'}
                      aria-label={i.label}
                      aria-pressed={i.id === icon}
                      title={i.label}
                      onClick={() => setIcon(i.id)}
                    >
                      <PromptGlyph id={i.id} />
                    </button>
                  ))}
                </div>
              </div>
            ))}
          </div>
        </div>
      </div>

      <div className="editor__foot">
        {notice ? <p className="hint">{notice}</p> : null}
        {refused ? <p className="hint" role="alert">{refused}</p> : null}
        <div className="editor__actions">
          <PageActionButton
            type="button"
            className="btn btn--save"
            disabled={!ready}
            onClick={onceSubmit(submit)}
          >
            {automation ? 'Save changes' : 'Create automation'}
          </PageActionButton>
          <button type="button" className="btn btn--cancel" onClick={onCancel}>
            Cancel
          </button>
          {automation ? (
            <PageActionButton
              type="button"
              className="btn btn--test"
              disabled={test === 'running' || edited}
              onClick={runTest}
            >
              Run it now
            </PageActionButton>
          ) : null}
        </div>
        {automation && edited ? <p className="hint" role="status">{RUN_THE_SAVED_ONE}</p> : null}

        {automation && test !== 'idle' ? (
          <span
            className={
              test === 'running'
                ? 'testState testState--busy'
                : test === 'refused'
                  ? 'testState testState--refused'
                  : 'testState testState--ok'
            }
            role={test === 'refused' ? 'alert' : undefined}
          >
            {test === 'running' ? 'Starting a run' : testSaid}
          </span>
        ) : null}

        {automation && onDelete && canDelete ? (
          <button
            type="button"
            className="btn btn--danger"
            onClick={() => setConfirming(true)}
          >
            Delete
          </button>
        ) : null}
      </div>

      {confirming && automation && onDelete && canDelete ? (
        <ConfirmAction
          needed="admin"
          title={`Delete ${automation.name}?`}
          body={
            'Removes the automation, its run records and their result files. A run under ' +
            'way continues; stop its session from the sidebar. Anything already sent to ' +
            'another destination stays. It cannot be undone.'
          }
          confirmLabel="Delete it"
          onConfirm={() => {
            setConfirming(false)
            onDelete(automation.id)
          }}
          onCancel={() => setConfirming(false)}
        />
      ) : null}
    </div></PageActionScope>
  )
}
