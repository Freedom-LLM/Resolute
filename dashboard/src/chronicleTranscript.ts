import { markedHidden } from './hiddenMarks'
import { plural } from './plural'

export type TranscriptStep = {
  seq: number
  seqs: number[]
  kind: string
  from: string
  via: string
  ts: string
  status: string
  turn: number | null
  tool: string
  nativeTool?: boolean | null
  durationMs: number | null
  tokensIn: number | null
  tokensOut: number | null
  cost: number | null
}

export type TranscriptEvent = { event: unknown; said: string }

export const A_CHOSEN_NAME = 'a name the model or a server chose'

export const MOST_BODY_BYTES = 64 * 1024
export const THE_OPERATOR_WROTE = 'The operator wrote:'

const encoder = new TextEncoder()
const decoder = new TextDecoder()

function plainWord(text: string): string {
  return text.replace(/[^A-Za-z0-9_.-]/g, '_')
}

export function labelOf(step: TranscriptStep): string {
  if (step.kind === 'user') return step.via.length > 0 ? `The operator wrote (via ${plainWord(step.via)}):` : THE_OPERATOR_WROTE
  const source = step.from.length > 0 ? `${plainWord(step.kind)} from ${plainWord(step.from)}` : plainWord(step.kind)
  const tool = step.tool.length > 0 ? `, tool ${plainWord(step.tool)}${step.nativeTool === false ? ` (${A_CHOSEN_NAME})` : ''}` : ''
  return `From ${source}${tool} (not the operator's words):`
}

export function bodyOf(event: unknown): string {
  const held = (event ?? {}) as { type?: unknown; payload?: Record<string, unknown> }
  const payload = held.payload ?? {}
  if (typeof payload.content === 'string' && Object.keys(payload).every((key) => ['content', 'from', 'storage', 'displayed'].includes(key))) {
    return payload.content
  }
  return JSON.stringify(payload, null, 2)
}

export function capped(body: string): { kept: string; more: number } {
  const bytes = encoder.encode(body)
  if (bytes.length <= MOST_BODY_BYTES) return { kept: body, more: 0 }
  const kept = decoder.decode(bytes.slice(0, MOST_BODY_BYTES)).replace(/�$/, '')
  return { kept, more: bytes.length - encoder.encode(kept).length }
}

export function fenced(body: string): string {
  const longest = Math.max(0, ...[...body.matchAll(/`+/g)].map((run) => run[0].length))
  const fence = '`'.repeat(Math.max(3, longest + 1))
  return `${fence}text\n${body}\n${fence}`
}

function said(value: number | null, unit: string): string {
  return value === null ? `${unit} not reported` : `${value.toLocaleString()} ${unit}`
}

export function transcriptOf(session: string, chain: string, steps: TranscriptStep[], events: Map<number, TranscriptEvent>): string {
  const lines: string[] = [`# Chronicle of session ${plainWord(session)}`, '', `Chain: ${markedHidden(chain).replace(/[`*_[\]<>]/g, ' ')}`, '']
  let turn: number | null | undefined
  for (const step of steps) {
    if (step.turn !== turn) {
      turn = step.turn
      lines.push(turn === null ? '## Between turns' : `## Turn ${turn}`, '')
    }
    const meta = [`seq ${step.seqs.join(', ')}`, plainWord(step.kind), plainWord(step.status), plainWord(step.ts)]
    if (step.durationMs !== null) meta.push(`${step.durationMs} ms`)
    if (step.kind === 'model') meta.push(said(step.tokensIn, 'tokens in'), said(step.tokensOut, 'tokens out'), step.cost === null ? 'cost not reported' : `cost $${step.cost}`)
    lines.push(`### ${meta.join(' · ')}`, '', `**${labelOf(step)}**`, '')
    for (const seq of step.seqs) {
      const held = events.get(seq)
      if (held === undefined) {
        lines.push(`(event ${seq} was not read)`, '')
        continue
      }
      if (held.event === null) {
        lines.push(fenced(markedHidden(held.said)), '')
        continue
      }
      const { kept, more } = capped(markedHidden(bodyOf(held.event)))
      lines.push(fenced(kept), '')
      if (more > 0) lines.push(`cut here: ${plural(more, 'byte')} more in the log (event ${seq})`, '')
    }
  }
  return lines.join('\n')
}
