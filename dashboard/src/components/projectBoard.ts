import { clockFor } from './schedule'
import { listIn } from '../answered'
import { plural } from '../plural'
export type Who = { kind: string; name: string; session_id?: string }

export type Check = {
  text: string
  person: boolean
  passed: boolean
  proof: string
  by: Who | null
  at: string | null
}

export type Border = 'red' | 'amber' | 'sage' | null

export type Card = {
  id: string
  title: string
  detail: string
  parent: string | null
  owner: Who | null
  session_id: string | null
  column: 'next' | 'doing' | 'waiting' | 'done' | 'dropped'
  checks: Check[]
  passed: number
  total: number
  border: Border
  blocks: string[]
  added_at: string
  added_by: Who
  updated_at: string
}

export type Progress = { passed: number; total: number; percent: number | null; partial?: boolean }

export type Goal = Card & {
  cards: Card[]
  progress: Progress
  slope: 'downhill' | 'uphill' | 'level'
  shifts_left: number | null
}

export type OwnerRow = {
  owner: Who
  doing: string[]
  queued: string[]
  waiting: string[]
  last_seen: string | null
  idle_minutes: number | null
}

export type Shift = {
  start: string
  end: string
  by: string[]
  records: number
  checks_passed: number
  cards_done: string[]
  goals: { card: string; from_percent: number | null; to_percent: number | null }[]
  handoff: string | null
  authors: { name: string; kind: string }[]
}

export type NeedsYou = {
  kind: 'decision' | 'question' | 'permission' | 'session_question' | 'review'
  text: string
  card: string | null
  goal: string | null
  from: Who
  since: string
  holds: number
  border: Border
  seq?: number
  options?: string[]
  session_id?: string
  call_id?: string
  tool?: string
  summary?: string
  whole?: string
  grant_scope?: string
  folder_scope?: string
  facts?: string[]
  details?: string[]
  prompt_kind?: string
  heading?: string
  confirm?: boolean
  needs_user_password?: boolean
}

export type Ruling = { seq: number; text: string; by: Who; card: string | null; at: string; reviewed: boolean }

export type SessionsOpen = {
  open: number
  working: number
  waiting_for_you: number
  waiting_on_permission: number
  waiting_on_question: number
  starting: number
  said: string
}

export type Board = {
  project: { path: string; name: string; lead: Who | null; live_sessions: number; sessions?: SessionsOpen; coordinator: Coordinator | null; coordinator_file?: string | null }
  progress: Progress
  pace: { per_shift: number; shifts_left: number | null }
  bars: { start: string; passed: number }[]
  needs_you: NeedsYou[]
  goals: Goal[]
  owners: OwnerRow[]
  shifts: Shift[]
  briefing: { last: Shift | null; done: string[]; next: string[]; handoff: string | null }
  rulings: Ruling[]
  unreadable: number[]
  definition_unreadable?: string | null
  missing?: string | null
}

export type LogRecord = {
  seq: number
  ts: string
  by: Who
  action: 'add' | 'assign' | 'check' | 'note'
  card?: string | null
  title?: string
  checks?: { text: string; person: boolean }[]
  owner?: Who | null
  index?: number
  passed?: boolean
  proof?: string
  text?: string
  kind?: string
  answers?: number | null
}

export type OpenAsk = { seq: number; text: string; options: string[]; by: Who; at: string }

export type CardReport = { card: Card; goal: string | null; records: LogRecord[]; asks: OpenAsk[]; sessions: string[]; files: string[]; files_truncated?: boolean }

export type ProjectSetting = { key: string; value: string | null }

export type Asked = { session_id: string; started: boolean }

export type LogPage = { records: LogRecord[]; more: boolean; unreadable: number }

export type ShiftReport = { shift: Shift; records: LogRecord[]; cards: Card[] }

