import ChronicleGaps from './ChronicleGaps'
import { PageCard, PageFrame, PageGlow, counted } from './PageFrame'
import { useCallback, useEffect, useRef, useState } from 'react'
import { reply, watch } from '../daemon'
import { listIn } from '../answered'
import { useTimesReached } from '../reachable'
import { wholeCents } from '../money'
import { markedHidden } from '../hiddenMarks'
import { scrollInItsBox } from '../scrollInItsBox'

const AS_A_DOWNLOAD = 'application/octet-stream'
import { A_CHOSEN_NAME, transcriptOf, type TranscriptEvent } from '../chronicleTranscript'
import { noun, plural } from '../plural'

export type Step = {
  seq: number
  seqs: number[]
  kind: string
  summary: string
  ts: string
  endedTs: string | null
  durationMs: number | null
  tokensIn: number | null
  tokensOut: number | null
  cost: number | null
  status: string
  turn: number | null
  tool: string
  nativeTool: boolean | null
  callId: string
  from: string
  via: string
  tsMs: number | null
  endedTsMs: number | null
  ttftMs: number | null
  requestId: string
  sent: boolean | null
}

export type Filters = { kinds: string[]; tool: string; failedOnly: boolean; slowerThan: string; search: string }

export const NO_FILTERS: Filters = { kinds: [], tool: '', failedOnly: false, slowerThan: '', search: '' }

export const KINDS = ['user', 'note', 'relayed', 'model', 'auxiliary', 'tool', 'permission', 'retry', 'error', 'context', 'hook', 'mode', 'agents', 'mcp', 'canary', 'state', 'other']

export const LANES: { lane: string; kinds: string[] }[] = [
  { lane: 'model', kinds: ['model', 'auxiliary', 'retry'] },
  { lane: 'tool', kinds: ['tool'] },
  { lane: 'permission', kinds: ['permission'] },
  { lane: 'context', kinds: ['context'] },
]

export const NOT_REPORTED = 'not reported'
export const REQUEST_NOT_RECORDED = 'The request as sent is not recorded yet; this shows what the log holds at this point.'
export const IN_FLIGHT_NOT_SHOWN = 'A model request still in flight appears here when it returns.'
export const NOT_SHOWN = "The Chronicle of this session is not shown"
export const NO_SESSION_CHOSEN = 'No session is open, so there is no Chronicle to show.'
export const HOW_TO_CHOOSE_ONE = 'Start one with New session, or open a session from the list on the left and choose Chronicle again, or choose View log from the menu beside a session.'
export function filteredOverTheLoaded(loaded: number): string {
  return `Filtered over the first ${plural(loaded, 'step')} only; Load more to search the rest.`
}
export function filtering(filters: Filters): boolean {
  return filters.kinds.length > 0 || filters.tool.length > 0 || filters.failedOnly || filters.slowerThan.trim().length > 0 || filters.search.trim().length > 0
}
const VIEWS: { id: 'pretty' | 'raw' | 'request'; label: string }[] = [
  { id: 'pretty', label: 'Pretty' },
  { id: 'raw', label: 'Raw JSON' },
  { id: 'request', label: 'Request' },
]
export const A_PAGE = 2000
const PAGES_TO_FIND_A_STEP = 10
const MOST_EXPORT_PAGES = 50
const EVENTS_AT_ONCE = 4
const FAILED = ['failed', 'refused']
const AT_THE_BOTTOM_PX = 8

function num(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null
}

export function stepOf(raw: unknown): Step {
  const row = (raw ?? {}) as Record<string, unknown>
  const seq = num(row.seq) ?? 0
  return {
    seq,
    seqs: Array.isArray(row.seqs) ? row.seqs.filter((one): one is number => typeof one === 'number') : [seq],
    kind: KINDS.includes(String(row.kind)) ? String(row.kind) : 'other',
    summary: markedHidden(String(row.summary ?? '')),
    ts: String(row.ts ?? ''),
    endedTs: typeof row.ended_ts === 'string' ? row.ended_ts : null,
    durationMs: num(row.duration_ms),
    tokensIn: num(row.tokens_in),
    tokensOut: num(row.tokens_out),
    cost: num(row.cost),
    status: String(row.status ?? 'info'),
    turn: num(row.turn),
    tool: typeof row.tool === 'string' ? markedHidden(row.tool) : '',
    nativeTool: typeof row.native_tool === 'boolean' ? row.native_tool : null,
    callId: typeof row.call_id === 'string' ? markedHidden(row.call_id) : '',
    from: typeof row.from === 'string' ? markedHidden(row.from) : '',
    via: typeof row.via === 'string' ? markedHidden(row.via) : '',
    tsMs: num(row.ts_ms),
    endedTsMs: num(row.ended_ts_ms),
    ttftMs: num(row.ttft_ms),
    requestId: typeof row.request_id === 'string' ? row.request_id : '',
    sent: typeof row.sent === 'boolean' ? row.sent : null,
  }
}

