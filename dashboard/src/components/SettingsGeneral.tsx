import { PageActionButton, PageActionInput, PageActionScope, PageActionSelect, pageSettingsLevel } from './PageActions'
import { CouldNotRead } from './CouldNotRead'
import { Reading } from './Reading'
import { useTimesReached } from '../reachable'
import { useCallback, useEffect, useId, useRef, useState } from 'react'
import Switch from './Switch'
import RestartNotice from './RestartNotice'
import TimeZoneSetting from './SettingsTimeZone'
import { useDraft } from './SettingsDraft'
import { changedSettingKeys, hasChanges, inEffect, readSettings, writeSettings, type Held } from './SettingsFields'
import { COLORS, DEFAULT_COLOR, colorIn, showColor } from '../colors'

const KEYS = [
  'operator.name',
  'operator.agent_name',
  'display.follow_the_latest',
  'display.color',
  'stores.notes',
  'stores.automation_results',
  'schedule.reminder_delivery',
  'schedule.reminder_destination',
]

export const REMINDER_DELIVERIES: { id: string; label: string }[] = [
  { id: 'dashboard', label: 'This page' },
  { id: 'discord', label: 'Discord' },
  { id: 'telegram', label: 'Telegram' },
  { id: 'slack', label: 'Slack' },
]

