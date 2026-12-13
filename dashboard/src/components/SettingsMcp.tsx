import { useTimesReached } from '../reachable'
import { PageActionButton, PageActionInput, PageActionScope, PageActionSelect, pageSettingLevel, usePageAction } from './PageActions'
import { useEffect, useRef, useState } from 'react'
import { reply } from '../daemon'
import { useSubmitOnce } from '../submitOnce'
import { plural } from '../plural'
import { heardASave } from './SettingsFields'
import RestartNotice from './RestartNotice'

const SLOT_CHOICES = [32, 40, 48, 56, 64]
const SLOTS_KEY = 'mcp_server.slots'
const STOPS_NOW = 'Turning this off stops the MCP server now and disconnects every client, local socket included.'

type Device = { token_id: string; address: string | null; security_layer: number; reserved: boolean; revoke_required: boolean }
type Pending = { token_id: string; address: string }
type Blocked = { source: string; until: number }
type Network = {
  slots: number
  reservations: string[]
  pending_addresses: Pending[]
  blocked: Blocked[]
  devices: Device[]
  available_network: number
  network_enabled: boolean
  network_running: boolean
  network_held_reason: string | null
  plain_enabled: boolean
  plain_running: boolean
  trusted_interfaces: string[]
  trusted_ranges: string[]
}
type Warning = { warning: string; nonce: string; expires_in_seconds: number }

const strings = (value: unknown): string[] => Array.isArray(value) ? value.map(String) : []
const rows = <T,>(value: unknown): T[] => Array.isArray(value) ? value as T[] : []

function readNetwork(raw: unknown): Network {
  const held = (raw ?? {}) as Record<string, unknown>
  return {
    slots: Number(held.slots ?? 0),
    reservations: strings(held.reservations),
    pending_addresses: rows<Pending>(held.pending_addresses),
    blocked: rows<Blocked>(held.blocked),
    devices: rows<Device>(held.devices),
    available_network: Number(held.available_network ?? 0),
    network_enabled: held.network_enabled === true,
    network_running: held.network_running === true,
    network_held_reason: typeof held.network_held_reason === 'string' ? held.network_held_reason : null,
    plain_enabled: held.plain_enabled === true,
    plain_running: held.plain_running === true,
    trusted_interfaces: strings(held.trusted_interfaces),
    trusted_ranges: strings(held.trusted_ranges),
  }
}

function said(err: unknown): string {
  return err instanceof Error ? err.message : String(err)
}