const WHOLE_CHAIN = /^(The one event in this log matches the chain\.|All \d+ events match the chain\.|Imported history explicitly accepted by the owner)/

export function chainHolds(said: string): boolean {
  return WHOLE_CHAIN.test(said)
}

export function toolSaid(step: Pick<Step, 'tool' | 'nativeTool'>): string {
  return step.nativeTool === false ? `${step.tool} (${A_CHOSEN_NAME})` : step.tool
}

export function kindSaid(step: Step): string {
  if (step.kind === 'user' && step.via.length > 0) return `user (via ${step.via})`
  return step.from.length > 0 && step.kind !== 'user' ? `${step.kind} from ${step.from}` : step.kind
}

export function costSaid(cost: number | null): string {
  if (cost === null) return NOT_REPORTED
  if (cost > 0 && cost < 0.01) return '$' + cost.toPrecision(2)
  return wholeCents(cost)
}

export function tokensSaid(tokens: number | null): string {
  return tokens === null ? NOT_REPORTED : tokens.toLocaleString()
}

export function durationSaid(ms: number | null): string {
  if (ms === null) return ''
  if (ms < 1000) return `${ms} ms`
  const secs = ms / 1000
  return secs < 60 ? `${secs.toFixed(secs < 10 ? 1 : 0)} s` : `${Math.floor(secs / 60)} min ${Math.round(secs % 60)} s`
}

function secondsOf(ts: string | null): number | null {
  if (ts === null || ts.length === 0) return null
  const at = Date.parse(ts)
  return Number.isNaN(at) ? null : at / 1000
}

export type Group = {
  turn: number | null
  turns: number[]
  key: number
  request: boolean
  steps: Step[]
  prompt: string
  elapsedMs: number | null
  tokensIn: number | null
  tokensOut: number | null
  cost: number | null
  partly: boolean
}

function total(values: (number | null)[]): { sum: number | null; partly: boolean } {
  const known = values.filter((one): one is number => one !== null)
  return { sum: known.length === 0 ? null : known.reduce((a, b) => a + b, 0), partly: known.length > 0 && known.length < values.length }
}

function billable(step: Step): boolean {
  return (step.kind === 'model' && !isARequest(step)) || step.kind === 'auxiliary'
}

export function accountingSaid(steps: Step[], loaded: boolean): string {
  if (!loaded) return 'Cost not read yet'
  const calls = steps.filter(billable)
  if (calls.length === 0) return 'No calls recorded'
  const known = calls.reduce((sum, step) => sum + (step.cost ?? 0), 0)
  const missing = calls.filter(step => step.cost === null).length
  if (missing === 0) return `Cost ${costSaid(known)}`
  if (missing === calls.length) return `Cost ${NOT_REPORTED}; ${plural(missing, 'call')} unpriced`
  return `Cost ${costSaid(known)} known; ${plural(missing, 'call')} unpriced`
}

function opened(step: Step, request: boolean): Group {
  return { turn: step.turn, turns: [], key: step.seq, request, steps: [step], prompt: '', elapsedMs: null, tokensIn: null, tokensOut: null, cost: null, partly: false }
}

export function endsARequest(step: Step): boolean {
  return step.kind === 'state' && (/-> (waiting_user_input|detached|completed|failed|killed)$/.test(step.summary) || step.summary === 'session end')
}

export function groupsOf(steps: Step[]): Group[] {
  const groups: Group[] = []
  let open = false
  for (const step of steps) {
    const last = groups[groups.length - 1]
    if (step.kind === 'user') {
      groups.push(opened(step, true))
      open = true
    } else if (open && last !== undefined) {
      last.steps.push(step)
      if (endsARequest(step)) open = false
    } else if (last !== undefined && !last.request && last.turn === step.turn) last.steps.push(step)
    else groups.push(opened(step, false))
  }
  for (const group of groups) {
    group.turns = [...new Set(group.steps.filter((step) => step.kind !== 'user').map((step) => step.turn).filter((turn): turn is number => turn !== null))].sort((a, b) => a - b)
    if (group.request) group.turn = group.turns.length > 0 ? group.turns[0] : null
    group.prompt = group.steps.find((step) => step.kind === 'user')?.summary ?? ''
    const closed = group.request && endsARequest(group.steps[group.steps.length - 1])
    const lastWork = !group.request || closed ? group.steps.length - 1 : group.steps.reduce((found, step, index) => (step.kind !== 'state' ? index : found), -1)
    const timed = lastWork < 0 ? group.steps : group.steps.slice(0, lastWork + 1)
    const starts = timed.map((step) => secondsOf(step.ts)).filter((one): one is number => one !== null)
    const ends = timed.map((step) => secondsOf(step.endedTs ?? step.ts)).filter((one): one is number => one !== null)
    group.elapsedMs = starts.length === 0 || ends.length === 0 ? null : Math.round((Math.max(...ends) - Math.min(...starts)) * 1000)
    const models = group.steps.filter((step) => billable(step))
    const tokensIn = total(models.map((step) => step.tokensIn))
    const tokensOut = total(models.map((step) => step.tokensOut))
    const cost = total(models.map((step) => step.cost))
    group.tokensIn = tokensIn.sum
    group.tokensOut = tokensOut.sum
    group.cost = cost.sum
    group.partly = tokensIn.partly || tokensOut.partly || cost.partly
  }
  return groups
}

