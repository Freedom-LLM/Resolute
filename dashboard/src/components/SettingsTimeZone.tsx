import { PageActionScope, PageActionSelect } from './PageActions'
import { CouldNotRead } from './CouldNotRead'
import { Reading } from './Reading'
import { useTimesReached } from '../reachable'
import { useCallback, useEffect, useId, useRef, useState } from 'react'
import { useDraft } from './SettingsDraft'
import { hasChanges, inEffect, readRows, writeSettings } from './SettingsFields'
import type { Held } from './SettingsFields'
import RestartNotice from './RestartNotice'

export const ZONE_KEY = 'operator.time_zone'
export const OLD_OFFSET_KEY = 'operator.utc_offset'
export const MACHINE_ZONE = ''
export const MACHINE_ZONE_LABEL = "This machine's time zone"
export const OLD_OFFSET_CHOICE = 'old-offset'

export function namedZones(): string[] {
  const listed = (Intl as unknown as { supportedValuesOf?: (key: string) => string[] }).supportedValuesOf
  const zones = typeof listed === 'function' ? listed('timeZone') : []
  return zones.includes('UTC') ? zones : [...zones, 'UTC']
}

export function zoneChoices(chosen: string): string[] {
  const zones = namedZones()
  return chosen.length > 0 && !zones.includes(chosen) ? [chosen, ...zones] : zones
}

export function oldOffsetNotice(offset: string, zone: string): string {
  if (offset.length === 0 || zone.length > 0) return ''
  return `In use: ${offset}, a fixed offset that does not follow daylight saving. Choose a named zone to replace it.`
}

export default function TimeZoneSetting() {
  const id = useId()
  const hintId = useId()
  const { markDirty, register } = useDraft()
  const [zone, setZone] = useState(MACHINE_ZONE)
  const [oldOffset, setOldOffset] = useState('')
  const asRead = useRef<Held>({})
  const [loaded, setLoaded] = useState(false)
  const [couldNotRead, setCouldNotRead] = useState('')

  const reached = useTimesReached()

  useEffect(() => {
    let dropped = false
    readRows([ZONE_KEY, OLD_OFFSET_KEY])
      .then((rows) => {
        if (dropped) return
        const held = rows[ZONE_KEY]?.value ?? MACHINE_ZONE
        const offsetRow = rows[OLD_OFFSET_KEY]
        const written = offsetRow?.set === true ? offsetRow.value : ''
        const offsetInUse = written.length > 0 && held.length === 0
        setZone(offsetInUse ? OLD_OFFSET_CHOICE : held)
        setOldOffset(written)
        asRead.current = offsetInUse ? inEffect({ [ZONE_KEY]: held }, { [ZONE_KEY]: OLD_OFFSET_CHOICE }) : { [ZONE_KEY]: held }
        setLoaded(true)
      })
      .catch((err: unknown) => {
        if (!dropped) setCouldNotRead(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached])

  const save = useCallback(() => writeSettings({ [ZONE_KEY]: zone }, asRead.current), [zone])

  useEffect(() => {
    if (!loaded) return
    return register(save, () => hasChanges({ [ZONE_KEY]: zone }, asRead.current), () => 'admin')
  }, [register, save, loaded, zone])

  if (!loaded && couldNotRead.length === 0) {
    return (
      <>
        <h4 className="fields__heading">Time zone</h4>
        <Reading what="the time zone" />
      </>
    )
  }

  const offsetInUse = zone === OLD_OFFSET_CHOICE
  const notice = offsetInUse ? oldOffsetNotice(oldOffset, MACHINE_ZONE) : ''
  const choices = zoneChoices(offsetInUse ? MACHINE_ZONE : zone)
  return (
    <PageActionScope needed="admin"><>
      <h4 className="fields__heading">Time zone</h4>

      <CouldNotRead why={couldNotRead} />

      <div className="row">
        <label className="row__label" htmlFor={id}>
          Time zone
        </label>
        <PageActionSelect
          id={id}
          className="field select"
          aria-describedby={hintId}
          value={zone}
          onChange={(event) => {
            setZone(event.target.value)
            markDirty()
          }}
        >
          <option value={MACHINE_ZONE}>{MACHINE_ZONE_LABEL}</option>
          {oldOffset.length > 0 && asRead.current[ZONE_KEY] === OLD_OFFSET_CHOICE ? <option value={OLD_OFFSET_CHOICE}>{oldOffset + ' (old fixed offset)'}</option> : null}
          {choices.map((option) => (
            <option key={option} value={option}>
              {option.replace(/_/g, ' ')}
            </option>
          ))}
        </PageActionSelect>
      </div>
      {notice.length > 0 && <p className="hint" role="status">{notice}</p>}
      <p className="hint" id={hintId}>
        The agent is told this zone in every session, and a calendar time given without a zone is read in it, with daylight saving.
      </p>
      <RestartNotice setting={ZONE_KEY} />
    </></PageActionScope>
  )
}