export default function SettingsMcp() {
  const reached = useTimesReached()
  const [network, setNetwork] = useState<Network | null>(null)
  const [savedSlots, setSavedSlots] = useState<number | null>(null)
  const [warning, setWarning] = useState<Warning | null>(null)
  const [trusted, setTrusted] = useState('')
  const [notice, setNotice] = useState('')
  const [refused, setRefused] = useState('')
  const [busy, setBusy] = useState(false)
  const once = useSubmitOnce()
  const latest = useRef(0)
  const access = usePageAction('admin')

  const refresh = async (): Promise<void> => {
    const asked = ++latest.current
    const listed = readNetwork(await reply({ type: 'mcp.network', action: 'list', value: '' }))
    const read = await reply({ type: 'settings', keys: [SLOTS_KEY] }) as { settings?: { key: string; value: unknown }[] }
    if (asked !== latest.current) return
    setNetwork(listed)
    const slots = read.settings?.find(row => row.key === SLOTS_KEY)?.value
    setSavedSlots(typeof slots === 'number' ? slots : null)
  }

  useEffect(() => {
    if (!access.allowed) return
    refresh().catch(err => setRefused(said(err)))
    return () => { latest.current += 1 }
  }, [access.allowed, reached])

  const act = (work: () => Promise<string>) => async () => {
    setBusy(true)
    setRefused('')
    setNotice('')
    try {
      const outcome = await work()
      await refresh()
      setNotice(outcome)
    } catch (err) {
      setRefused(said(err))
    } finally {
      setBusy(false)
    }
  }

  const send = (action: string, value = '') => reply({ type: 'mcp.network', action, value })
  const told = (answer: unknown) => { const said = (answer as { said?: unknown } | null)?.said; return typeof said === 'string' ? said : '' }

  const switchNetwork = once(act(async () => told(await send(network?.network_enabled ? 'disable' : 'enable'))))
  const switchPlain = once(act(async () => {
    if (network?.plain_enabled) return told(await send('plain_disable'))
    const asked = await send('plain_warning') as Partial<Warning>
    setWarning({ warning: String(asked.warning ?? ''), nonce: String(asked.nonce ?? ''), expires_in_seconds: Number(asked.expires_in_seconds ?? 0) })
    return ''
  }))
  const proceedPlain = once(act(async () => {
    const nonce = warning?.nonce ?? ''
    setWarning(null)
    return told(await send('plain_confirm', nonce))
  }))
  const chooseSlots = (value: string) => once(act(async () => {
    const answer = await reply({ type: 'setting.set', key: SLOTS_KEY, value })
    heardASave(SLOTS_KEY, answer)
    return told(answer)
  }))()
  const addTrusted = (action: 'add_interface' | 'add_range') => once(act(async () => {
    const answer = await send(action, trusted.trim())
    setTrusted('')
    return told(answer)
  }))

  if (!access.allowed) {
    return <section className="fields" aria-label="MCP"><p className="hint" role="status">{access.reason}</p></section>
  }

  return <PageActionScope needed="admin"><section className="fields" aria-label="MCP">
    {refused.length > 0 ? <p className="hint devices__refused" role="alert">{refused}</p> : null}
    {notice.length > 0 ? <p className="hint" role="status">{notice}</p> : null}
    {network === null ? <p className="hint" role="status">Reading the MCP network state.</p> : <>
      <label className="row"><span className="row__label">Network access</span>
        <PageActionButton type="button" role="switch" aria-checked={network.network_enabled} aria-label="Network access" className={network.network_enabled ? 'switch switch--on' : 'switch'} disabled={busy} onClick={switchNetwork}><span className="switch__knob" /></PageActionButton>
      </label>
      <p className="hint">{network.network_running ? 'Running.' : 'Stopped.'}{network.network_enabled ? ` ${STOPS_NOW}` : ''}</p>
      {network.network_held_reason !== null ? <p className="hint" role="status">{network.network_held_reason}</p> : null}
      <label className="row"><span className="row__label">Plain (unencrypted) connections</span>
        <PageActionButton type="button" role="switch" aria-checked={network.plain_enabled} aria-label="Plain connections" className={network.plain_enabled ? 'switch switch--on' : 'switch'} disabled={busy || warning !== null} onClick={switchPlain}><span className="switch__knob" /></PageActionButton>
      </label>
      {network.plain_enabled ? <p className="hint">{STOPS_NOW}</p> : null}
      {warning !== null ? <div className="mcp__warning" role="alertdialog" aria-label="Plain connection warning">
        <p className="hint devices__refused">{warning.warning}</p>
        <p className="hint">Confirm within {plural(warning.expires_in_seconds, 'second')}.</p>
        <PageActionButton type="button" className="btn btn--save" disabled={busy} onClick={proceedPlain}>Proceed</PageActionButton>
        <button type="button" className="btn btn--cancel" disabled={busy} onClick={() => setWarning(null)}>Cancel</button>
      </div> : null}
      <label className="row"><span className="row__label">Network places</span>
        <PageActionSelect needed={pageSettingLevel(SLOTS_KEY)} className="field" aria-label="Network places" value={String(savedSlots ?? network.slots)} disabled={busy} onChange={event => chooseSlots(event.target.value)}>
          {SLOT_CHOICES.map(choice => <option key={choice} value={String(choice)}>{choice}</option>)}
        </PageActionSelect>
      </label>
      <RestartNotice setting={SLOTS_KEY} />
      <p className="hint">In use: {plural(network.slots, 'place')}, {network.reservations.length} reserved, {network.available_network} free.</p>

      <h5 className="prose__head">Reserved places</h5>
      {network.reservations.length === 0 ? <p className="hint">No token holds a place.</p> : <ul className="mcp__list">
        {network.reservations.map(token => <li key={token}><code>{token}</code> <PageActionButton type="button" className="btn" aria-label={`Release ${token}`} disabled={busy} onClick={once(act(async () => { await send('release', token); return '' }))}>Release</PageActionButton></li>)}
      </ul>}

      <h5 className="prose__head">Used from a new place</h5>
      {network.pending_addresses.length === 0 ? <p className="hint">No token is waiting for a new address.</p> : <ul className="mcp__list">
        {network.pending_addresses.map(held => <li key={`${held.token_id} ${held.address}`}><code>{held.token_id}</code> from <code>{held.address}</code>{' '}
          <PageActionButton type="button" className="btn" aria-label={`Approve ${held.token_id} at ${held.address}`} disabled={busy} onClick={once(act(async () => { await send('approve', `${held.token_id} ${held.address}`); return '' }))}>Approve</PageActionButton>{' '}
          <PageActionButton type="button" className="btn" aria-label={`Revoke ${held.token_id}`} disabled={busy} onClick={once(act(async () => { await send('revoke', held.token_id); return '' }))}>Revoke</PageActionButton>
        </li>)}
      </ul>}

      <h5 className="prose__head">Devices</h5>
      {network.devices.length === 0 ? <p className="hint">No MCP token is issued.</p> : <ul className="mcp__list">
        {network.devices.map(device => <li key={device.token_id}><code>{device.token_id}</code> {device.address === null ? 'no address yet' : <>at <code>{device.address}</code></>}, layer {device.security_layer}{device.security_layer === 2 ? ' (device key)' : ' (token and address)'}{device.revoke_required ? ', two holders seen: revoke and issue separate tokens' : ''}{' '}
          <PageActionButton type="button" className="btn" aria-label={`Revoke device ${device.token_id}`} disabled={busy} onClick={once(act(async () => { await send('revoke', device.token_id); return '' }))}>Revoke</PageActionButton>
        </li>)}
      </ul>}

      <h5 className="prose__head">Blocked addresses</h5>
      {network.blocked.length === 0 ? <p className="hint">No address is blocked.</p> : <ul className="mcp__list">
        {network.blocked.map(held => <li key={held.source}><code>{held.source}</code> until {new Date(held.until * 1000).toISOString()}{' '}
          <PageActionButton type="button" className="btn" aria-label={`Unblock ${held.source}`} disabled={busy} onClick={once(act(async () => { await send('unblock', held.source); return '' }))}>Unblock</PageActionButton>
        </li>)}
      </ul>}

      <h5 className="prose__head">Trusted networks</h5>
      <p className="hint">Home network: always trusted.</p>
      <ul className="mcp__list">
        {network.trusted_interfaces.map(name => <li key={`interface ${name}`}>Interface <code>{name}</code> <PageActionButton type="button" className="btn" aria-label={`Remove interface ${name}`} disabled={busy} onClick={once(act(async () => told(await send('remove_interface', name))))}>Remove</PageActionButton></li>)}
        {network.trusted_ranges.map(range => <li key={`range ${range}`}>Range <code>{range}</code> <PageActionButton type="button" className="btn" aria-label={`Remove range ${range}`} disabled={busy} onClick={once(act(async () => told(await send('remove_range', range))))}>Remove</PageActionButton></li>)}
      </ul>
      <label className="row"><span className="row__label">Interface name or range</span><PageActionInput className="field" value={trusted} disabled={busy} onChange={event => setTrusted(event.target.value)} /></label>
      <div className="backups__actions">
        <PageActionButton type="button" className="btn" disabled={busy || trusted.trim().length === 0} onClick={addTrusted('add_interface')}>Add interface</PageActionButton>
        <PageActionButton type="button" className="btn" disabled={busy || trusted.trim().length === 0} onClick={addTrusted('add_range')}>Add range</PageActionButton>
      </div>
    </>}
  </section></PageActionScope>
}