export function groupName(group: Group): string {
  if (!group.request) return group.turn === null ? 'Between turns' : `Turn ${group.turn}`
  if (group.turns.length === 0) return 'Request'
  const first = group.turns[0]
  const last = group.turns[group.turns.length - 1]
  return first === last ? `Turn ${first}` : `Turns ${first}–${last}`
}

export function shown(step: Step, filters: Filters): boolean {
  if (filters.kinds.length > 0 && !filters.kinds.includes(step.kind)) return false
  if (filters.tool.length > 0 && step.tool !== filters.tool) return false
  if (filters.failedOnly && !FAILED.includes(step.status)) return false
  const slower = Number(filters.slowerThan)
  if (filters.slowerThan.trim().length > 0 && Number.isFinite(slower) && (step.durationMs === null || step.durationMs <= slower)) return false
  const term = filters.search.trim().toLowerCase()
  if (term.length > 0 && ![step.summary, step.tool, step.kind, step.callId, step.status].some((field) => field.toLowerCase().includes(term))) return false
  return true
}

export type Bar = { lane: string; seq: number; left: number; width: number | null; status: string; estimated: boolean; waiting: number | null; ttftMs: number | null; durationMs: number | null }

export function isARequest(step: Step): boolean {
  if (step.kind !== 'model' || step.requestId.length === 0) return false
  if (step.sent !== null) return step.sent
  return step.durationMs === null && step.tokensIn === null && step.tokensOut === null
}

export function barsOf(steps: Step[]): Bar[] {
  const sentAt = new Map<string, number>()
  const answered = new Set<string>()
  for (const step of steps) {
    if (step.requestId.length === 0) continue
    if (isARequest(step) && step.tsMs !== null && !sentAt.has(step.requestId)) sentAt.set(step.requestId, step.tsMs / 1000)
    if (!isARequest(step)) answered.add(step.requestId)
  }
  const placed = steps
    .filter((step) => !(isARequest(step) && answered.has(step.requestId)))
    .map((step) => {
      const lane = LANES.find((one) => one.kinds.includes(step.kind))?.lane
      const at = step.tsMs !== null ? step.tsMs / 1000 : secondsOf(step.ts)
      if (lane === undefined || at === null) return null
      const inFlight = isARequest(step)
      const running = inFlight || step.status === 'running' || step.status === 'waiting'
      const ended = step.endedTsMs !== null ? step.endedTsMs / 1000 : secondsOf(step.endedTs)
      const seconds = running ? null : step.durationMs !== null ? step.durationMs / 1000 : ended !== null ? ended - at : null
      const sent = step.requestId.length > 0 && !inFlight ? sentAt.get(step.requestId) : undefined
      const ending = (step.kind === 'model' || step.kind === 'retry') && sent === undefined && !inFlight
      const start = sent !== undefined ? sent : ending && seconds !== null ? at - seconds : at
      const waiting = step.kind === 'model' && step.ttftMs !== null && seconds !== null && seconds > 0 && step.ttftMs / 1000 <= seconds ? step.ttftMs / 1000 / seconds : null
      return { lane, seq: step.seq, start, seconds, status: step.status, estimated: ending && seconds !== null, waiting, ttftMs: step.ttftMs, durationMs: step.durationMs }
    })
    .filter((one): one is NonNullable<typeof one> => one !== null)
  if (placed.length === 0) return []
  const first = Math.min(...placed.map((one) => one.start))
  const last = Math.max(...placed.map((one) => one.start + (one.seconds ?? 0)))
  const span = Math.max(1, last - first)
  return placed.map((one) => ({
    lane: one.lane,
    seq: one.seq,
    left: ((one.start - first) / span) * 100,
    width: one.seconds === null ? null : Math.max(0.4, (one.seconds / span) * 100),
    status: one.status,
    estimated: one.estimated,
    waiting: one.waiting === null ? null : one.waiting * 100,
    ttftMs: one.ttftMs,
    durationMs: one.durationMs,
  }))
}

type Inspected = { seq: number; event: unknown; said: string; request: SentRequest | null }

export type SentMessage = { role: string; label: string; content: string; missing: boolean }

export type SentRequest = {
  model: string
  system: string[]
  messages: SentMessage[]
  tools: string[]
  parameters: unknown
  notShown: string
  missing: string[]
}

export const FOLDED_PAST = 2000
export const THE_OPERATORS_WORDS = "the operator's own words"

function textOfPart(row: Record<string, unknown>): string {
  const content = typeof row.content === 'string' ? row.content : row.content === undefined || row.content === null ? '' : JSON.stringify(row.content, null, 2)
  const calls = Array.isArray(row.tool_calls) && row.tool_calls.length > 0 ? `\n\ntool calls:\n${JSON.stringify(row.tool_calls, null, 2)}` : ''
  return content + calls
}