export const COLUMNS: { id: Card['column']; label: string }[] = [
  { id: 'next', label: 'Next' },
  { id: 'doing', label: 'Doing' },
  { id: 'waiting', label: 'Waiting on you' },
  { id: 'done', label: 'Done' },
]

export const SHIFT_GAP_MS = 3 * 60 * 60 * 1000

function partIn(answer: unknown, field: string, what: string): Record<string, unknown> {
  const held = answer !== null && typeof answer === 'object' ? (answer as Record<string, unknown>)[field] : undefined
  if (held !== null && typeof held === 'object' && !Array.isArray(held)) return held as Record<string, unknown>
  throw new Error(`The daemon answered without the ${what}.`)
}

export function asBoard(answer: unknown): Board {
  partIn(answer, 'project', "project's name and path")
  partIn(answer, 'progress', "board's progress")
  partIn(answer, 'pace', "board's pace")
  const briefing = partIn(answer, 'briefing', "board's briefing")
  listIn(answer, 'bars', "board's progress bars")
  listIn(answer, 'needs_you', 'items that need you')
  listIn(answer, 'goals', "board's goals")
  listIn(answer, 'owners', "board's owners")
  listIn(answer, 'shifts', "board's shifts")
  listIn(answer, 'rulings', "board's rulings")
  listIn(answer, 'unreadable', "board's unreadable lines")
  listIn(briefing, 'done', "briefing's finished cards")
  listIn(briefing, 'next', "briefing's next cards")
  return answer as Board
}

export function recordsMissing(board: Board): string | null {
  return typeof board.missing === 'string' && board.missing.length > 0 ? board.missing : null
}

export function definitionUnread(board: Board): string | null {
  return typeof board.definition_unreadable === 'string' && board.definition_unreadable.trim().length > 0 ? board.definition_unreadable : null
}

export function cardsById(board: Board): Map<string, Card> {
  const out = new Map<string, Card>()
  for (const goal of board.goals) {
    out.set(goal.id, goal)
    for (const card of goal.cards) out.set(card.id, card)
  }
  return out
}

export const LABEL_LIMIT = 48

export const CLAMP_AT = 240

function cut(text: string, at: number): string {
  const held = Array.from(text)
  return held.length <= at ? text : held.slice(0, at).join('').trimEnd() + '…'
}

export function optionLabels(options: string[], limit = LABEL_LIMIT): string[] {
  const chars = options.map((option) => Array.from(option))
  const tails = options.map(() => 0)
  const labelOf = (index: number) => {
    const held = chars[index]
    if (held.length <= limit) return options[index]
    if (tails[index] === 0) return cut(options[index], limit)
    const head = Math.min(20, held.length)
    if (head + tails[index] >= held.length) return options[index]
    return held.slice(0, head).join('').trimEnd() + ' … ' + held.slice(held.length - tails[index]).join('').trimStart()
  }
  for (;;) {
    const labels = options.map((_, index) => labelOf(index))
    let grew = false
    labels.forEach((label, index) => {
      const clash = labels.some((other, at) => at !== index && other === label && options[at] !== options[index])
      if (clash && label !== options[index]) {
        tails[index] = tails[index] === 0 ? 20 : tails[index] + 8
        grew = true
      }
    })
    if (!grew) {
      return labels.map((label, index) => (options.indexOf(options[index]) !== index ? `${label} (option ${index + 1})` : label))
    }
  }
}

export type Coordinator = { session_id: string; running: boolean; state: string | null; last_turn_failed: boolean }

export type CoordinatorView = { tone: 'none' | 'working' | 'waiting' | 'failed' | 'ended'; pill: string; after: string }

