export type Attachment = {
  role: string
  state: string
  closed: string | null
}

export type Frame = {
  type: string
  session_id?: unknown
  role?: unknown
  state?: unknown
  reason?: unknown
}

export const CONNECTING = 'Connecting to this session.'

export const READ_ONLY = 'Watching.'

export const TERMINAL = new Set(['killed', 'completed', 'failed'])

export const ENDED =
  'This session has ended. Read-only.'

const HOW_IT_ENDED: Record<string, string> = {
  completed: 'completed',
  failed: 'failed',
  killed: 'stopped',
}

const ENDED_AS = 'This session has ended ('

export const THE_DAEMON_SAYS_A_SESSION_HAS_ENDED = ' has ended. Start a new session with `resolute run`.'

export function isTheDaemonSayingItEnded(said: string | null): boolean {
  return said !== null && said.startsWith('Session ') && said.endsWith(THE_DAEMON_SAYS_A_SESSION_HAS_ENDED)
}

export function asThePageSaysIt(said: string | null): string | null {
  return isTheDaemonSayingItEnded(said) ? ENDED : said
}

export function saysItEnded(said: string | null): boolean {
  return said === ENDED || (said !== null && said.startsWith(ENDED_AS)) || isTheDaemonSayingItEnded(said)
}

export function endedSaying(state: string, reason: string): string {
  const how = HOW_IT_ENDED[state] ?? state
  const why = reason.length > 0 && reason !== state ? reason : ''
  const said = [how, why].filter((part) => part.length > 0).join(': ')
  return said.length > 0 ? `${ENDED_AS}${said}). Read-only.` : ENDED
}

export function isTerminal(frame: Frame): boolean {
  return (
    frame.type === 'closed' ||
    (frame.type === 'state' && TERMINAL.has(String(frame.state ?? '')))
  )
}

export const DETACHED =
  'This page is no longer attached. Reopen it from the sidebar.'

export function hearsItsQuestions(attachment: Attachment | undefined): boolean {
  return attachment === undefined || attachment.closed === null || !TERMINAL.has(attachment.state)
}

export function noteFrame(
  held: Record<string, Attachment>,
  frame: Frame,
): Record<string, Attachment> {
  const id = String(frame.session_id ?? '')
  if (id.length === 0) return held
  if (frame.type === 'attached') {
    return {
      ...held,
      [id]: { role: String(frame.role ?? ''), state: String(frame.state ?? ''), closed: null },
    }
  }
  if (frame.type === 'state' && TERMINAL.has(String(frame.state ?? ''))) {
    const known = held[id] ?? { role: '', state: '' }
    return {
      ...held,
      [id]: { role: known.role, state: String(frame.state), closed: String(frame.state) },
    }
  }
  if (frame.type === 'closed') {
    const known = held[id] ?? { role: '', state: '' }
    const reason = String(frame.reason ?? '')
    return {
      ...held,
      [id]: {
        role: known.role,
        state: String(frame.state ?? known.state),
        closed: reason.length > 0 ? reason : String(frame.state ?? 'closed'),
      },
    }
  }
  return held
}

export function drivable(attached: boolean, attachment: Attachment | null): boolean {
  return attached && attachment !== null && attachment.closed === null && attachment.role === 'interactive'
}

export function whyNot(attached: boolean, attachment: Attachment | null): string | null {
  if (!attached) return null
  if (attachment === null) return CONNECTING
  if (attachment.closed !== null) return attachment.state === 'detached' ? DETACHED : endedSaying(attachment.state, attachment.closed)
  if (attachment.role !== 'interactive') return READ_ONLY
  return null
}
