import type { ReactNode } from 'react'
import { markedHidden } from '../hiddenMarks'
import { PromptGlyph } from './PromptIcons'
import { tileStyle } from './PromptColors'

export type ToolClass = 'evidence' | 'verification' | 'write' | 'neutral'
export type ToolState = 'working' | 'queued' | 'waiting' | 'done' | 'error' | 'unknown'

export type ToolTurn = {
  id: string
  kind: ToolClass
  name: string
  brief: string
  state: ToolState
  input: string
  result: string
  unknownClass?: string
  seq?: number
}

export const RESOLUTE_COLOR = '#771012'

export const CLASSES: Record<ToolClass, { label: string; icon: string; color: string }> = {
  evidence: { label: 'Evidence', icon: 'research', color: '#36708B' },
  verification: { label: 'Verification', icon: 'verify', color: '#2E6B63' },
  write: { label: 'Write', icon: 'draft', color: '#836429' },
  neutral: { label: 'Neutral', icon: 'terminal', color: '#565E66' },
}

const STATE_DOT: Record<ToolState, string> = {
  working: 'dot dot--running dot--pulse',
  queued: 'dot dot--running',
  waiting: 'dot dot--running',
  done: 'dot dot--ok',
  error: 'dot dot--failed',
  unknown: 'dot',
}

const STATE_WORD: Record<ToolState, string> = {
  working: 'Working',
  queued: 'Queued',
  waiting: 'Waiting for you',
  done: 'Done',
  error: 'Error',
  unknown: 'Outcome unknown',
}

export const IN_CHRONICLE = 'in Chronicle'

export default function ToolCall({ turn, chronicle }: { turn: ToolTurn; chronicle?: string }) {
  const meta = CLASSES[turn.kind] ?? CLASSES.neutral

  return (
    <details className={'tool tool--' + turn.state}>
      <summary className="tool__row">
        <span className="tool__icon" style={tileStyle(meta.color)}>
          <PromptGlyph id={meta.icon} size={16} />
        </span>

        <span className="tool__name">{turn.name}</span>
        <span className="tool__brief">{markedHidden(turn.brief)}</span>
        <span className="tool__class">
          {turn.unknownClass === undefined
            ? meta.label
            : turn.unknownClass.length > 0
              ? `${turn.unknownClass} (unknown class)`
              : ''}
        </span>

        <span className={'tool__state tool__state--' + turn.state}>
          <span className={STATE_DOT[turn.state]} aria-hidden />
          {STATE_WORD[turn.state]}
        </span>
      </summary>

      <div className="tool__body">
        <span className="tool__label">Input</span>
        <pre className="tool__pre">{markedHidden(turn.input)}</pre>

        {turn.state === 'working' || turn.state === 'queued' || turn.state === 'waiting' ? null : (
          <>
            <span className="tool__label">{turn.state === 'error' ? 'Error' : turn.state === 'unknown' ? 'Outcome' : 'Result'}</span>
            <pre className={turn.state === 'error' ? 'tool__pre tool__pre--error' : 'tool__pre'}>
              {markedHidden(turn.result)}
            </pre>
          </>
        )}
        {chronicle === undefined ? null : (
          <a className="inChronicle" href={chronicle}>
            {IN_CHRONICLE}
          </a>
        )}
      </div>
    </details>
  )
}

export function firstLineOf(text: string): string {
  return text.split('\n').map((line) => line.trim()).find((line) => line.length > 0) ?? ''
}

export function saidBar({ line, speaker, name, icon, summary, body }: { line: string; speaker: string; name: string; icon: ReactNode; summary: ReactNode; body: ReactNode }) {
  return (
    <details className={'tool tool--said ' + line}>
      <summary className="tool__row">
        <span className="srOnly">{speaker}</span>
        {icon}
        <span className="tool__name" aria-hidden="true">{name}</span>
        <span className="tool__brief tool__brief--said">{summary}</span>
      </summary>
      <div className="tool__body">{body}</div>
    </details>
  )
}
