const BASELINES = ['monospace', 'serif', 'sans-serif'] as const
const PROBE_TEXT = 'mmmmmmmmmmlli'
const PROBE_SIZE = '72px'
const CONTROL = 'zzGibberishFontName9137zz'

function widths(context: CanvasRenderingContext2D, family: string | null) {
  return BASELINES.map((baseline) => {
    context.font = family
      ? `${PROBE_SIZE} "${family}", ${baseline}`
      : `${PROBE_SIZE} ${baseline}`
    return context.measureText(PROBE_TEXT).width
  })
}

export function availableFonts(candidates: string[]): string[] {
  const canvas = document.createElement('canvas')
  const context = canvas.getContext('2d')
  if (!context) return candidates

  const base = widths(context, null)
  const control = widths(context, CONTROL)

  const substituting = control.some((value, index) => value !== base[index])
  if (substituting) return candidates

  const found = candidates.filter((family) =>
    widths(context, family).some((value, index) => value !== base[index]),
  )

  return found.length > 0 ? found : candidates
}
