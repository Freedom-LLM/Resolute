import { PageActionButton } from './PageActions'
import { useEffect, useState } from 'react'
import { reply, watch } from '../daemon'
import type { ServerMessage } from '../daemon'
import { listIn } from '../answered'
import { useTimesReached } from '../reachable'
import { useSubmitOnce } from '../submitOnce'
import { isTerminal } from '../attachment'

export const RECORDED_NOT_LIVE =
  'From the session log, not a live check.'

type Grant = { id: string; tool: string; scope: string }

type Held = { grants: Grant[]; unreadable: number }

type Saved = { grants: { tool: string; scope: string }[]; withheld: string | null }

export const SAVED_HEADING = 'Saved for every session'

export const SAVED_FROM =
  'From the [[grants]] entries in your user configuration, read as it is now. They answer before any question, in every session. Edit or remove them there;'

function asSaved(raw: unknown): Saved {
  const row = listIn(raw, 'settings', 'settings').find((one) => (one as Record<string, unknown> | null)?.key === 'grants') as Record<string, unknown> | undefined
  if (row === undefined) throw new Error('The daemon answered without grants.')
  if (typeof row.withheld === 'string') return { grants: [], withheld: row.withheld }
  if (row.value === null || row.value === undefined) return { grants: [], withheld: null }
  if (!Array.isArray(row.value)) throw new Error('The daemon answered grants that are not a list.')
  return {
    grants: row.value.map((one) => {
      const grant = (one ?? {}) as Record<string, unknown>
      return { tool: String(grant.tool ?? ''), scope: String(grant.scope ?? '') }
    }),
    withheld: null,
  }
}

function asHeld(raw: unknown): Held {
  const row = (raw ?? {}) as Record<string, unknown>
  const rows = listIn(row, 'grants', 'grants')
  return {
    grants: rows.map((one) => {
      const grant = one as Record<string, unknown>
      return { id: String(grant.id ?? ''), tool: String(grant.tool ?? ''), scope: String(grant.scope ?? '') }
    }),
    unreadable: typeof row.unreadable_lines === 'number' ? row.unreadable_lines : 0,
  }
}

const GRANT_EVENTS = new Set(['perm_grant', 'grant_revoked'])

export default function SessionGrants({ session, drawn = true, onReadFailed }: { session: string; drawn?: boolean; onReadFailed?: (failed: string | null) => void }) {
  const reached = useTimesReached()
  const [held, setHeld] = useState<Held | null>(null)
  const [failed, setFailed] = useState<string | null>(null)
  const [moved, setMoved] = useState(0)
  const [told, setTold] = useState<Record<string, string>>({})
  const [ended, setEnded] = useState(false)
  const onceRevoke = useSubmitOnce()
  const [saved, setSaved] = useState<Saved | null>(null)
  const [savedFailed, setSavedFailed] = useState<string | null>(null)

  useEffect(() => {
    return watch((message: ServerMessage) => {
      if (message.session_id !== session) return
      if (isTerminal(message) && !(message.type === 'closed' && message.state === 'detached')) {
        setEnded(true)
        return
      }
      if (message.type !== 'event') return
      const event = (message.event ?? {}) as { type?: unknown }
      if (GRANT_EVENTS.has(String(event.type ?? ''))) setMoved((seen) => seen + 1)
    })
  }, [session])

  useEffect(() => {
    setTold({})
    setHeld(null)
    setFailed(null)
    setEnded(false)
    setSaved(null)
    setSavedFailed(null)
  }, [session])

  useEffect(() => {
    let dropped = false
    reply({ type: 'session.grants', session_id: session })
      .then((data) => {
        if (dropped) return
        setHeld(asHeld(data))
        setFailed(null)
      })
      .catch((err: unknown) => {
        if (!dropped) setFailed(err instanceof Error ? err.message : String(err))
      })
    reply({ type: 'settings', keys: ['grants'] })
      .then((data) => {
        if (dropped) return
        setSaved(asSaved(data))
        setSavedFailed(null)
      })
      .catch((err: unknown) => {
        if (!dropped) setSavedFailed(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [session, moved, reached])

  useEffect(() => {
    onReadFailed?.(failed)
  }, [failed, onReadFailed])

  function revoke(grant: Grant) {
    return reply({ type: 'grant.revoke', session_id: session, grant_id: grant.id })
      .then((data) => {
        const revoked = String((data as { revoked?: unknown }).revoked ?? grant.id)
        setTold((current) => ({
          ...current,
          [grant.id]: `Revoked: grant ${revoked} (${grant.tool} ${grant.scope}).`,
        }))
      })
      .catch((err: unknown) => {
        setTold((current) => ({ ...current, [grant.id]: err instanceof Error ? err.message : String(err) }))
      })
      .finally(() => setMoved((seen) => seen + 1))
  }

  if (!drawn) return null

  return (
    <details className="sessionGrants">
      <summary>
        Grants{held === null ? '' : ` (${held.grants.length + (saved?.grants.length ?? 0)})`}
      </summary>
      <h4 className="sessionGrants__heading">This session</h4>
      <p className="hint">{RECORDED_NOT_LIVE}</p>
      {ended ? (
        <p className="hint" role="status">
          Session ended; its grants ended with it.
        </p>
      ) : null}
      {failed !== null ? (
        <p className="hint" role="status">
          Grants could not be read: {failed}
        </p>
      ) : null}
      {held === null ? (
        failed === null ? <p className="hint">Reading grants.</p> : null
      ) : (
        <>
          {held.unreadable > 0 ? (
            <p className="hint" role="status">
              {held.unreadable} unreadable log line{held.unreadable === 1 ? '' : 's'}; a grant recorded there is not listed.
            </p>
          ) : null}
          {Object.entries(told)
            .filter(([id]) => !held.grants.some((grant) => grant.id === id))
            .map(([id, line]) => (
              <p key={id} className="hint sessionGrants__told" role="status">
                {line}
              </p>
            ))}
          {held.grants.length === 0 ? (
            <p className="hint">No grants.</p>
          ) : (
            <ul className="sessionGrants__list">
              {held.grants.map((grant) => (
                <li key={grant.id} className="sessionGrants__row">
                  <span className="sessionGrants__tool">{grant.tool}</span>
                  <span className="sessionGrants__scope">{grant.scope}</span>
                  {ended ? null : (
                    <PageActionButton type="button" className="btn" onClick={onceRevoke(() => revoke(grant))}>
                      Revoke
                    </PageActionButton>
                  )}
                  {told[grant.id] === undefined ? null : (
                    <span className="sessionGrants__told" role="status">
                      {told[grant.id]}
                    </span>
                  )}
                </li>
              ))}
            </ul>
          )}
        </>
      )}
      <h4 className="sessionGrants__heading">{SAVED_HEADING}</h4>
      <p className="hint">
        {SAVED_FROM} <code>resolute grants show</code> lists them.
      </p>
      {savedFailed !== null ? (
        <p className="hint" role="status">
          Saved permissions could not be read: {savedFailed}
        </p>
      ) : saved === null ? (
        <p className="hint">Reading saved permissions.</p>
      ) : saved.withheld !== null ? (
        <p className="hint">{saved.withheld}</p>
      ) : saved.grants.length === 0 ? (
        <p className="hint">None saved.</p>
      ) : (
        <ul className="sessionGrants__list">
          {saved.grants.map((grant, index) => (
            <li key={index} className="sessionGrants__row">
              <span className="sessionGrants__tool">{grant.tool}</span>
              <span className="sessionGrants__scope">{grant.scope}</span>
            </li>
          ))}
        </ul>
      )}
    </details>
  )
}
