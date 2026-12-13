let typed = ''
let carried = ''
let started: string | null = null

export function typedWithNoSession(text: string): void {
  typed = text
}

export function carryToTheNewSession(): void {
  carried = typed
  typed = ''
  started = null
}

export function carriedDraft(): string {
  const text = carried
  carried = ''
  return text
}

export function newSessionStarted(id: string): void {
  started = id
}

export function startedByNewSession(id: string): boolean {
  const ours = started === id
  started = null
  return ours
}