export function labelOfPart(row: Record<string, unknown>): string {
  const role = String(row.role ?? '')
  if (role === 'user') {
    if (row.operator === true) return `user: ${THE_OPERATORS_WORDS}`
    if (typeof row.from === 'string' && row.from.length > 0) return `user, from ${row.from} (not the operator's words)`
    return 'user (source not recorded)'
  }
  if (role === 'tool') {
    const call = typeof row.tool_call_id === 'string' ? row.tool_call_id : typeof row.call_id === 'string' ? row.call_id : ''
    const tool = typeof row.name === 'string' && row.name.length > 0 ? ` (${row.name})` : ''
    if (call.length > 0 || tool.length > 0) return `tool result for ${call.length > 0 ? call : 'a call'}${tool}`
  }
  return role
}

export function requestOf(raw: unknown): SentRequest | null {
  if (raw === null || typeof raw !== 'object') return null
  const held = raw as Record<string, unknown>
  const notShown = typeof held.said === 'string' ? held.said : typeof held.not_kept === 'string' ? held.not_kept : ''
  const messages = Array.isArray(held.messages) ? held.messages.map((one) => (one ?? {}) as Record<string, unknown>) : []
  const systemApart = typeof held.system === 'string' && held.system.length > 0 ? [held.system] : []
  if (messages.length === 0 && systemApart.length === 0 && notShown.length === 0) return null
  const missingPart = (row: Record<string, unknown>) => typeof row.missing === 'string'
  return {
    model: typeof held.model === 'string' ? held.model : '',
    system: [...systemApart, ...messages.filter((row) => row.role === 'system' && !missingPart(row)).map(textOfPart)],
    messages: messages
      .filter((row) => row.role !== 'system' || missingPart(row))
      .map((row) => ({ role: String(row.role ?? ''), label: labelOfPart(row), content: missingPart(row) ? '' : textOfPart(row), missing: missingPart(row) })),
    tools: Array.isArray(held.tools)
      ? held.tools.map((tool) => {
          const one = (tool ?? {}) as { name?: unknown; function?: { name?: unknown } }
          return String(one.name ?? one.function?.name ?? '')
        })
      : [],
    parameters: held.parameters ?? {},
    notShown,
    missing: Array.isArray(held.missing) ? held.missing.map(String) : [],
  }
}

function SentBody({ text }: { text: string }) {
  const shown = markedHidden(text)
  return shown.length > FOLDED_PAST ? (
    <details className="chronicleRequest__fold">
      <summary>{plural(shown.length, 'character')}</summary>
      <pre className="chronicleInspector__event">{shown}</pre>
    </details>
  ) : (
    <pre className="chronicleInspector__event">{shown}</pre>
  )
}

export function SentRequestShown({ request }: { request: SentRequest }) {
  return (
    <div className="chronicleRequest">
      {request.notShown.length > 0 ? <p className="hint chroniclePage__warning">{request.notShown}</p> : null}
      {request.missing.length > 0 ? <p className="hint chroniclePage__warning">{`${request.missing.length.toLocaleString()} part${request.missing.length === 1 ? '' : 's'} of this request could not be rebuilt: ${request.missing.join('; ')}`}</p> : null}
      {request.model.length > 0 ? <p className="chronicleRequest__tools">{`Sent to ${markedHidden(request.model)}`}</p> : null}
      <h4 className="chronicleRequest__head">System</h4>
      {request.system.length === 0 ? <p className="hint">No system text was sent.</p> : request.system.map((text, index) => <SentBody key={index} text={text} />)}
      <h4 className="chronicleRequest__head">{`Messages (${request.messages.length.toLocaleString()})`}</h4>
      {request.messages.map((message, index) => (
        <div key={index} className="chronicleRequest__message">
          <p className="chronicleRequest__role">{markedHidden(message.label)}</p>
          {message.missing ? <p className="hint">Not rebuilt: this part is missing from the cache.</p> : <SentBody text={message.content} />}
        </div>
      ))}
      <h4 className="chronicleRequest__head">Tools offered</h4>
      <p className="chronicleRequest__tools">{request.tools.length === 0 ? 'None.' : markedHidden(request.tools.join(', '))}</p>
      <h4 className="chronicleRequest__head">Parameters</h4>
      <SentBody text={JSON.stringify(request.parameters, null, 2)} />
    </div>
  )
}

function barTitle(bar: Bar): string | undefined {
  if (bar.waiting !== null && bar.ttftMs !== null && bar.durationMs !== null) {
    return `Waiting for the first token ${bar.ttftMs} ms, then generating ${bar.durationMs - bar.ttftMs} ms`
  }
  return bar.estimated ? 'Start estimated from the recorded duration' : undefined
}

