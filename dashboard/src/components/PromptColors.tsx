export type PromptColor = { id: string; label: string; hex: string }

export const PROMPT_COLORS: PromptColor[] = [
  { id: 'navy', label: 'Navy', hex: '#2A5480' },
  { id: 'sky', label: 'Sky', hex: '#36708B' },
  { id: 'teal', label: 'Teal', hex: '#2E6B63' },
  { id: 'forest', label: 'Forest', hex: '#33684A' },
  { id: 'olive', label: 'Olive', hex: '#5A6B33' },
  { id: 'brass', label: 'Brass', hex: '#836429' },
  { id: 'rust', label: 'Rust', hex: '#8A4A2B' },
  { id: 'brick', label: 'Brick', hex: '#8F3B3E' },
  { id: 'plum', label: 'Plum', hex: '#7A4269' },
  { id: 'graphite', label: 'Graphite', hex: '#565E66' },
]

const LIGHT_INK = '#F2EBE1'
const DARK_INK = '#10263E'

export function normalizeHex(raw: string): string | null {
  const value = raw.trim().replace(/^#/, '')
  if (/^[0-9a-fA-F]{3}$/.test(value)) {
    const [r, g, b] = value.split('')
    return `#${r}${r}${g}${g}${b}${b}`.toUpperCase()
  }
  if (/^[0-9a-fA-F]{6}$/.test(value)) return `#${value.toUpperCase()}`
  return null
}

function channels(hex: string): [number, number, number] {
  const v = hex.replace('#', '')
  return [
    parseInt(v.slice(0, 2), 16),
    parseInt(v.slice(2, 4), 16),
    parseInt(v.slice(4, 6), 16),
  ]
}

function luminance(hex: string): number {
  const [r, g, b] = channels(hex).map((c) => {
    const s = c / 255
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
  })
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}

function contrast(a: string, b: string): number {
  const la = luminance(a)
  const lb = luminance(b)
  const hi = Math.max(la, lb)
  const lo = Math.min(la, lb)
  return (hi + 0.05) / (lo + 0.05)
}

export function glyphInkFor(hex: string): string {
  return contrast(hex, LIGHT_INK) >= contrast(hex, DARK_INK) ? LIGHT_INK : DARK_INK
}

export function tileStyle(hex: string) {
  if (!hex) return undefined
  return { background: hex, color: glyphInkFor(hex) }
}