export function coordinatorView(coordinator: Coordinator | null): CoordinatorView {
  if (coordinator === null) return { tone: 'none', pill: 'No coordinator yet', after: '' }
  if (coordinator.last_turn_failed) return { tone: 'failed', pill: 'Its last turn reached no answer', after: 'Its last turn reached no answer.' }
  const state = coordinator.running ? coordinator.state ?? '' : ''
  if (state === 'running' || state === 'created' || state === 'queued') return { tone: 'working', pill: 'Coordinator working', after: 'It is working on it.' }
  if (state.startsWith('waiting_') || state === 'detached') return { tone: 'waiting', pill: 'Coordinator waiting for you', after: 'It is waiting for you.' }
  return { tone: 'ended', pill: 'Coordinator ended', after: 'It has ended.' }
}

export function whoText(who: Who): string {
  if (who.kind === 'daemon') return 'Resolute'
  return `${who.name} (${who.kind === 'person' ? 'person' : who.kind === 'agent' ? 'agent' : who.kind})`
}

export { plural }

export function borderClass(border: Border): string {
  return border === 'red' ? ' pp--red' : border === 'amber' ? ' pp--amber' : border === 'sage' ? ' pp--sage' : ''
}

export function dayOrNight(start: string): string {
  const hour = new Date(start).getUTCHours()
  return hour >= 7 && hour < 19 ? 'Day shift' : 'Night shift'
}

export function shortDate(ts: string): string {
  return new Date(ts).toLocaleDateString('en-US', { month: 'short', day: 'numeric', timeZone: 'UTC' })
}

export function whenShort(ts: string, now: number): string {
  const at = new Date(ts)
  if (!Number.isNaN(at.getTime()) && at.toISOString().slice(0, 10) === new Date(now).toISOString().slice(0, 10)) {
    return clockFor(String(at.getUTCHours()) + ':' + String(at.getUTCMinutes())) + ' UTC'
  }
  return shortDate(ts)
}

export function stillRunning(shift: Shift, now: number): boolean {
  return now - new Date(shift.end).getTime() < SHIFT_GAP_MS
}

export function hours(shift: Shift): number {
  return Math.max(1, Math.round((new Date(shift.end).getTime() - new Date(shift.start).getTime()) / 3600000))
}

export function crew(shift: Shift): string {
  const named = shift.authors.map((author) => whoText(author))
  if (named.length === 1) return `${named[0]} solo`
  return named.join(', ')
}

export function shiftTitle(shift: Shift, now: number): string {
  if (stillRunning(shift, now)) return `${dayOrNight(shift.start).replace(' shift', '')} shift now · so far`
  return `${dayOrNight(shift.start)}, ${shortDate(shift.start)} · ${crew(shift)} · ${hours(shift)} h`
}

export function shiftLine(shift: Shift, cards: Map<string, Card>): string {
  const moved = shift.goals.map(
    (goal) => `${cards.get(goal.card)?.title ?? goal.card} ${goal.from_percent === null ? 'unknown' : goal.from_percent + '%'} → ${goal.to_percent === null ? 'unknown' : goal.to_percent + '%'}`,
  )
  return [...moved, plural(shift.checks_passed, 'check') + ' passed', plural(shift.cards_done.length, 'card') + ' done'].join(' · ')
}

