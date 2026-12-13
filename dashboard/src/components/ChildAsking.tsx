import { useState } from 'react'
import { firstWordsSaid } from '../sessionName'
import { useStillAsked } from './stillAsked'
import PermissionAsk, { type Ask } from './PermissionAsk'
import { decideTheAsk, usePageLevel } from './decideAsk'

const LONGEST_NAME = 60

export function subAgentName(row: Record<string, unknown> | null): string {
  const own = String(row?.label ?? '').trim()
  const said = firstWordsSaid(row)
  const name = own.length > 0 ? own : said
  if (name.length === 0) return 'a sub-agent'
  return name.length > LONGEST_NAME ? name.slice(0, LONGEST_NAME - 1) + '…' : name
}

export default function ChildAsking({
  id,
  parent,
  ask,
  onAnswering,
  onOpenSession,
}: {
  id: string
  parent: string | null
  ask: Ask
  onAnswering: (callId: string, sending: boolean) => void
  onOpenSession?: (id: string) => unknown
}) {
  const [refused, setRefused] = useState<string | null>(null)
  const pageLevel = usePageLevel()
  const still = useStillAsked(id)
  if (!still.asked || parent === null || still.row?.parent_session !== parent) return null
  const name = subAgentName(still.row)
  const confirmed = still.checked && still.failed === null
  return (
    <div className="canvas__asking canvas__child" role="status" aria-label={`Asked by the sub-agent ${name}`}>
      <p className="hint">
        {confirmed ? (
          <>
            Sub-agent <b>{name}</b> asks:
          </>
        ) : still.failed !== null ? (
          <>
            Sub-agent <b>{name}</b>: status could not be read: {still.failed}
          </>
        ) : (
          <>
            Checking sub-agent <b>{name}</b>.
          </>
        )}
      </p>
      <PermissionAsk
        ask={ask}
        refused={refused}
        disabled={!confirmed}
        onAnswer={(answer, typed) => {
          if (!confirmed) return Promise.resolve()
          setRefused(null)
          onAnswering(ask.callId, true)
          return decideTheAsk(id, ask.callId, answer, typed, ask.kind).catch((err: unknown) => {
            onAnswering(ask.callId, false)
            setRefused(err instanceof Error ? err.message : String(err))
          })
        }}
        grantsForTheSession={pageLevel === 'admin'}
        pageLevel={pageLevel}
      />
      <button type="button" className="btn" onClick={() => onOpenSession?.(id)}>
        Open sub-agent
      </button>
    </div>
  )
}
