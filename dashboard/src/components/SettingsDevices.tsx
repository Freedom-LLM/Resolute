import { PageActionButton, PageActionInput } from './PageActions'
import { useCallback, useEffect, useId, useRef, useState } from 'react'
import { KEPT_IN_REACH, devices, keepsTheSignInKeyOutOfReach, thisDevice } from '../daemon'
import { listIn } from '../answered'
import { useTimesReached } from '../reachable'
import { Reading } from './Reading'
import { useSubmitOnce } from '../submitOnce'
import { DONE_BUT_NOT_REREAD } from '../carry'
import { formatWhen } from './schedule'

type LastAction = { action: string; at: string; from: string; outcome: string }

type Approved = { id: string; label: string; pairedAt: number; lastSeen: number; lastAction: LastAction | null }

type Waiting = { label: string; from: string; code: string }

type Told = { text: string; refused: boolean }

const QUIET: Told = { text: '', refused: false }

const LIST_EVERY_MS = 5000

export const LOCKED_DOWN_SAID =
  'Locked down. Devices away from home are suspended until the lockdown is lifted with your user password.'

export const HOME_DEVICE_SAYS = 'Questions from unattended sessions go to this device, and whoever holds it can answer them.'

export const APPROVE_SAYS =
  'To add a browser or phone: open the address of this dashboard on it and press Request code. Its code shows here; Approve it. Every approved device has full access and asks for your user password each time it opens.'

function Said({ told, alert = false }: { told: Told; alert?: boolean }) {
  if (told.text.length === 0) return null
  return (
    <p className={told.refused || alert ? 'prov__note devices__refused' : 'prov__note'} role={told.refused || alert ? 'alert' : 'status'}>
      {told.text}
    </p>
  )
}

function when(epoch: number): string {
  return epoch > 0 ? formatWhen(new Date(epoch * 1000), new Date()) : 'never'
}

function said(err: unknown): string {
  return err instanceof Error ? err.message : String(err)
}

const ACTIONS_IN_WORDS: Record<string, [string, string]> = {
  dashboard: ['opened this dashboard', 'open this dashboard'],
  'session.start': ['started a session', 'start a session'],
  'session.attach': ['opened a session', 'open a session'],
  detach: ['left a session', 'leave a session'],
  input: ['sent a message to a session', 'send a message to a session'],
  'perm.decide': ['answered a permission question', 'answer a permission question'],
  'setting.set': ['changed a setting', 'change a setting'],
  'devices approve': ['approved a device', 'approve a device'],
  'devices revoke': ['removed a device', 'remove a device'],
  'devices lockdown': ['locked Resolute down', 'lock Resolute down'],
  'devices lift': ['lifted the lockdown', 'lift the lockdown'],
  'devices home': ['chose the home device', 'choose the home device'],
  'devices unlock': ['unlocked the dashboard with the user password', 'unlock the dashboard with the user password'],
}

export function readableAction(action: string, outcome = 'done'): string {
  const known = ACTIONS_IN_WORDS[action]
  const fallback = action.replace(/:/g, ' to ').replace(/[._]/g, ' ').replace(/\s+/g, ' ').trim()
  if (outcome === 'refused') return known === undefined ? `tried ${fallback} and was refused` : `tried to ${known[1]} and was refused`
  return known === undefined ? fallback : known[0]
}

function lastActionOf(row: Record<string, unknown>): LastAction | null {
  const held = row.last_action
  if (held === null || typeof held !== 'object') return null
  const action = held as Record<string, unknown>
  return { action: String(action.action ?? ''), at: String(action.at ?? ''), from: String(action.from ?? ''), outcome: String(action.outcome ?? 'done') }
}

