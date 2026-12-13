import { PageActionButton, PageActionScope } from './PageActions'
import { useEffect, useRef, useState } from 'react'
import { reply, watch } from '../daemon'
import type { ServerMessage } from '../daemon'
import { useSubmitOnce } from '../submitOnce'
import { useTimesReached } from '../reachable'

export const ASKED = 'An update is available. Install it now?'

export function offeredIn(answer: unknown): string | null {
  if (typeof answer !== 'object' || answer === null) return null
  const held = answer as { mode?: unknown; available?: unknown }
  return held.mode === 'prompted' && typeof held.available === 'string' && held.available.length > 0 ? held.available : null
}

export function outcomeAfter(answer: unknown, since: number): { said: string; installed: boolean } | null {
  if (typeof answer !== 'object' || answer === null) return null
  const held = answer as { outcome?: unknown; installed?: unknown; outcome_at?: unknown; pending?: unknown }
  if (typeof held.outcome !== 'string' || held.outcome.length === 0) return null
  if (held.pending === true) return null
  if (typeof held.outcome_at !== 'number' || held.outcome_at < since) return null
  return { said: held.outcome, installed: held.installed === true }
}

export const NO_OUTCOME_YET = 'The install outcome was not reported within 3 minutes, so whether the update was installed is not known here. Settings, Updates shows the result once the daemon records it.'

export function installingSaid(version: string): string {
  return 'Installing ' + version + '. The daemon restarts.'
}

export default function UpdateAlert() {
  const [version, setVersion] = useState<string | null>(null)
  const [told, setTold] = useState<{ text: string; refused: boolean } | null>(null)
  const [busy, setBusy] = useState(false)
  const once = useSubmitOnce()
  const reached = useTimesReached()
  const [askedAt, setAskedAt] = useState<number | null>(null)
  const loadedVersion = useRef<string | null>(null)
  const reloaded = useRef(false)

  const reloadAfterUpdate = (answer: unknown) => {
    if (answer === null || typeof answer !== 'object') return
    const held = answer as { current?: unknown }
    if (typeof held.current !== 'string' || held.current.length === 0) return
    if (loadedVersion.current === null) loadedVersion.current = held.current
    else if (held.current !== loadedVersion.current && !reloaded.current) {
      reloaded.current = true
      window.location.reload()
    }
  }

  useEffect(() => {
    if (askedAt === null) return
    let stopped = false
    const look = () =>
      reply({ type: 'update.status' }).then(
        (answer) => {
          const outcome = outcomeAfter(answer, askedAt)
          if (stopped || outcome === null) return
          reloadAfterUpdate(answer)
          setTold({ text: outcome.said, refused: !outcome.installed })
          setAskedAt(null)
        },
        () => {},
      )
    const timer = setInterval(look, 5000)
    const giveUp = setTimeout(() => {
      setAskedAt(null)
      setTold({ text: NO_OUTCOME_YET, refused: true })
    }, 180000)
    return () => {
      stopped = true
      clearInterval(timer)
      clearTimeout(giveUp)
    }
  }, [askedAt, reached])

  useEffect(() => {
    let dropped = false
    reply({ type: 'update.status' }).then(
      (answer) => {
        if (!dropped) {
          reloadAfterUpdate(answer)
          setVersion(offeredIn(answer))
        }
      },
      () => {},
    )
    return () => {
      dropped = true
    }
  }, [reached])

  useEffect(
    () =>
      watch((message: ServerMessage) => {
        if (message.type !== 'update.available') return
        if (typeof message.version === 'string' && message.version.length > 0) setVersion(message.version)
      }),
    [],
  )

  if (version === null && told === null) return null

  return (
    <PageActionScope needed="admin"><div className="newNetwork" aria-label="Update">
      {version !== null ? (
        <div className="prov__line newNetwork__row" role="alert">
          <p className="prov__note">
            {ASKED} ({version})
          </p>
          <PageActionButton
            type="button"
            className="btn btn--primary"
            disabled={busy}
            onClick={once(() => {
              setBusy(true)
              return reply({ type: 'update.install' })
                .then(
                  () => {
                    setTold({ text: installingSaid(version), refused: false })
                    setVersion(null)
                    setAskedAt(Math.floor(Date.now() / 1000) - 5)
                  },
                  (err: unknown) => setTold({ text: err instanceof Error ? err.message : String(err), refused: true }),
                )
                .finally(() => setBusy(false))
            })}
          >
            Yes
          </PageActionButton>
          <button type="button" className="btn" disabled={busy} onClick={() => setVersion(null)}>
            No
          </button>
        </div>
      ) : null}
      {told !== null ? (
        <div className="prov__line newNetwork__row">
          <p className={told.refused ? 'prov__note devices__refused' : 'prov__note'} role={told.refused ? 'alert' : 'status'}>
            {told.text}
          </p>
          <button type="button" className="btn" onClick={() => setTold(null)}>
            Dismiss
          </button>
        </div>
      ) : null}
    </div></PageActionScope>
  )
}