export function slopeHeadline(goals: Goal[]): string {
  const down = goals.filter((goal) => goal.slope === 'downhill' && goal.column !== 'dropped').map((goal) => goal.title)
  const up = goals.filter((goal) => goal.slope === 'uphill' && goal.column !== 'dropped').map((goal) => goal.title)
  if (goals.every((goal) => goal.column === 'dropped')) return 'Nothing on the board yet.'
  const list = (names: string[]) =>
    names.length <= 1 ? names.join('') : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`
  if (down.length === 0 && up.length === 0) return 'Level: no change in the newest shift.'
  if (up.length === 0) return `Downhill on ${list(down)}.`
  if (down.length === 0) return `Uphill on ${list(up)}.`
  return `Downhill on ${list(down)}; uphill on ${list(up)}.`
}

const WAITING_WORDS: Record<NeedsYou['kind'], [string, string]> = {
  decision: ['decision', 'decisions'],
  question: ['question', 'questions'],
  permission: ['permission prompt', 'permission prompts'],
  session_question: ['session question', 'session questions'],
  review: ['review', 'reviews'],
}

export function holdingBack(needs: NeedsYou[]): string | null {
  const holding = needs.filter((item) => item.border === 'red' || item.border === 'amber')
  if (holding.length === 0) return null
  const parts: string[] = []
  for (const kind of Object.keys(WAITING_WORDS) as NeedsYou['kind'][]) {
    const count = holding.filter((item) => item.kind === kind).length
    if (count > 0) parts.push(plural(count, WAITING_WORDS[kind][0], WAITING_WORDS[kind][1]))
  }
  const said = parts.length === 1 ? parts[0] : `${parts.slice(0, -1).join(', ')} and ${parts[parts.length - 1]}`
  return `Holding it back: ${said} waiting on you.`
}

export function holdsWords(item: NeedsYou): string {
  if (item.kind === 'permission' || item.kind === 'session_question') return 'a session is stopped on it now'
  if (item.border === 'red' && item.holds > 0) return `holding up ${plural(item.holds, 'card')} now`
  if (item.border === 'amber' && item.holds > 0) return `will hold up ${plural(item.holds, 'card')}`
  return 'nothing waits on it'
}

export function ignoredWords(data: unknown): string | null {
  const ignored = (data as { ignored_fields?: unknown } | null)?.ignored_fields
  if (!Array.isArray(ignored) || ignored.length === 0) return null
  return `Ignored by the daemon: ${ignored.map(String).join(', ')}.`
}

export function unreadableWords(lines: number[]): string {
  const capped = lines.length >= 200
  return `${capped ? `${lines.length.toLocaleString()} or more lines` : plural(lines.length, 'line')} of the project log not read: line ${lines.join(', ')}${capped ? ', and any after those' : ''}.`
}

export function etaWords(goal: Goal): string {
  if (goal.progress.percent === null) return goal.progress.partial ? 'Progress unknown; counts cover readable records only' : 'No checks defined'
  if (goal.progress.total > 0 && goal.progress.passed === goal.progress.total) return `${goal.progress.percent}% · done`
  if (goal.shifts_left === null) return `${goal.progress.percent}% · no pace yet`
  const left = Math.max(1, Math.ceil(goal.shifts_left))
  return `${goal.progress.percent}% · about ${plural(left, 'shift')}`
}

export function recordWords(record: LogRecord, cards: Map<string, Card>): string {
  const card = record.card ? cards.get(record.card) : undefined
  if (record.action === 'add') {
    const checks = record.checks ?? []
    return `added "${record.title ?? ''}"${checks.length > 0 ? `, ${plural(checks.length, 'check')}` : ''}`
  }
  if (record.action === 'assign') return record.owner ? `assigned to ${whoText(record.owner)}` : 'unassigned'
  if (record.action === 'check') {
    const check = card?.checks[record.index ?? -1]
    const named = check ? check.text : `check ${(record.index ?? 0) + 1}`
    const proof = record.proof ? ` (${record.proof})` : ''
    return `${record.passed ? 'check passed' : 'check went red'}: ${named}${proof}`
  }
  const lead: Record<string, string> = { ask: 'asked', ruling: 'ruled', handoff: 'handoff', drop: 'dropped' }
  const said = record.text ?? ''
  if (typeof record.answers === 'number') return `answered: ${said}`
  return lead[record.kind ?? ''] ? `${lead[record.kind ?? '']}: ${said}` : said
}

const AVATARS = ['pp-av--gold', 'pp-av--blue', 'pp-av--violet', 'pp-av--claret', 'pp-av--green']

export function avatarClass(name: string): string {
  let sum = 0
  for (const c of name) sum = (sum * 31 + (c.codePointAt(0) ?? 0)) % 9973
  return AVATARS[sum % AVATARS.length]
}