export default function SettingsDevices() {
  const codeId = useId()
  const passwordId = useId()
  const reached = useTimesReached()
  const [approved, setApproved] = useState<Approved[] | null>(null)
  const [waiting, setWaiting] = useState<Waiting[]>([])
  const [listFailed, setListFailed] = useState('')
  const [code, setCode] = useState('')
  const [approveSaid, setApproveSaid] = useState<Told>(QUIET)
  const [rowSaid, setRowSaid] = useState<Record<string, Told>>({})
  const [lockSaid, setLockSaid] = useState<Told>(QUIET)
  const [locked, setLocked] = useState<boolean | null>(null)
  const [homeDevice, setHomeDevice] = useState('')
  const [notice, setNotice] = useState('')
  const [password, setPassword] = useState('')
  const [busy, setBusy] = useState(false)
  const [removedSaid, setRemovedSaid] = useState<Told>(QUIET)
  const once = useSubmitOnce()
  const fresh = approved !== null && listFailed.length === 0
  const unavailable = busy || !fresh
  const listRevision = useRef(0)

  const reload = useCallback(async () => {
    const mine = ++listRevision.current
    let held: Record<string, unknown>
    try {
      held = await devices({ action: 'list' })
    } catch (err: unknown) {
      if (mine !== listRevision.current) return
      throw err
    }
    if (mine !== listRevision.current) return
    const rows = (field: string) => listIn(held, field, field === 'paired' ? 'approved devices' : 'devices waiting for approval') as Record<string, unknown>[]
    setApproved(rows('paired').map((row) => ({
      id: String(row.id ?? ''),
      label: String(row.label ?? ''),
      pairedAt: Number(row.paired_at ?? 0),
      lastSeen: Number(row.last_seen ?? 0),
      lastAction: lastActionOf(row),
    })))
    setWaiting(rows('waiting').map((row) => ({ label: String(row.label ?? ''), from: String(row.from ?? ''), code: String(row.code ?? '') })))
    setLocked(held.locked_down === true)
    setHomeDevice(typeof held.home_device === 'string' ? held.home_device : '')
    setNotice(typeof held.notice === 'string' ? held.notice : '')
    setListFailed('')
  }, [])

  useEffect(() => {
    let dropped = false
    reload().catch((err: unknown) => {
      if (!dropped) setListFailed(said(err))
    })
    return () => {
      dropped = true
      listRevision.current += 1
    }
  }, [reload, reached])

  useEffect(() => {
    let dropped = false
    const timer = window.setInterval(() => {
      reload().catch((err: unknown) => {
        if (!dropped) setListFailed(said(err))
      })
    }, LIST_EVERY_MS)
    return () => {
      dropped = true
      listRevision.current += 1
      window.clearInterval(timer)
    }
  }, [reload, reached])

  function act(fields: Record<string, unknown>, tell: (told: Told) => void, done: (answer: Record<string, unknown>) => string) {
    if (!fresh && fields.action !== 'lockdown' && fields.action !== 'revoke') {
      tell({ text: 'Device list not current; try again once it reloads. ' + listFailed, refused: true })
      return Promise.resolve()
    }
    setBusy(true)
    tell(QUIET)
    return devices(fields)
      .then(
        (answer) => {
          listRevision.current += 1
          if (fields.action === 'revoke') setApproved((held) => held === null ? null : held.filter((row) => row.id !== fields.id))
          const told = done(answer)
          tell({ text: told, refused: false })
          if (fields.action === 'revoke') setRemovedSaid({ text: told, refused: false })
          return reload().catch((err: unknown) => {
            setListFailed(said(err))
            const result = { text: told + ' ' + DONE_BUT_NOT_REREAD + ': ' + said(err), refused: false }
            tell(result)
            if (fields.action === 'revoke') setRemovedSaid(result)
          })
        },
        (err: unknown) => tell({ text: said(err), refused: true }),
      )
      .finally(() => setBusy(false))
  }

  const approve = (typed: string) =>
    act({ action: 'approve', code: typed.trim() }, setApproveSaid, (answer) => {
      setCode('')
      return String(answer.paired ?? 'The device') + ' is approved. It asks for your user password when it opens.'
    })

  const tellRow = (id: string) => (told: Told) =>
    setRowSaid((held) => {
      const next = { ...held }
      if (told.text.length === 0) delete next[id]
      else next[id] = told
      return next
    })

  return (
    <section className="fields" aria-label="Browsers and phones">
      <h4 className="fields__heading">Browsers and phones</h4>
      <p className="hint">{APPROVE_SAYS}</p>
      {notice.length > 0 ? <p className="prov__note" role="status">{notice}</p> : null}

      <div className="prov__line" aria-label="Approve a new device">
        <label className="verify__label" htmlFor={codeId}>
          Approve a new device: its code
        </label>
        <div className="prov__verify">
          <PageActionInput
            id={codeId}
            type="text"
            className="field"
            spellCheck={false}
            autoComplete="off"
            value={code}
            readOnly={unavailable}
            onChange={(event) => setCode(event.target.value)}
          />
          <PageActionButton type="button" className="btn btn--save" disabled={unavailable || code.trim().length === 0} onClick={once(() => approve(code))}>
            Approve
          </PageActionButton>
        </div>
      </div>
      {waiting.map((row) => (
        <div className="prov__line devices__waiting" key={row.code.length > 0 ? row.code : row.label + row.from} aria-label={'Waiting: ' + row.label}>
          <span className="hint">
            {fresh ? 'Waiting: ' : 'Last known waiting (its code may have expired): '}<b>{row.label}</b> at {row.from}
            {row.code.length > 0 ? <>, code <b className="pair__code">{row.code}</b></> : null}
          </span>
          {row.code.length > 0 ? (
            <PageActionButton type="button" className="btn btn--save" disabled={unavailable} onClick={once(() => approve(row.code))}>
              Approve {row.code}
            </PageActionButton>
          ) : null}
        </div>
      ))}
      <Said told={approveSaid} />

      <Said told={removedSaid} />
      {listFailed.length > 0 ? (
        <p className="prov__note" role="alert">
          {listFailed}
        </p>
      ) : null}
      {approved === null && listFailed.length === 0 ? <Reading what="the approved devices" /> : null}
      {approved !== null && approved.length === 0 ? <p className="hint">{fresh ? 'No browser or phone is approved yet.' : 'Last known: none was approved; the current list could not be read.'}</p> : null}
      {approved !== null && approved.length > 0 ? (
        <table className="devices__table">
          <thead>
            <tr>
              <th>Device</th>
              <th>Approved</th>
              <th>Last sign-in</th>
              <th>Last action</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {approved.map((row) => (
              <tr key={row.id} aria-label={row.label} aria-disabled={!fresh}>
                <td>
                  {row.label}
                  {row.id === thisDevice() ? <span className="hint"> (this browser)</span> : null}
                  {row.id === thisDevice() && !keepsTheSignInKeyOutOfReach() ? <p className="verify__label field--rejected" role="status">{KEPT_IN_REACH}</p> : null}
                  {homeDevice === row.id ? <span className="hint devices__home"> Home device: {HOME_DEVICE_SAYS}</span> : null}
                </td>
                <td>{when(row.pairedAt)}</td>
                <td>{when(row.lastSeen)}</td>
                <td className="devices__last">
                  {row.lastAction === null
                    ? 'None kept.'
                    : `${readableAction(row.lastAction.action, row.lastAction.outcome)}, ${Number.isNaN(new Date(row.lastAction.at).getTime()) ? row.lastAction.at : formatWhen(new Date(row.lastAction.at), new Date())}, ${row.lastAction.from === 'home' ? 'from home' : 'from away'}.`}
                  <Said told={rowSaid[row.id] ?? QUIET} />
                </td>
                <td>
                  <PageActionButton
                    type="button"
                    className="btn"
                    disabled={unavailable}
                    onClick={once(() =>
                      homeDevice === row.id
                        ? act({ action: 'home', id: '' }, tellRow(row.id), () => row.label + ' is no longer the home device.')
                        : act({ action: 'home', id: row.id }, tellRow(row.id), () => row.label + ' is the home device now. ' + HOME_DEVICE_SAYS),
                    )}
                  >
                    {homeDevice === row.id ? 'Stop being the home device' : 'Make this the home device'}
                  </PageActionButton>
                  <PageActionButton
                    type="button"
                    className="btn"
                    disabled={busy}
                    onClick={once(() => act({ action: 'revoke', id: row.id }, tellRow(row.id), (answer) => String(answer.revoked ?? row.label) + ' is removed. It needs approving again to open this dashboard.'))}
                  >
                    Remove
                  </PageActionButton>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
      <p className="hint">Device activity kept for 90 days.</p>

      <div className="prov__line devices__lockdown" aria-label="Lockdown">
        <PageActionButton
          type="button"
          className="btn btn--danger"
          disabled={busy}
          onClick={once(() =>
            act({ action: 'lockdown' }, setLockSaid, (answer) => {
              const now = answer.locked_down === true
              setLocked(now)
              return now ? LOCKED_DOWN_SAID : 'The daemon did not say the lockdown holds.'
            }),
          )}
        >
          Lock down
        </PageActionButton>
        <label className="verify__label" htmlFor={passwordId}>
          User password (to lift)
        </label>
        <PageActionInput
          id={passwordId}
          type="password"
          className="field"
          autoComplete="new-password"
          value={password}
          readOnly={unavailable}
          onChange={(event) => setPassword(event.target.value)}
        />
        <PageActionButton
          type="button"
          className="btn"
          disabled={unavailable || password.length === 0}
          onClick={once(() => {
            const typed = password
            setPassword('')
            return act({ action: 'lift', password: typed }, setLockSaid, (answer) => {
              const lifted = answer.locked_down === false
              setLocked(!lifted)
              return lifted
                ? 'The lockdown is lifted.'
                : answer.locked_down === true
                  ? 'The lockdown still holds.'
                  : 'Lift not confirmed; treated as locked down.'
            })
          })}
        >
          Lift the lockdown
        </PageActionButton>
        <span className="hint">
          Lost a phone? Lock down suspends every device away from home. Lift it here with your user password, or with <code>resolute devices lift</code> on the machine.
        </span>
        {locked === true && lockSaid.text.length === 0 ? (
          <p className="prov__note devices__refused" role="alert">
            {fresh ? LOCKED_DOWN_SAID : 'Last known: ' + LOCKED_DOWN_SAID + ' The device list could not be read again.'}
          </p>
        ) : null}
        <Said told={lockSaid} alert={locked === true} />
      </div>
    </section>
  )
}
