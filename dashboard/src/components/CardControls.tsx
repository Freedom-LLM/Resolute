import { PageActionButton } from './PageActions'
import { useState } from 'react'
import { reply } from '../daemon'
import { useSubmitOnce } from '../submitOnce'
import { ignoredWords, plural, type Card } from './projectBoard'
import type { ProjectNamed } from '../projectNamed'

export type LiveSession = { id: string; label: string }

function said(err: unknown): string {
  return err instanceof Error ? err.message : String(err)
}

function Refused({ why }: { why: string | null }) {
  if (why === null) return null
  return (
    <p className="pp-refused pp-refused--beside" role="alert">
      {why}
    </p>
  )
}

export default function CardControls({
  card,
  named,
  isGoal,
  cardsUnder,
  live,
  onDone,
}: {
  card: Card
  named: ProjectNamed
  isGoal: boolean
  cardsUnder: number
  live: LiveSession[]
  onDone: () => void
}) {
  const once = useSubmitOnce()
  const [kind, setKind] = useState(card.owner?.kind === 'person' ? 'person' : 'agent')
  const [name, setName] = useState(card.owner?.name ?? '')
  const [session, setSession] = useState(card.session_id ?? '')
  const [assignRefused, setAssignRefused] = useState<string | null>(null)
  const [proofs, setProofs] = useState<Record<number, string>>({})
  const [checkRefused, setCheckRefused] = useState<Record<number, string>>({})
  const [dropping, setDropping] = useState(false)
  const [why, setWhy] = useState('')
  const [dropRefused, setDropRefused] = useState<string | null>(null)

  const send = (message: Record<string, unknown>, refuse: (why: string | null) => void, after?: () => void) =>
    once(() => {
      refuse(null)
      return reply({ type: String(message.type), ...named, card: card.id, ...message }).then(
        (data) => {
          const ignored = ignoredWords(data)
          refuse(ignored)
          after?.()
          if (ignored === null) onDone()
        },
        (err: unknown) => refuse(said(err)),
      )
    })

  const checkRefuse = (index: number) => (why: string | null) =>
    setCheckRefused((held) => {
      const next = { ...held }
      if (why === null) delete next[index]
      else next[index] = why
      return next
    })

  return (
    <div className="pp-controls">
      <div className="pp-control" aria-label="Assign">
        <b>{isGoal ? 'Lead' : 'Owner'}</b>
        <select className="pp-in pp-in--small" aria-label="Who owns it" value={kind} onChange={(event) => setKind(event.target.value)}>
          <option value="agent">An agent</option>
          <option value="person">A person</option>
        </select>
        <input
          className="pp-in pp-in--small"
          aria-label="Their name"
          placeholder={kind === 'agent' ? 'Agent name' : 'Person name'}
          value={name}
          onChange={(event) => setName(event.target.value)}
        />
        <select className="pp-in pp-in--small" aria-label="Session doing it" value={session} onChange={(event) => setSession(event.target.value)}>
          <option value="">No session</option>
          {live.map((one) => (
            <option key={one.id} value={one.id}>
              {one.label}
            </option>
          ))}
        </select>
        <PageActionButton
          type="button"
          className="pp-btn pp-btn--blue"
          disabled={name.trim().length === 0}
          onClick={send(
            { type: 'project.assign', owner: { kind, name: name.trim() }, session_id: session.length > 0 ? session : null },
            setAssignRefused,
          )}
        >
          Assign
        </PageActionButton>
        {card.owner !== null ? (
          <PageActionButton type="button" className="pp-btn" onClick={send({ type: 'project.assign', owner: null, session_id: null }, setAssignRefused)}>
            Unassign
          </PageActionButton>
        ) : null}
        <Refused why={assignRefused} />
      </div>

      {card.checks.map((check, index) => (
        <div className="pp-control pp-control--check" key={index} aria-label={`Check ${index + 1}`}>
          <span className={check.passed ? 'pp-ok' : 'pp-no'}>
            {check.passed ? '✔' : '○'} {check.text}
            {check.person ? ' (person)' : ''}
            {check.proof.length > 0 ? <span className="pp-proof"> · {check.proof}</span> : null}
          </span>
          <input
            className="pp-in pp-in--small"
            aria-label={`Proof for ${check.text}`}
            placeholder="Proof"
            value={proofs[index] ?? ''}
            onChange={(event) => setProofs((held) => ({ ...held, [index]: event.target.value }))}
          />
          <PageActionButton
            type="button"
            className={check.passed ? 'pp-btn' : 'pp-btn pp-btn--blue'}
            onClick={send(
              { type: 'project.check', index, passed: !check.passed, proof: (proofs[index] ?? '').trim() },
              checkRefuse(index),
              () => setProofs((held) => ({ ...held, [index]: '' })),
            )}
          >
            {check.passed ? 'Un-pass' : 'Pass'}
          </PageActionButton>
          <Refused why={checkRefused[index] ?? null} />
        </div>
      ))}

      <div className="pp-control" aria-label="Drop">
        {dropping ? (
          <>
            <span>
              {isGoal
                ? cardsUnder === 0
                  ? 'Drop this goal?'
                  : `Drop this goal and its ${plural(cardsUnder, 'card')}?`
                : card.checks.length === 0
                  ? 'Drop this card?'
                  : `Drop this card and its ${plural(card.checks.length, 'check')}?`}
            </span>
            <input
              className="pp-in pp-in--small"
              aria-label="Why it is dropped"
              placeholder="Reason"
              value={why}
              onChange={(event) => setWhy(event.target.value)}
            />
            <PageActionButton
              type="button"
              className="pp-btn pp-btn--red"
              disabled={why.trim().length === 0}
              onClick={send({ type: 'project.note', kind: 'drop', text: why.trim() }, setDropRefused, () => setDropping(false))}
            >
              Drop it
            </PageActionButton>
            <button type="button" className="pp-btn" onClick={() => setDropping(false)}>
              Keep it
            </button>
          </>
        ) : (
          <button type="button" className="pp-btn pp-btn--red" onClick={() => setDropping(true)}>
            {isGoal ? 'Drop this goal' : 'Drop this card'}
          </button>
        )}
        <Refused why={dropRefused} />
      </div>
    </div>
  )
}
