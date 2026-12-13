import { useEffect, useState } from 'react'
import { useStillAsked } from './stillAsked'
import { sessionName } from '../sessionName'
import PermissionAsk, { type Ask } from './PermissionAsk'
import { decideTheAsk, usePageLevel } from './decideAsk'

function said(err: unknown): string {
  return err instanceof Error ? err.message : String(err)
}

export const PHONE_WIDTH = '(max-width: 640px)'

function onAPhone(): boolean {
  return typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia(PHONE_WIDTH).matches
}

function useOnAPhone(): boolean {
  const [phone, setPhone] = useState(onAPhone)
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return
    const query = window.matchMedia(PHONE_WIDTH)
    const changed = () => setPhone(query.matches)
    query.addEventListener?.('change', changed)
    return () => query.removeEventListener?.('change', changed)
  }, [])
  return phone
}

function OneAsk({
  id,
  ask,
  onScreen,
  onAnswering,
  onOpenSession,
  folded,
  onUnfold,
}: {
  id: string
  ask: Ask
  onScreen: string | null
  onAnswering: (callId: string, sending: boolean) => void
  onOpenSession: (id: string) => unknown
  folded: boolean
  onUnfold: () => void
}) {
  const [refused, setRefused] = useState<string | null>(null)
  const pageLevel = usePageLevel()
  const grantsForTheSession = pageLevel === 'admin'
  const still = useStillAsked(id)
  const confirmed = still.checked && still.failed === null
  const name =
    still.row !== null
      ? sessionName(still.row.label, String(still.row.project ?? ''), id)
      : still.failed !== null
        ? id + ' (name unreadable)'
        : id

  if (!still.asked || (onScreen !== null && still.row?.parent_session === onScreen)) return null

  if (folded) {
    return (
      <p className="elsewhere__who elsewhere__line">
        <span className="elsewhere__said" title={name}>
          <b>{name}</b>{confirmed ? ' is waiting for an answer.' : still.failed !== null ? ': status could not be read: ' + still.failed : ': checking.'}
        </span>
        <button type="button" className="btn elsewhere__open" aria-expanded={false} onClick={onUnfold}>
          Open
        </button>
      </p>
    )
  }

  return (
    <div className="elsewhere__one" aria-label={`Asked in ${name}`}>
      <p className="elsewhere__who">
        <b>{name}</b>{confirmed ? ' is waiting for an answer.' : still.failed !== null ? ': status could not be read: ' + still.failed : ': checking.'}
      </p>
      <PermissionAsk
        ask={ask}
        refused={refused}
        disabled={!confirmed}
        onAnswer={(answer, typed) => {
          if (!confirmed) return Promise.resolve()
          setRefused(null)
          onAnswering(ask.callId, true)
          return Promise.resolve(onOpenSession(id))
            .then(() => decideTheAsk(id, ask.callId, answer, typed, ask.kind))
            .catch((err: unknown) => {
              onAnswering(ask.callId, false)
              setRefused(said(err))
            })
        }}
        grantsForTheSession={grantsForTheSession}
        pageLevel={pageLevel}
      />
      <button type="button" className="btn" onClick={() => onOpenSession(id)}>
        Open session
      </button>
    </div>
  )
}

export default function ElsewhereAsks({
  asking,
  onScreen = null,
  unread = null,
  onAnswering,
  onOpenSession,
}: {
  asking: { id: string; ask: Ask }[]
  onScreen?: string | null
  unread?: string | null
  onAnswering: (callId: string, sending: boolean) => void
  onOpenSession: (id: string) => unknown
}) {
  const phone = useOnAPhone()
  const [unfolded, setUnfolded] = useState(false)
  if (asking.length === 0 && unread === null) return null
  const folded = phone && !unfolded
  return (
    <section className={folded ? 'elsewhere elsewhere--bar' : 'elsewhere'} role="alert" aria-label="Questions from other sessions">
      {unread !== null && (
        <p className="elsewhere__who">
          Waiting questions could not be read: {unread}
        </p>
      )}
      {asking.map(({ id, ask }) => (
        <OneAsk key={id + ' ' + ask.callId} id={id} ask={ask} onScreen={onScreen} onAnswering={onAnswering} onOpenSession={onOpenSession} folded={folded} onUnfold={() => setUnfolded(true)} />
      ))}
      {phone && unfolded ? (
        <button type="button" className="btn" aria-expanded={true} onClick={() => setUnfolded(false)}>
          Hide
        </button>
      ) : null}
    </section>
  )
}