export default function ChroniclePage({
  session,
  seq = null,
  onClose,
}: {
  session: string
  seq?: number | null
  onClose: () => void
}) {
  const [steps, setSteps] = useState<Step[]>([])
  const [nextSeq, setNextSeq] = useState<number | null>(null)
  const [unreadable, setUnreadable] = useState(0)
  const [chain, setChain] = useState('')
  const [failed, setFailed] = useState('')
  const [moreFailed, setMoreFailed] = useState('')
  const [loaded, setLoaded] = useState(false)
  const [folded, setFolded] = useState<(number | null)[]>([])
  const [selected, setSelected] = useState<number | null>(seq)
  const [inspected, setInspected] = useState<Inspected[]>([])
  const [view, setView] = useState<'pretty' | 'raw' | 'request'>('pretty')
  const [filters, setFilters] = useState<Filters>(NO_FILTERS)
  const [follow, setFollow] = useState(false)
  const [heard, setHeard] = useState(0)
  const [exporting, setExporting] = useState('')
  const ledgerRef = useRef<HTMLDivElement>(null)
  const reading = useRef(0)
  const reached = useTimesReached()

  const read = useCallback(
    (from: number) =>
      reply({ type: 'chronicle.steps', session_id: session, from_seq: from, limit: A_PAGE }).then((data) => {
        const held = (data ?? {}) as { next_seq?: unknown; unreadable_lines?: unknown; chain?: unknown }
        return {
          steps: listIn(data, 'steps', 'steps of this session').map(stepOf),
          next: num(held.next_seq),
          unreadable: num(held.unreadable_lines) ?? 0,
          chain: typeof held.chain === 'string' ? held.chain : '',
        }
      }),
    [session],
  )

  useEffect(() => {
    const mine = reading.current + 1
    reading.current = mine
    setLoaded(false)
    setFailed('')
    ;(async () => {
      let all: Step[] = []
      let next: number | null = 0
      let unread = 0
      let told = ''
      for (let page = 0; page < (seq === null ? 1 : PAGES_TO_FIND_A_STEP) && next !== null; page += 1) {
        const got = await read(next)
        all = [...all, ...got.steps]
        next = got.next
        unread += got.unreadable
        told = got.chain
        if (seq === null || all.some((step) => step.seqs.includes(seq))) break
      }
      if (mine !== reading.current) return
      setSteps(all)
      setNextSeq(next)
      setUnreadable(unread)
      setChain(told)
      setLoaded(true)
    })().catch((err: unknown) => {
      if (mine === reading.current) setFailed(err instanceof Error ? err.message : String(err))
    })
  }, [session, seq, read, reached])

  useEffect(() => watch((message) => {
    if (message.session_id === session && message.type === 'event') setHeard((seen) => seen + 1)
  }), [session])

  useEffect(() => {
    if (heard === 0 || !loaded || nextSeq !== null) return
    const open = steps.filter((step) => step.status === 'running' || step.status === 'waiting').map((step) => step.seq)
    const from = open.length > 0 ? Math.min(...open) : steps.length > 0 ? steps[steps.length - 1].seq : 0
    let dropped = false
    read(from)
      .then((got) => {
        if (dropped) return
        setSteps((held) => [...held.filter((step) => step.seq < from), ...got.steps])
        setNextSeq(got.next)
        setUnreadable((count) => count + got.unreadable)
      })
      .catch((err: unknown) => {
        if (!dropped) setFailed('the newest steps: ' + (err instanceof Error ? err.message : String(err)))
      })
    return () => {
      dropped = true
    }
  }, [heard, reached])

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape' && !event.defaultPrevented) onClose()
    }
    document.addEventListener('keydown', onKeyDown)
    return () => document.removeEventListener('keydown', onKeyDown)
  }, [onClose])

  useEffect(() => {
    const node = ledgerRef.current
    if (!follow || node === null) return
    node.scrollTop = node.scrollHeight
  }, [steps, follow])

  useEffect(() => {
    if (selected === null || !loaded) return
    const step = steps.find((one) => one.seqs.includes(selected))
    if (step === undefined) return
    scrollInItsBox(document.getElementById(`step-${step.seq}`), 'center')
    let dropped = false
    const asked = step.requestId.length > 0 && !isARequest(step) ? steps.find((one) => isARequest(one) && one.requestId === step.requestId) : undefined
    const wanted = [...step.seqs, ...(asked === undefined ? [] : asked.seqs)]
    Promise.all(
      wanted.map((one) =>
        reply({ type: 'chronicle.event', session_id: session, seq: one }).then(
          (data) => {
            const held = (data ?? {}) as { event?: unknown; too_large?: unknown; said?: unknown; request?: unknown }
            return { seq: one, event: held.too_large === true ? null : held.event ?? null, said: held.too_large === true ? String(held.said ?? 'Too large to show.') : '', request: requestOf(held.request) }
          },
          (err: unknown) => ({ seq: one, event: null, said: err instanceof Error ? err.message : String(err), request: null }),
        ),
      ),
    ).then((events) => {
      if (!dropped) setInspected(events)
    })
    return () => {
      dropped = true
    }
  }, [selected, loaded, session, reached])

  async function wholeLog(): Promise<{ all: Step[]; told: string }> {
    let all: Step[] = []
    let next: number | null = 0
    let told = ''
    for (let page = 0; page < MOST_EXPORT_PAGES && next !== null; page += 1) {
      const got = await read(next)
      all = [...all, ...got.steps]
      next = got.next
      told = got.chain
    }
    if (next !== null) throw new Error(`The log is longer than ${MOST_EXPORT_PAGES * A_PAGE} steps; the transcript stops there.`)
    return { all, told }
  }

  async function eventsOf(all: Step[]): Promise<Map<number, TranscriptEvent>> {
    const wanted = all.flatMap((step) => step.seqs)
    const held = new Map<number, TranscriptEvent>()
    for (let at = 0; at < wanted.length; at += EVENTS_AT_ONCE) {
      const batch = wanted.slice(at, at + EVENTS_AT_ONCE)
      const answers = await Promise.all(
        batch.map((one) =>
          reply({ type: 'chronicle.event', session_id: session, seq: one }).then(
            (data) => {
              const got = (data ?? {}) as { event?: unknown; too_large?: unknown; said?: unknown }
              return got.too_large === true ? { event: null, said: String(got.said ?? 'Too large to show.') } : { event: got.event ?? null, said: '' }
            },
            (err: unknown) => ({ event: null, said: err instanceof Error ? err.message : String(err) }),
          ),
        ),
      )
      batch.forEach((one, index) => held.set(one, answers[index]))
      setExporting(`Reading events: ${Math.min(at + EVENTS_AT_ONCE, wanted.length)} of ${wanted.length}`)
    }
    return held
  }

  function downloadTheTranscript() {
    setExporting('Reading the log')
    return wholeLog()
      .then(async ({ all, told }) => {
        const text = transcriptOf(session, told, all, await eventsOf(all))
        const href = URL.createObjectURL(new Blob([text], { type: AS_A_DOWNLOAD }))
        const link = document.createElement('a')
        link.href = href
        link.download = `chronicle-${session}.md`
        link.rel = 'noopener'
        document.body.appendChild(link)
        link.click()
        link.remove()
        window.setTimeout(() => URL.revokeObjectURL(href), 60000)
        setExporting('')
      })
      .catch((err: unknown) => setExporting('Not downloaded: ' + (err instanceof Error ? err.message : String(err))))
  }

  function more() {
    if (nextSeq === null) return
    const after = nextSeq
    const open = steps.filter((step) => step.status === 'running' || step.status === 'waiting').map((step) => step.seq)
    const from = Math.min(after, ...open)
    setMoreFailed('')
    return read(from)
      .then((got) => (from < after && got.next !== null && got.next <= after ? read(after).then((on) => ({ ...on, from: after })) : { ...got, from }))
      .then((got) => {
        setSteps((held) => [...held.filter((step) => step.seq < got.from), ...got.steps])
        setNextSeq(got.next)
        setUnreadable((count) => count + got.unreadable)
      })
      .catch((err: unknown) => setMoreFailed(err instanceof Error ? err.message : String(err)))
  }

  function onScroll() {
    const node = ledgerRef.current
    if (node === null) return
    setFollow(node.scrollTop + node.clientHeight >= node.scrollHeight - AT_THE_BOTTOM_PX)
  }

  const visible = steps.filter((step) => shown(step, filters))
  const groups = groupsOf(visible)
  const tools = [...new Set(steps.map((step) => step.tool).filter((tool) => tool.length > 0))].sort()
  const bars = barsOf(visible)
  const present = KINDS.filter((kind) => steps.some((step) => step.kind === kind))
  const set = (change: Partial<Filters>) => setFilters((held) => ({ ...held, ...change }))
  const chosen = steps.find((step) => selected !== null && step.seqs.includes(selected)) ?? null
  const askedFor = chosen === null ? [] : [...chosen.seqs, ...(chosen.requestId.length > 0 ? steps.filter((one) => isARequest(one) && one.requestId === chosen.requestId).flatMap((one) => one.seqs) : [])]
  const sent = inspected.find((one) => askedFor.includes(one.seq) && one.request !== null)?.request ?? null

  return (
    <section className="chroniclePage" aria-label="Chronicle">
      <PageGlow />
      <header className="chroniclePage__head">
        <h2 className="chroniclePage__title">Chronicle</h2>
      </header>

      <PageFrame
        label="This session at a glance"
        stripe={false}
        stat={counted(loaded ? steps.length : null)}
        statSaid={nextSeq === null ? noun(steps.length, 'step') : noun(steps.length, 'step') + ' loaded so far'}
        heading={`${accountingSaid(steps, loaded)}${nextSeq !== null ? ' across loaded steps only' : ''}`}
        line={
          <>
            {sessionSpan(steps)}
            <span className="pg-line__aside">{session}</span>
            {chain.length > 0 && chainHolds(chain) ? <span className="pg-line__aside">{chain}</span> : null}
            {exporting.length > 0 ? <span className="pg-line__aside" role="status">{exporting}</span> : null}
          </>
        }
        actions={
          <>
            <button type="button" className="btn" onClick={onClose}>
              Back to the chat
            </button>
            <button type="button" className="btn" disabled={exporting.length > 0 && !exporting.startsWith('Not downloaded')} onClick={downloadTheTranscript}>
              Download as Markdown
            </button>
          </>
        }
      />

      <div className="chroniclePage__filters" role="group" aria-label="Filters">
        {present.map((kind) => (
          <button
            key={kind}
            type="button"
            className={filters.kinds.includes(kind) ? 'chip chip--on' : 'chip'}
            aria-pressed={filters.kinds.includes(kind)}
            onClick={() => set({ kinds: filters.kinds.includes(kind) ? filters.kinds.filter((one) => one !== kind) : [...filters.kinds, kind] })}
          >
            {kind}
          </button>
        ))}
        <select className="field" aria-label="Tool" value={filters.tool} onChange={(event) => set({ tool: event.target.value })}>
          <option value="">Every tool</option>
          {tools.map((tool) => (
            <option key={tool} value={tool}>
              {steps.some((step) => step.tool === tool && step.nativeTool === false) ? `${tool} (${A_CHOSEN_NAME})` : tool}
            </option>
          ))}
        </select>
        <label className="chroniclePage__check">
          <input type="checkbox" checked={filters.failedOnly} onChange={(event) => set({ failedOnly: event.target.checked })} />
          Failed only
        </label>
        <input className="field chroniclePage__slower" type="number" min={0} aria-label="Slower than, in ms" placeholder="Slower than ms" value={filters.slowerThan} onChange={(event) => set({ slowerThan: event.target.value })} />
        <input className="field chroniclePage__search" type="search" aria-label="Search the loaded steps" placeholder="Search" value={filters.search} onChange={(event) => set({ search: event.target.value })} />
      </div>

      {failed.length > 0 && steps.length === 0 ? (
        <div className="chroniclePage__notShown" role="alert">
          <h3 className="chroniclePage__notShownHead">{NOT_SHOWN}</h3>
          <p className="hint">{failed}</p>
        </div>
      ) : failed.length > 0 ? (
        <p className="hint" role="alert">
          The Chronicle could not be read: {failed}
        </p>
      ) : null}
      {chain.length > 0 && !chainHolds(chain) ? (
        <p className="hint chroniclePage__warning" role="alert">
          {chain}
        </p>
      ) : null}
      {unreadable > 0 ? <p className="hint chroniclePage__warning">{unreadable.toLocaleString()} unreadable log line{unreadable === 1 ? '' : 's'} not shown.</p> : null}

      {failed.length > 0 && steps.length === 0 ? null : <ChronicleGaps session={session} />}

      <div className="chronicleStrip" role="img" aria-label="Overview of the steps over time">
        <h2 className="pg-title chronicleStrip__label">Timeline</h2>
        {LANES.map(({ lane }) => (
          <div key={lane} className="chronicleStrip__lane">
            <span className="chronicleStrip__name">{lane}</span>
            <div className="chronicleStrip__track">
              {bars
                .filter((bar) => bar.lane === lane)
                .map((bar) => (
                  <button
                    key={bar.seq}
                    type="button"
                    tabIndex={-1}
                    className={`chronicleStrip__bar chronicleStrip__bar--${bar.status}${bar.width === null ? ' chronicleStrip__bar--open' : ''}`}
                    style={bar.width === null ? { left: `${bar.left}%` } : { left: `${bar.left}%`, width: `${bar.width}%` }}
                    title={barTitle(bar)}
                    aria-label={`Step ${bar.seq}`}
                    onClick={() => setSelected(bar.seq)}
                  >
                    {bar.waiting === null ? null : <span className="chronicleStrip__wait" style={{ width: `${bar.waiting}%` }} />}
                  </button>
                ))}
            </div>
          </div>
        ))}
      </div>

      <p className="hint chronicleStrip__note">{IN_FLIGHT_NOT_SHOWN}</p>

      <PageCard title="Steps" aside={filtering(filters) ? 'filtered' : undefined}>
      <div className="chroniclePage__body">
        <div className="chronicleLedger" ref={ledgerRef} onScroll={onScroll}>
          {!loaded && failed.length === 0 ? <p className="hint">Reading the session.</p> : null}
          {nextSeq !== null && filtering(filters) ? <p className="hint" role="status">{filteredOverTheLoaded(steps.length)}</p> : null}
          {loaded && visible.length === 0 ? <p className="hint">{steps.length === 0 ? 'Nothing recorded yet.' : 'No step matches the filters.'}</p> : null}
          {groups.map((group, index) => {
            const foldable = group.request || group.turn !== null
            const isFolded = foldable && folded.includes(group.key)
            return (
              <div key={`${group.key}-${index}`} className="chronicleTurn">
                <button
                  type="button"
                  className="chronicleTurn__head"
                  aria-expanded={!isFolded}
                  disabled={!foldable}
                  onClick={() => foldable && setFolded((held) => (held.includes(group.key) ? held.filter((one) => one !== group.key) : [...held, group.key]))}
                >
                  <span className="chronicleTurn__name">{groupName(group)}</span>
                  {group.prompt.length > 0 ? <span className="chronicleTurn__prompt">{group.prompt}</span> : null}
                  <span className="chronicleTurn__totals">
                    {[
                      durationSaid(group.elapsedMs),
                      `${tokensSaid(group.tokensIn)} in`,
                      `${tokensSaid(group.tokensOut)} out`,
                      accountingSaid(group.steps, true),
                      group.partly ? 'partly reported' : '',
                    ]
                      .filter((part) => part.length > 0)
                      .join(' · ')}
                  </span>
                </button>
                {isFolded
                  ? null
                  : group.steps.map((step) => (
                      <button
                        key={step.seq}
                        id={`step-${step.seq}`}
                        type="button"
                        className={`chronicleRow chronicleRow--${step.status}${chosen?.seq === step.seq ? ' chronicleRow--on' : ''}`}
                        aria-current={chosen?.seq === step.seq ? 'true' : undefined}
                        onClick={() => setSelected(step.seq)}
                      >
                        <span className="chronicleRow__kind">{kindSaid(step)}</span>
                        <span className="chronicleRow__summary">{step.tool.length > 0 && step.kind === 'tool' ? `${toolSaid(step)}: ${step.summary}` : step.summary}</span>
                        <span className="chronicleRow__duration">{durationSaid(step.durationMs)}</span>
                        <span className="chronicleRow__tokens">{billable(step) ? (step.tokensIn === null && step.tokensOut === null ? NOT_REPORTED : `${tokensSaid(step.tokensIn)} / ${tokensSaid(step.tokensOut)}`) : ''}</span>
                        <span className="chronicleRow__cost">{billable(step) ? costSaid(step.cost) : ''}</span>
                        <span className="chronicleRow__status">{step.status}</span>
                      </button>
                    ))}
              </div>
            )
          })}
          {nextSeq !== null ? (
            <button type="button" className="btn" onClick={more}>
              Load more
            </button>
          ) : null}
          {moreFailed.length > 0 ? (
            <p className="hint" role="alert">
              The next steps could not be read: {moreFailed.replace(/\.$/, '')}. The steps above are as read.
            </p>
          ) : null}
        </div>

        <aside className="chronicleInspector" aria-label="Inspector">
          {chosen === null ? (
            <p className="hint">Choose a step to see its events.</p>
          ) : (
            <>
              <p className="chronicleInspector__title">
                {chosen.kind} · seq {chosen.seqs.join(', ')} · {chosen.ts}
                {chosen.endedTs !== null ? ` to ${chosen.endedTs}` : ''}
              </p>
              <div className="chronicleInspector__tabs" role="group" aria-label="Show as">
                {VIEWS.map((one) => (
                  <button key={one.id} type="button" className={view === one.id ? 'chip chip--on' : 'chip'} aria-pressed={view === one.id} onClick={() => setView(one.id)}>
                    {one.label}
                  </button>
                ))}
              </div>
              {view === 'request' && sent === null ? <p className="hint chronicleInspector__unrecorded">{REQUEST_NOT_RECORDED}</p> : null}
              {view === 'request' && sent !== null ? <SentRequestShown request={sent} /> : null}
              {inspected
                .filter((one) => chosen.seqs.includes(one.seq))
                .map((one) =>
                  one.event === null ? (
                    <p key={one.seq} className="hint">
                      {one.said}
                    </p>
                  ) : (
                    <pre key={one.seq} className="chronicleInspector__event">
                      {view === 'raw' ? JSON.stringify(one.event) : JSON.stringify(one.event, null, 2)}
                    </pre>
                  ),
                )}
            </>
          )}
        </aside>
      </div>
      </PageCard>
    </section>
  )
}

