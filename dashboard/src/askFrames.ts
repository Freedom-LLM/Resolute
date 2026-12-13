import type { Ask } from './components/PermissionAsk'
import type { ServerMessage } from './daemon'

export function askOf(message: ServerMessage): Ask {
  const facts = message.facts
  const details = message.details
  return {
    callId: String(message.call_id ?? ''),
    tool: String(message.tool ?? ''),
    grantScope: String(message.grant_scope ?? ''),
    folderScope: String(message.folder_scope ?? ''),
    whole: String(message.whole ?? ''),
    facts: Array.isArray(facts) ? facts.map((one) => String(one)) : [],
    details: Array.isArray(details) ? details.map((one) => String(one)) : [],
    kind: String(message.kind ?? ''),
    heading: String(message.heading ?? ''),
    confirm: message.confirm !== false,
    needsUserPassword: message.needs_user_password === true,
  }
}

export function toolCallOf(ask: Ask): string {
  return ask.callId.split(':question:')[0]
}

export function withoutResolved(asks: Record<string, Ask>, id: string, callId: string): Record<string, Ask> {
  if (asks[id]?.callId !== callId) return asks
  const next = { ...asks }
  delete next[id]
  return next
}

export function askedElsewhere(asks: Record<string, Ask>, onScreen: string | null): { id: string; ask: Ask }[] {
  return Object.entries(asks)
    .filter(([id]) => id !== onScreen)
    .map(([id, ask]) => ({ id, ask }))
}

export function asksWaiting(answer: unknown): Record<string, Ask> {
  const listed = (answer as { waiting?: unknown } | null)?.waiting
  const held: Record<string, Ask> = {}
  if (!Array.isArray(listed)) return held
  for (const item of listed) {
    const one = item as { kind?: unknown; session_id?: unknown; request?: unknown }
    if (one.kind !== 'permission' || typeof one.session_id !== 'string' || typeof one.request !== 'object' || one.request === null) continue
    held[one.session_id] = askOf(one.request as ServerMessage)
  }
  return held
}
