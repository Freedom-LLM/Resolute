import { useEffect, useState } from 'react'
import type { ReactNode } from 'react'
import { reply, watch } from '../daemon'
import { wholeCents } from '../money'
import type { ServerMessage } from '../daemon'
import { useTimesReached } from '../reachable'
import { plural } from '../plural'

export type Status = {
  model: string
  fellBackTo: string
  turns: number
  tokens: number | null
  tokensMissing: number
  locked: string[]
  gateUnread: string
  backendUnreached: boolean
  modelError: string | null
  context: { used: number; total: number; estimated: boolean } | null
  cost: number | null
  costShown: string | null | undefined
  rate: { perSecond: number; counted: string; streaming: boolean } | null
  asking: boolean
  answerIsSecret: boolean
  question: number | null
  state: string
  stateSecs: number | null
}

function rateIn(readouts: Record<string, unknown> | null): Status['rate'] {
  const rate = readouts === null || readouts.token_rate === null || typeof readouts.token_rate !== 'object' ? null : (readouts.token_rate as Record<string, unknown>)
  if (rate === null || typeof rate.per_second !== 'number' || !Number.isFinite(rate.per_second) || rate.per_second <= 0) return null
  return { perSecond: rate.per_second, counted: String(rate.counted ?? ''), streaming: rate.streaming === true }
}

export function rateSaid(rate: { perSecond: number; counted: string; streaming?: boolean }): string {
  const overTheReply = rate.streaming === false ? ' avg' : ''
  return rate.counted === 'reported' ? `${rate.perSecond.toFixed(1)} tok/s${overTheReply}` : `about ${Math.round(rate.perSecond).toLocaleString()} tok/s${overTheReply}`
}

function rateTitle(rate: { counted: string; streaming: boolean }): string {
  if (rate.streaming) return 'Live: estimated from the last two seconds of streamed thinking and text'
  return rate.counted === 'reported' ? 'Average over the reply: output tokens the provider reported, thinking included, over the time they streamed' : 'Average over the reply, estimated from the streamed thinking and text'
}

export function asStatus(raw: unknown): Status {
  const row = (raw ?? {}) as Record<string, unknown>
  const tokens = (row.tokens ?? {}) as Record<string, unknown>
  const gates = (row.gates ?? {}) as Record<string, unknown>
  const readouts = row.readouts === null || typeof row.readouts !== 'object' ? null : (row.readouts as Record<string, unknown>)
  return {
    model: String(row.model_said ?? row.model ?? ''),
    fellBackTo: typeof row.fell_back_to === 'string' ? row.fell_back_to : '',
    turns: Number(row.turns ?? 0),
    tokens: typeof tokens.total === 'number' ? tokens.total : null,
    tokensMissing: typeof tokens.total_missing === 'number' ? tokens.total_missing : 0,
    locked: Array.isArray(gates.locked) ? gates.locked.map(String).filter((gate) => gate.length > 0) : [],
    gateUnread: typeof gates.unreadable === 'string' ? gates.unreadable : '',
    backendUnreached: row.backend_unreached === true,
    modelError: typeof row.model_error === 'string' && row.model_error.length > 0 ? row.model_error : null,
    context:
      readouts === null || typeof readouts.context_used !== 'number'
        ? null
        : {
            used: readouts.context_used,
            total: typeof readouts.context_total === 'number' ? readouts.context_total : 0,
            estimated: readouts.context_estimated === true,
          },
    cost: readouts !== null && typeof readouts.cost === 'number' ? readouts.cost : null,
    costShown:
      readouts === null || !('cost_shown' in readouts)
        ? undefined
        : typeof readouts.cost_shown === 'string'
          ? readouts.cost_shown
          : null,
    rate: rateIn(readouts),
    asking: row.asking === true,
    answerIsSecret: row.asking === true && row.answer_is_secret === true,
    question: row.asking === true && typeof row.question === 'number' ? row.question : null,
    state: String(row.state ?? ''),
    stateSecs: typeof row.state_secs === 'number' ? row.state_secs : null,
  }
}

export const CONTEXT_WARN = 75
export const CONTEXT_FULL = 96

export function contextLevel(percent: number): 'ok' | 'warn' | 'full' {
  return percent >= CONTEXT_FULL ? 'full' : percent >= CONTEXT_WARN ? 'warn' : 'ok'
}

function contextBar(context: { used: number; total: number; estimated: boolean }): ReactNode {
  const used = `${context.estimated ? 'about ' : ''}${context.used.toLocaleString()}`
  if (context.total <= 0) return `Context ${context.estimated ? 'about ' : ''}${plural(context.used, 'token')} (window size unknown)`
  const percent = Math.min(100, Math.max(0, Math.round((context.used / context.total) * 100)))
  return (
    <span
      className={`ctxBar ctxBar--${contextLevel(percent)}`}
      role="meter"
      aria-label="Context"
      aria-valuemin={0}
      aria-valuemax={context.total}
      aria-valuenow={context.used}
      aria-valuetext={`${used} of ${plural(context.total, 'token')}, ${percent}%`}
    >
      <span className="ctxBar__fill" style={{ width: `${percent}%` }} />
      <span className="ctxBar__used">{`Context ${used}`}</span>
      <span className="ctxBar__percent">{`${percent}%`}</span>
    </span>
  )
}

