import { PageActionScope } from './PageActions'
import { useEffect, useState } from 'react'
import { reply, watch } from '../daemon'
import { useTimesReached } from '../reachable'
import { withCodeSpans } from './Markdown'
import { formatWhen } from './schedule'

type Status = {
  mode: string | null
  current: string
  available: string | null
  checkedAt: number | null
  checkFailed: string | null
}

function read(answer: unknown): Status {
  const held = (answer ?? {}) as Record<string, unknown>
  if (typeof held.current !== 'string' || held.current.length === 0 || !('mode' in held)) {
    throw new Error('The daemon answered without the update status.')
  }
  return {
    mode: typeof held.mode === 'string' ? held.mode : null,
    current: String(held.current ?? ''),
    available: typeof held.available === 'string' && held.available.length > 0 ? held.available : null,
    checkedAt: typeof held.checked_at === 'number' ? held.checked_at : null,
    checkFailed: typeof held.check_failed === 'string' && held.check_failed.length > 0 ? held.check_failed : null,
  }
}

const MODES: Record<string, string> = {
  off: 'Mode: Off',
  automatic: 'Mode: Automatic',
  prompted: 'Mode: Asked first',
}

export default function SettingsUpdates() {
  const reached = useTimesReached()
  const [status, setStatus] = useState<Status | null>(null)
  const [failed, setFailed] = useState<string | null>(null)
  useEffect(() => {
    let dropped = false
    let revision = 0
    const reload = () => {
      const mine = ++revision
      void reply({ type: 'update.status' })
        .then((answer) => {
          if (dropped || mine !== revision) return
          setStatus(read(answer))
          setFailed(null)
        })
        .catch((err: unknown) => {
          if (!dropped && mine === revision) setFailed(err instanceof Error ? err.message : String(err))
        })
    }
    reload()
    const stop = watch((message) => {
      if (message.type === 'update.available' || message.type === 'settings.changed') reload()
    })
    const timer = window.setInterval(reload, 30_000)
    return () => {
      dropped = true
      stop()
      window.clearInterval(timer)
    }
  }, [reached])
  if (failed !== null) return <PageActionScope needed="admin"><p className="hint" role="alert">{failed}</p></PageActionScope>
  if (status === null) return <PageActionScope needed="admin"><p className="hint">Reading update status.</p></PageActionScope>
  return (
    <PageActionScope needed="admin"><section className="fields" aria-label="Updates">
      <p className="hint">Version: {status.current}</p>
      <p className="hint">{status.mode === null ? 'No update mode chosen.' : MODES[status.mode] ?? status.mode}</p>
      {status.mode === null || status.mode === 'off' ? (
        <p className="hint">
          {withCodeSpans('To choose: `resolute setup updates` (on the machine)')}
        </p>
      ) : null}
      {status.checkFailed === null ? (
        <p className="hint">
          Last checked: {status.checkedAt === null ? 'never' : formatWhen(new Date(status.checkedAt * 1000), new Date())}
        </p>
      ) : null}
      {status.checkFailed !== null ? (
        <p className="hint devices__refused" role="alert">
          {status.checkFailed}
        </p>
      ) : status.available !== null ? (
        <p className="hint">Available: {status.available}</p>
      ) : null}
    </section></PageActionScope>
  )
}