export default function SettingsGeneral() {
  const nameId = useId()
  const agentId = useId()
  const scrollId = useId()
  const notesId = useId()
  const autoId = useId()
  const remindId = useId()
  const remindWhereId = useId()
  const remindHintId = useId()
  const colorId = useId()
  const { markDirty, register } = useDraft()

  const [name, setName] = useState('')
  const [agentName, setAgentName] = useState('')
  const [autoScroll, setAutoScroll] = useState(true)
  const [notesDir, setNotesDir] = useState('')
  const [autoDir, setAutoDir] = useState('')
  const [remindTo, setRemindTo] = useState('dashboard')
  const [remindWhere, setRemindWhere] = useState('')

  const [loaded, setLoaded] = useState(false)
  const asRead = useRef<Held>({})
  const [couldNotRead, setCouldNotRead] = useState('')
  const [color, setColor] = useState(DEFAULT_COLOR)

  const reached = useTimesReached()

  useEffect(() => {
    let dropped = false
    readSettings(KEYS)
      .then((held) => {
        if (dropped) return
        asRead.current = inEffect(held, { 'display.follow_the_latest': 'true', 'display.color': DEFAULT_COLOR, 'schedule.reminder_delivery': 'dashboard' })
        setColor(colorIn(held['display.color']))
        setName(held['operator.name'] ?? '')
        setAgentName(held['operator.agent_name'] ?? '')
        setAutoScroll(held['display.follow_the_latest'] !== 'false')
        setNotesDir(held['stores.notes'] ?? '')
        setAutoDir(held['stores.automation_results'] ?? '')
        setRemindTo(held['schedule.reminder_delivery'] ?? 'dashboard')
        setRemindWhere(held['schedule.reminder_destination'] ?? '')
        setLoaded(true)
      })
      .catch((err: unknown) => {
        if (!dropped) setCouldNotRead(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached])

  const save = useCallback(
    () => {
      if (remindTo !== 'dashboard' && remindWhere.trim().length === 0) {
        return Promise.reject(
          new Error(
            (REMINDER_DELIVERIES.find((one) => one.id === remindTo)?.label ?? remindTo) +
              ' needs the channel or chat it goes to.',
          ),
        )
      }
      return writeSettings(
        {
          'operator.name': name,
          'operator.agent_name': agentName,
          'display.follow_the_latest': autoScroll ? 'true' : 'false',
          'display.color': color,
          'stores.notes': notesDir,
          'stores.automation_results': autoDir,
          'schedule.reminder_delivery': remindTo,
          'schedule.reminder_destination': remindWhere,
        },
        asRead.current,
      ).then(() => showColor(color))
    },
    [name, agentName, autoScroll, color, notesDir, autoDir, remindTo, remindWhere],
  )

  useEffect(() => {
    if (!loaded) return
    return register(save, () => hasChanges({
      'operator.name': name,
      'operator.agent_name': agentName,
      'display.follow_the_latest': autoScroll ? 'true' : 'false',
      'display.color': color,
      'stores.notes': notesDir,
      'stores.automation_results': autoDir,
      'schedule.reminder_delivery': remindTo,
      'schedule.reminder_destination': remindWhere,
    }, asRead.current), () => pageSettingsLevel(changedSettingKeys({
      'operator.name': name, 'operator.agent_name': agentName, 'display.follow_the_latest': autoScroll ? 'true' : 'false', 'display.color': color,
      'stores.notes': notesDir, 'stores.automation_results': autoDir, 'schedule.reminder_delivery': remindTo, 'schedule.reminder_destination': remindWhere,
    }, asRead.current)))
  }, [register, save, loaded])

  if (!loaded && couldNotRead.length === 0) {
    return (
      <PageActionScope needed="admin"><section className="fields">
        <h4 className="fields__heading">Profile</h4>
        <Reading what="the profile settings" />
      </section></PageActionScope>
    )
  }

  return (
    <PageActionScope needed="admin"><section className="fields">
      <h4 className="fields__heading">Profile</h4>

      <CouldNotRead why={couldNotRead} />

      <div className="row">
        <label className="row__label" htmlFor={nameId}>
          Your name
        </label>
        <PageActionInput
          id={nameId}
          type="text"
          className="field"
          placeholder="Name"
          value={name}
          onChange={(event) => {
            setName(event.target.value)
            markDirty()
          }}
        />
      </div>
      <RestartNotice setting="operator.name" />

      <div className="row">
        <label className="row__label" htmlFor={agentId}>
          Agent name
        </label>
        <PageActionInput
          id={agentId}
          type="text"
          className="field"
          placeholder="Name"
          value={agentName}
          onChange={(event) => {
            setAgentName(event.target.value)
            markDirty()
          }}
        />
      </div>
      <RestartNotice setting="operator.agent_name" />

      <div className="row">
        <span className="row__label" id={scrollId}>
          Auto scroll
        </span>
        <Switch
          needed="write"
          checked={autoScroll}
          onChange={(next) => {
            setAutoScroll(next)
            markDirty()
          }}
          labelledBy={scrollId}
        />
      </div>
      <RestartNotice setting="display.follow_the_latest" />

      <div className="row">
        <span className="row__label" id={colorId}>
          Color
        </span>
        <div className="swatches" role="radiogroup" aria-labelledby={colorId}>
          {COLORS.map((option) => (
            <PageActionButton
              key={option.id}
              type="button"
              needed="write"
              role="radio"
              aria-checked={color === option.id}
              aria-label={option.label}
              title={option.label}
              className={color === option.id ? `swatch swatch--${option.id} swatch--on` : `swatch swatch--${option.id}`}
              onClick={() => {
                setColor(option.id)
                markDirty()
              }}
            />
          ))}
        </div>
      </div>
      <RestartNotice setting="display.color" />

      <div className="row">
        <label className="row__label" htmlFor={notesId}>
          Note storage directory
        </label>
        <PageActionInput
          id={notesId}
          type="text"
          className="field field--wide"
          spellCheck={false}
          autoComplete="off"
          placeholder="Default"
          value={notesDir}
          onChange={(event) => {
            setNotesDir(event.target.value)
            markDirty()
          }}
        />
      </div>
      <RestartNotice setting="stores.notes" />

      <div className="row">
        <label className="row__label" htmlFor={autoId}>
          Automation results directory
        </label>
        <PageActionInput
          id={autoId}
          type="text"
          className="field field--wide"
          spellCheck={false}
          autoComplete="off"
          placeholder="Default"
          value={autoDir}
          onChange={(event) => {
            setAutoDir(event.target.value)
            markDirty()
          }}
        />
      </div>
      <RestartNotice setting="stores.automation_results" />

      <div className="row">
        <label className="row__label" htmlFor={remindId}>
          Send reminders to
        </label>
        <PageActionSelect
          id={remindId}
          className="field"
          value={remindTo}
          onChange={(event) => {
            setRemindTo(event.target.value)
            markDirty()
          }}
        >
          {REMINDER_DELIVERIES.map((option) => (
            <option key={option.id} value={option.id}>
              {option.label}
            </option>
          ))}
        </PageActionSelect>
      </div>
      <RestartNotice setting="schedule.reminder_delivery" />

      {remindTo === 'dashboard' ? null : (
        <>
          <div className="row">
            <label className="row__label" htmlFor={remindWhereId}>
              Channel or chat
            </label>
            <PageActionInput
              id={remindWhereId}
              type="text"
              className="field field--wide"
              spellCheck={false}
              autoComplete="off"
              aria-describedby={remindHintId}
              value={remindWhere}
              onChange={(event) => {
                setRemindWhere(event.target.value)
                markDirty()
              }}
            />
          </div>
          <RestartNotice setting="schedule.reminder_destination" />
          <p className="hint" id={remindHintId}>
            Also shown on this page. Bot token: Configurations tab.
          </p>
        </>
      )}

      <TimeZoneSetting />
    </section></PageActionScope>
  )
}
