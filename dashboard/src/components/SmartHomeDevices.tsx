import { PageActionButton, PageActionInput, PageActionSelect } from './PageActions'
import { useCallback, useEffect, useId, useState } from 'react'
import { reply } from '../daemon'
import { useSubmitOnce } from '../submitOnce'
import { Reading } from './Reading'

export const STORE = 'home_devices'

export const TYPES = ['light', 'tv', 'thermostat', 'voice assistant', 'lock', 'alarm']

export const SECURITY: { level: string; says: string }[] = [
  { level: 'low', says: 'Low: does not ask' },
  { level: 'high', says: 'High: asks permission' },
]

export const LEVEL_APPLIES_LATER = 'The level applies when the device is connected.'

export const NOT_DESIGNED_YET =
  'Connecting a device comes with the smart home release. For now a device is named, typed and given its security level here.'

type Device = { name: string; type: string; security: string; configuredUnix: number; connected: boolean }

function dateOf(epoch: number): string {
  if (epoch <= 0) return ''
  const at = new Date(epoch * 1000)
  return String(at.getUTCMonth() + 1).padStart(2, '0') + '-' + String(at.getUTCDate()).padStart(2, '0') + '-' + at.getUTCFullYear()
}

function devicesIn(answer: unknown): Device[] {
  const rows = (answer as { devices?: unknown } | null)?.devices
  if (!Array.isArray(rows)) throw new Error('The daemon answered without the list of smart home devices.')
  return rows.map((row: Record<string, unknown>) => ({
    name: String(row.name ?? ''),
    type: String(row.type ?? ''),
    security: String(row.security ?? ''),
    configuredUnix: Number(row.configured_unix ?? 0),
    connected: row.connected === true,
  }))
}

export default function SmartHomeDevices() {
  const nameId = useId()
  const typeId = useId()
  const [held, setHeld] = useState<Device[] | null>(null)
  const [settingUp, setSettingUp] = useState(false)
  const [name, setName] = useState('')
  const [type, setType] = useState('')
  const [security, setSecurity] = useState('')
  const [busy, setBusy] = useState(false)
  const [said, setSaid] = useState('')
  const once = useSubmitOnce()

  const ask = useCallback((action: string, args: Record<string, unknown> = {}) =>
    reply({ type: 'store', store: STORE, action, args }).then((answer) => setHeld(devicesIn(answer))), [])

  useEffect(() => {
    ask('list').catch((err: unknown) => setSaid(err instanceof Error ? err.message : String(err)))
  }, [ask])

  function act(action: string, args: Record<string, unknown>, done: () => void) {
    setBusy(true)
    setSaid('')
    return ask(action, args)
      .then(done)
      .catch((err: unknown) => setSaid(err instanceof Error ? err.message : String(err)))
      .finally(() => setBusy(false))
  }

  const ready = name.trim().length > 0 && type.length > 0 && security.length > 0 && !busy

  return (
    <section className="fields" aria-label="Smart home devices">
      <h4 className="fields__heading">Smart home devices</h4>
      <p className="hint">{NOT_DESIGNED_YET}</p>
      {settingUp ? (
        <div className="prov__line smartHome__setup" aria-label="Set up new device">
          <label className="verify__label" htmlFor={nameId}>
            Name device
          </label>
          <PageActionInput id={nameId} type="text" className="field" autoComplete="off" value={name} readOnly={busy} onChange={(event) => setName(event.target.value)} />
          <label className="verify__label" htmlFor={typeId}>
            Device type
          </label>
          <PageActionSelect id={typeId} className="field" value={type} disabled={busy} onChange={(event) => setType(event.target.value)}>
            <option value="">Choose a type</option>
            {TYPES.map((one) => (
              <option key={one} value={one}>
                {one}
              </option>
            ))}
          </PageActionSelect>
          <fieldset className="smartHome__security" role="radiogroup" aria-label="Security level">
            <legend className="verify__label">Security level</legend>
            <span className="hint">{LEVEL_APPLIES_LATER}</span>
            {SECURITY.map((one) => (
              <label key={one.level} className="hint">
                <PageActionInput type="radio" name="smart-home-security" value={one.level} checked={security === one.level} disabled={busy} onChange={() => setSecurity(one.level)} /> {one.says}
              </label>
            ))}
          </fieldset>
          <PageActionButton
            type="button"
            className="btn btn--save"
            disabled={!ready}
            onClick={once(() =>
              act('add', { name: name.trim(), type, security }, () => {
                setName('')
                setType('')
                setSecurity('')
                setSettingUp(false)
              }),
            )}
          >
            Save device
          </PageActionButton>
          <PageActionButton type="button" className="btn" disabled={busy} onClick={() => setSettingUp(false)}>
            Cancel
          </PageActionButton>
        </div>
      ) : (
        <PageActionButton type="button" className="btn btn--save" onClick={() => setSettingUp(true)}>
          Set up new device
        </PageActionButton>
      )}
      {said.length > 0 ? (
        <p className="prov__note devices__refused" role="alert">
          {said}
        </p>
      ) : null}
      {held === null && said.length === 0 ? <Reading what="the smart home devices" /> : null}
      {held !== null && held.length === 0 ? <p className="hint">No smart home device is set up.</p> : null}
      {held !== null && held.length > 0 ? (
        <table className="devices__table">
          <thead>
            <tr>
              <th>Device name</th>
              <th>Device type</th>
              <th>Security</th>
              <th>Date configured</th>
              <th>Status</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {held.map((row) => (
              <tr key={row.name} aria-label={row.name}>
                <td>{row.name}</td>
                <td>{row.type}</td>
                <td>{row.security}</td>
                <td>{dateOf(row.configuredUnix)}</td>
                <td>{row.connected ? 'connected' : 'not connected'}</td>
                <td>
                  <PageActionButton type="button" className="btn" disabled={busy} onClick={once(() => act('remove', { name: row.name }, () => {}))}>
                    Remove
                  </PageActionButton>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </section>
  )
}