function costSaid(status: Status): string {
  if (typeof status.costShown === 'string' && status.costShown.trim().length > 0) return `Cost ${status.costShown}`
  if (status.costShown === null) return 'Cost not known: a call was not priced'
  if (status.cost === null) return 'Cost not known'
  return `Cost ${wholeCents(status.cost)}`
}

export default function SessionStatus({
  session,
  drivable = true,
  onAsking,
  onState,
}: {
  session: string
  drivable?: boolean
  onAsking?: (asking: boolean, secret: boolean, question: number | null) => void
  onState?: (state: string, since: number | null) => void
}) {
  const reached = useTimesReached()
  const [status, setStatus] = useState<Status | null>(null)
  const [failed, setFailed] = useState('')
  const [ended, setEnded] = useState<{ state: string; model: string; turns: number } | null>(null)
  const [moved, setMoved] = useState(0)

  useEffect(() => {
    return watch((message: ServerMessage) => {
      if (message.session_id !== session) return
      if (message.type === 'state' || message.type === 'session.changed') setMoved((seen) => seen + 1)
    })
  }, [session])

  useEffect(() => {
    let dropped = false
    reply({ type: 'status', session_id: session })
      .then((data) => {
        if (dropped) return
        const read = asStatus(data)
        setStatus(read)
        setFailed('')
        setEnded(null)
        onAsking?.(read.asking, read.answerIsSecret, read.question)
        onState?.(read.state, read.stateSecs === null ? null : Date.now() - read.stateSecs * 1000)
      })
      .catch(async (err: unknown) => {
        const refused = err instanceof Error ? err.message : String(err)
        const logged = await reply({ type: 'list', all: true })
          .then((data) => {
            const rows = (data as { sessions?: unknown }).sessions
            return (Array.isArray(rows) ? rows : [])
              .map((raw) => raw as Record<string, unknown>)
              .find((row) => row.session_id === session && row.live !== true)
          })
          .catch(() => undefined)
        if (dropped) return
        if (logged === undefined) {
          setFailed(refused)
          return
        }
        setFailed('')
        setStatus(null)
        setEnded({ state: typeof logged.state_said === 'string' && logged.state_said.length > 0 ? logged.state_said : String(logged.state ?? ''), model: String(logged.model ?? ''), turns: Number(logged.turns ?? 0) })
      })
    return () => {
      dropped = true
    }
  }, [session, moved, reached, onAsking, onState])

  if (ended !== null) {
    return (
      <p className="sessionStatus" role="status">
        {`Not running; log: ${ended.state || 'no state'}`}
        {' · '}
        {ended.model.length > 0 ? `Model ${ended.model}` : 'Model not reported'}
        {' · '}
        {ended.turns.toLocaleString()} turn{ended.turns === 1 ? '' : 's'}
      </p>
    )
  }

  if (failed.length > 0) {
    return (
      <p className="sessionStatus" role="status">
        Status could not be read: {failed}
      </p>
    )
  }
  if (status === null) return null
  const cost = costSaid(status)
  const stats: ReactNode[] = [
    `${status.turns.toLocaleString()} turn${status.turns === 1 ? '' : 's'}`,
    ...(status.rate === null ? [] : [<span aria-live="off" title={rateTitle(status.rate)}>{rateSaid(status.rate)}</span>]),
    status.tokens === null ? 'tokens not reported' : `${plural(status.tokens, 'token')}${status.tokensMissing > 0 ? ` known; ${plural(status.tokensMissing, 'part')} unknown` : ''}`,
    ...(status.context === null ? [] : [contextBar(status.context)]),
    ...(cost.length > 0 ? [cost] : []),
    ...(status.fellBackTo.length > 0 ? [`Latest turn fell back to ${status.fellBackTo}`] : []),
    ...(status.locked.length > 0 ? [`Gate locked: ${status.locked.join(', ')} (${drivable ? '/unlock' : '/unlock from the driving client'})`] : []),
    ...(status.gateUnread.length > 0 ? [status.gateUnread] : []),
    ...(status.backendUnreached ? ['Backend never reached'] : []),
    ...(status.modelError !== null ? [`Model not configured. ${status.modelError} On this page, add one in Settings > Providers.`] : []),
  ]
  return (
    <div className="sessionStatus" role="status">
      {stats.map((stat, index) => (
        <span key={index} className="stat">
          {index > 0 ? <span className="sessionStatus__dot" aria-hidden="true">{' · '}</span> : null}
          {stat}
        </span>
      ))}
    </div>
  )
}
