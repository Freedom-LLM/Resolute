export function listIn(answer: unknown, field: string, what: string): unknown[] {
  const held = answer !== null && typeof answer === 'object' ? (answer as Record<string, unknown>)[field] : undefined
  if (Array.isArray(held)) return held
  throw new Error(`The daemon answered without the ${what}.`)
}
