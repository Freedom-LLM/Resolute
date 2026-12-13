import { PageActionInput, PageActionScope, pageSettingLevel, pageSettingsLevel } from './PageActions'
import { CouldNotRead } from './CouldNotRead'
import { Reading } from './Reading'
import { useTimesReached } from '../reachable'
import { useCallback, useEffect, useId, useRef, useState } from 'react'
import { useDraft } from './SettingsDraft'
import { changedSettingKeys, hasChanges, inEffect, readRows, writeSettings, type Held } from './SettingsFields'
import Switch from './Switch'
import RestartNotice from './RestartNotice'

export const TOOL_OUTPUT_TRIM = 'context_management.tool_output_trim_chars'
export const TOOL_OUTPUT_TRIM_DEFAULT = '12000'
export const GREP_FILE_BYTES = 'limits.grep_file_bytes'
export const GREP_FILE_BYTES_DEFAULT = '67108864'
export const HOOK_INJECT_CHARS = 'limits.hook_inject_chars'
export const HOOK_INJECT_CHARS_DEFAULT = '12000'

export const DEFAULT_IN_FORCE = "Default (a model's own value applies until set)."

const DEFAULTS: Record<string, string> = {
  [TOOL_OUTPUT_TRIM]: TOOL_OUTPUT_TRIM_DEFAULT,
  [GREP_FILE_BYTES]: GREP_FILE_BYTES_DEFAULT,
  [HOOK_INJECT_CHARS]: HOOK_INJECT_CHARS_DEFAULT,
}

export const QUESTION_TIMEOUT = 'limits.question_timeout_minutes'
export const QUESTION_TIMEOUT_SUGGESTED = '10'

const KEYS = [...Object.keys(DEFAULTS), QUESTION_TIMEOUT]

const ROWS: { key: string; label: string; hint: string }[] = [
  {
    key: TOOL_OUTPUT_TRIM,
    label: "Keep a tool's output whole up to",
    hint: 'Characters. Longer results reach the model as a retrievable stub.',
  },
  {
    key: GREP_FILE_BYTES,
    label: 'Grep skips files larger than',
    hint: 'Bytes',
  },
  {
    key: HOOK_INJECT_CHARS,
    label: 'Keep what a hook adds to the conversation up to',
    hint: 'Characters',
  },
]

export default function SettingsLimits() {
  const idBase = useId()
  const { markDirty, register } = useDraft()
  const [values, setValues] = useState<Held>(DEFAULTS)
  const [timesOut, setTimesOut] = useState(false)
  const [minutes, setMinutes] = useState(QUESTION_TIMEOUT_SUGGESTED)
  const timeoutId = useId()
  const [loaded, setLoaded] = useState(false)
  const [couldNotRead, setCouldNotRead] = useState('')
  const [written, setWritten] = useState<Set<string>>(new Set())
  const asRead = useRef<Held>({})
  const reached = useTimesReached()

  useEffect(() => {
    let dropped = false
    readRows(KEYS)
      .then((rows) => {
        if (dropped) return
        const held: Held = {}
        for (const [key, row] of Object.entries(rows)) held[key] = row.value
        setWritten(new Set(Object.entries(rows).filter(([, row]) => row.set).map(([key]) => key)))
        asRead.current = inEffect(held, { ...DEFAULTS, [QUESTION_TIMEOUT]: '' })
        setValues({ ...DEFAULTS, ...asRead.current })
        const window = asRead.current[QUESTION_TIMEOUT] ?? ''
        setTimesOut(window !== '')
        setMinutes(window === '' ? QUESTION_TIMEOUT_SUGGESTED : window)
        setLoaded(true)
      })
      .catch((err: unknown) => {
        if (!dropped) setCouldNotRead(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached])

  const wanted = useCallback(
    (): Held => ({ ...values, [QUESTION_TIMEOUT]: timesOut ? minutes : '' }),
    [values, timesOut, minutes],
  )

  const save = useCallback(async () => {
    const next = wanted()
    const changed = Object.keys(next).filter((key) => (asRead.current[key] ?? '') !== next[key])
    await writeSettings(next, asRead.current)
    asRead.current = { ...asRead.current, ...next }
    setWritten((held) => new Set([...held, ...changed]))
  }, [wanted])

  useEffect(() => {
    if (!loaded) return
    return register(save, () => hasChanges(wanted(), asRead.current), () => pageSettingsLevel(changedSettingKeys(wanted(), asRead.current)))
  }, [register, save, loaded, wanted])

  if (!loaded && couldNotRead.length === 0) {
    return (
      <PageActionScope needed="admin"><section className="fields">
        <h4 className="fields__heading">Limits</h4>
        <Reading what="the limit settings" />
      </section></PageActionScope>
    )
  }

  return (
    <PageActionScope needed="admin"><section className="fields">
      <h4 className="fields__heading">Limits</h4>
      <CouldNotRead why={couldNotRead} />
      {ROWS.map((row, index) => (
        <div key={row.key}>
          <div className="row">
            <label className="row__label" htmlFor={`${idBase}-${index}`}>
              {row.label}
            </label>
            <PageActionInput
              needed={pageSettingLevel(row.key)}
              id={`${idBase}-${index}`}
              type="number"
              min={1}
              className="field"
              aria-describedby={`${idBase}-${index}-hint`}
              value={values[row.key] ?? DEFAULTS[row.key]}
              onChange={(event) => {
                const next = event.target.value
                setValues((current) => ({ ...current, [row.key]: next }))
                markDirty()
              }}
            />
          </div>
          <RestartNotice setting={row.key} />
          <p className="hint" id={`${idBase}-${index}-hint`}>
            {row.hint}
          </p>
          {row.key === TOOL_OUTPUT_TRIM && !written.has(row.key) ? (
            <p className="hint">{DEFAULT_IN_FORCE}</p>
          ) : null}
        </div>
      ))}
      <div className="row">
        <span className="row__label" id={timeoutId}>
          Time out unanswered questions and permission prompts
        </span>
        <Switch
          checked={timesOut}
          onChange={(next) => {
            setTimesOut(next)
            markDirty()
          }}
          labelledBy={timeoutId}
        />
      </div>
      <RestartNotice setting={QUESTION_TIMEOUT} />
      {timesOut ? (
        <div className="row">
          <label className="row__label" htmlFor={`${timeoutId}-minutes`}>
            Minutes
          </label>
          <PageActionInput
            id={`${timeoutId}-minutes`}
            type="number"
            min={1}
            className="field"
            value={minutes}
            onChange={(event) => {
              setMinutes(event.target.value)
              markDirty()
            }}
          />
        </div>
      ) : null}
      <p className="hint">On: a timed-out prompt&apos;s call does not run.</p>
    </section></PageActionScope>
  )
}
