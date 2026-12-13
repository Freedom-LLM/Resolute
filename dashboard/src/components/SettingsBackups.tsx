import { useTimesReached } from '../reachable'
import { PageActionButton, PageActionInput, PageActionScope, usePageAction } from './PageActions'
import { useEffect, useRef, useState } from 'react'
import { reply, watch } from '../daemon'
import { useSubmitOnce } from '../submitOnce'
import { DONE_BUT_NOT_REREAD } from '../carry'
import { formatWhen } from './schedule'
import { plural } from '../plural'

export const BACKUPS_ARE_OFF = 'Backups are off, so Back up now is too: turn them on and save.'
export const BACK_UP_THE_SAVED_ONE = 'Back up now uses the saved settings, so save these changes first.'

export default function SettingsBackups() {
  const reached = useTimesReached()
  const [enabled, setEnabled] = useState(false)
  const [time, setTime] = useState('03:00')
  const [days, setDays] = useState<string[]>([])
  const [keep, setKeep] = useState('7')
  const [folder, setFolder] = useState('')
  const [cap, setCap] = useState('0')
  const [password, setPassword] = useState('')
  const [space, setSpace] = useState<number | null>(null)
  const [notice, setNotice] = useState('')
  const [lastCopy, setLastCopy] = useState<{ snapshot: string; at: number | null } | null>(null)
  const [historyKnown, setHistoryKnown] = useState(false)
  const [overdue, setOverdue] = useState(false)
  const [refused, setRefused] = useState('')
  const [busy, setBusy] = useState(false)
  const [savedForm, setSavedForm] = useState<string | null>(null)
  const once = useSubmitOnce()
  const latest = useRef(0)
  const access = usePageAction('admin')
  const refresh = async (outcome?: string): Promise<void> => {
    const asked = ++latest.current
    try {
      const status = await reply({ type: 'backup.status' }) as { enabled: boolean; space_used: number | null; inventory_known?: boolean; notice?: string; snapshot?: unknown; at?: unknown; last_copy?: unknown; overdue?: unknown }
      if (asked !== latest.current) return
      setEnabled(status.enabled)
      setSpace(typeof status.space_used === 'number' ? status.space_used : null)
      setNotice(outcome ?? status.notice ?? '')
      const copy = status.last_copy === undefined ? status : status.last_copy
      const held = copy !== null && typeof copy === 'object' ? copy as { snapshot?: unknown; at?: unknown } : {}
      const at = typeof held.at === 'number' && Number.isFinite(new Date(held.at * 1000).getTime()) ? held.at : null
      setLastCopy(typeof held.snapshot === 'string' && held.snapshot.length > 0 ? { snapshot: held.snapshot, at } : null)
      setHistoryKnown(status.inventory_known !== false)
      setOverdue(status.overdue === true)
      const data = await reply({ type: 'settings', keys: ['backup.time', 'backup.days', 'backup.keep', 'backup.folder', 'backup.max_size'] }) as { settings: { key: string; value: unknown }[] }
      if (asked !== latest.current) return
      const read = { enabled: status.enabled, time, days, keep, folder, cap }
      for (const row of data.settings) {
        if (row.value === null) continue
        if (row.key === 'backup.time') read.time = String(row.value)
        if (row.key === 'backup.days') read.days = Array.isArray(row.value) ? row.value.map(String) : []
        if (row.key === 'backup.keep') read.keep = String(row.value)
        if (row.key === 'backup.folder') read.folder = String(row.value)
        if (row.key === 'backup.max_size') read.cap = String(row.value)
      }
      setTime(read.time)
      setDays(read.days)
      setKeep(read.keep)
      setFolder(read.folder)
      setCap(read.cap)
      setSavedForm(JSON.stringify(read))
      return
    } catch (err) {
      if (asked === latest.current) {
        setSpace(null)
        setHistoryKnown(false)
        const why = err instanceof Error ? err.message : String(err)
        setNotice(outcome === undefined ? why : `${outcome} ${DONE_BUT_NOT_REREAD}: ${why}`)
      }
    }
  }
  useEffect(() => {
    if (!access.allowed) return
    void refresh()
    const stop = watch((message) => {
      if (message.type === 'backup.notice') void refresh()
    })
    return () => {
      latest.current += 1
      stop()
    }
  }, [access.allowed, reached])
  const save = once(async () => {
    setBusy(true)
    setRefused('')
    const typed = password
    setPassword('')
    try {
      await reply({ type: 'backup.configure', enabled, time, days, keep: Number(keep), folder, max_size: Number(cap), password: typed })
      setSavedForm(JSON.stringify({ enabled, time, days, keep, folder, cap }))
      await refresh('Backup settings saved.')
    } catch (err) { setRefused(err instanceof Error ? err.message : String(err)) }
    finally { setBusy(false) }
  })
  const unsaved = savedForm !== null && JSON.stringify({ enabled, time, days, keep, folder, cap }) !== savedForm
  const savedOn = savedForm !== null && (JSON.parse(savedForm) as { enabled?: unknown }).enabled === true
  const notNow = savedForm === null ? null : !savedOn ? BACKUPS_ARE_OFF : unsaved ? BACK_UP_THE_SAVED_ONE : null
  return <PageActionScope needed="admin"><section className="fields" aria-label="Backups">
    <p className="hint">Encrypted. Excludes projects and models. Restore needs your user password.</p>
    <p className="hint" role="status" title={access.reason}>{access.allowed ? <>Space used: {space === null ? 'unknown bytes' : plural(space, 'byte')}. {notice}</> : access.reason}</p>
    {access.allowed && historyKnown ? <p className="hint" role="status">{lastCopy === null ? 'No successful backup is recorded.' : <>Last copy: {lastCopy.snapshot}, {lastCopy.at === null ? 'time not reported' : <time dateTime={new Date(lastCopy.at * 1000).toISOString()} title={new Date(lastCopy.at * 1000).toISOString()}>{formatWhen(new Date(lastCopy.at * 1000), new Date())}{new Date(lastCopy.at * 1000).getUTCFullYear() === new Date().getUTCFullYear() ? '' : ` (${new Date(lastCopy.at * 1000).getUTCFullYear()})`}</time>}.</>}</p> : null}
    {access.allowed && overdue && !notice.includes('Overdue:') ? <p className="hint devices__refused" role="alert">Overdue: the last scheduled backup did not complete.</p> : null}
    {refused.length > 0 ? <p className="hint devices__refused" role="alert">{refused}</p> : null}
    <label className="row"><span className="row__label">Enable backups</span><PageActionInput type="checkbox" checked={enabled} disabled={busy} onChange={e => setEnabled(e.target.checked)} /></label>
    <label className="row"><span className="row__label">Time in UTC</span><PageActionInput className="field" type="time" value={time} disabled={busy} onChange={e => setTime(e.target.value)} /></label>
    <fieldset className="backups__days" disabled={busy}><legend className="row__label">Days (none: no backups)</legend>
      {['every', 'mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'].map(day => <label key={day} className="backups__day"><PageActionInput type="checkbox" checked={days.includes(day)} onChange={e => setDays(e.target.checked ? day === 'every' ? ['every'] : [...days.filter(d => d !== 'every'), day] : days.filter(d => d !== day))} />{day === 'every' ? 'Every day' : day}</label>)}
    </fieldset>
    <label className="row"><span className="row__label">Copies to keep</span><PageActionInput className="field" type="number" min="1" value={keep} disabled={busy} onChange={e => setKeep(e.target.value)} /></label>
    <label className="row"><span className="row__label">Backup folder</span><PageActionInput className="field field--wide" value={folder} disabled={busy} onChange={e => setFolder(e.target.value)} /></label>
    <label className="row"><span className="row__label">Size cap (bytes, 0: none)</span><PageActionInput className="field" type="number" min="0" value={cap} disabled={busy} onChange={e => setCap(e.target.value)} /></label>
    <label className="row"><span className="row__label">User password</span><PageActionInput className="field" type="password" autoComplete="new-password" value={password} disabled={busy} onChange={e => setPassword(e.target.value)} /></label>
    <div className="backups__actions">
      <PageActionButton type="button" className="btn btn--save" disabled={busy || password.length === 0} onClick={save}>Save backup settings</PageActionButton>
      <PageActionButton type="button" className="btn" disabled={busy || !enabled || notNow !== null} onClick={once(async () => {
        setBusy(true)
        setRefused('')
        try {
          const result = await reply({ type: 'backup.now' }) as { snapshot?: unknown; notice?: unknown }
          const made = typeof result.snapshot === 'string' && result.snapshot.length > 0
          const outcome = made ? 'A backup was made.' : result.snapshot === null ? 'No backup was made.' : 'Backup outcome not reported.'
          const notice = typeof result.notice === 'string' && result.notice.length > 0 ? ' ' + result.notice : ''
          await refresh(outcome + notice)
        }
        catch (err) { setRefused(err instanceof Error ? err.message : String(err)) }
        finally { setBusy(false) }
      })}>Back up now</PageActionButton>
    </div>
    {access.allowed && notNow !== null ? <p className="hint" role="status">{notNow}</p> : null}
  </section></PageActionScope>
}
