const BYTES_PER_TOKEN = 4

export function characters(text: string): number {
  return [...text].length
}

export function roughTokens(text: string): number {
  return Math.floor(new TextEncoder().encode(text).length / BYTES_PER_TOKEN)
}

export function elapsedSaid(seconds: number): string {
  const whole = Math.max(0, Math.round(seconds))
  if (whole < 60) return whole + 's'
  return Math.floor(whole / 60) + 'm ' + (whole % 60) + 's'
}
