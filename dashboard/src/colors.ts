export const COLORS: { id: string; label: string }[] = [
  { id: 'blue', label: 'Blue' },
  { id: 'orange', label: 'Orange' },
  { id: 'green', label: 'Green' },
  { id: 'red', label: 'Red' },
  { id: 'tan', label: 'Tan' },
  { id: 'yellow', label: 'Yellow' },
]

export const DEFAULT_COLOR = 'blue'

export function colorIn(held: string | undefined): string {
  return COLORS.some((one) => one.id === held) ? (held as string) : DEFAULT_COLOR
}

export function showColor(id: string) {
  document.documentElement.dataset.color = colorIn(id)
}