export function NoSessionChosen({ onClose }: { onClose: () => void }) {
  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape' && !event.defaultPrevented) onClose()
    }
    document.addEventListener('keydown', onKeyDown)
    return () => document.removeEventListener('keydown', onKeyDown)
  }, [onClose])

  return (
    <section className="chroniclePage" aria-label="Chronicle">
      <PageGlow />
      <header className="chroniclePage__head">
        <button type="button" className="btn" onClick={onClose}>
          Back to the chat
        </button>
        <h2 className="chroniclePage__title">Chronicle</h2>
      </header>
      <div className="chroniclePage__notShown" role="status">
        <h3 className="chroniclePage__notShownHead">{NO_SESSION_CHOSEN}</h3>
        <p className="hint">{HOW_TO_CHOOSE_ONE}</p>
      </div>
    </section>
  )
}

function sessionSpan(steps: Step[]): string {
  const starts = steps.map((step) => step.tsMs).filter((at): at is number => at !== null)
  const ends = steps.map((step) => step.endedTsMs ?? step.tsMs).filter((at): at is number => at !== null)
  if (starts.length === 0 || ends.length === 0) return 'Every step of the session: model calls, tools, permissions and what each cost.'
  return `Over ${durationSaid(Math.max(...ends) - Math.min(...starts))} of the session.`
}
