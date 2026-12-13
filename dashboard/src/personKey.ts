export function personKeySaid(body: unknown): string | null {
  const said = (body as { person_key?: unknown } | null)?.person_key
  return typeof said === 'string' && said.trim().length > 0 ? said : null
}

let heldUntilUnlocked: string | null = null

export function holdUntilUnlocked(said: string): void {
  heldUntilUnlocked = said
}

export function takeHeld(): string | null {
  const said = heldUntilUnlocked
  heldUntilUnlocked = null
  return said
}

export function peekHeld(): string | null {
  return heldUntilUnlocked
}
