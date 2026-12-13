export function wholeCents(cost: number): string {
  const cents = Math.floor(Math.round(Math.max(0, cost) * 1_000_000) / 10_000)
  return `$${Math.floor(cents / 100)}.${String(cents % 100).padStart(2, '0')}`
}
