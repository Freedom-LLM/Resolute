export type Where = 'center' | 'nearest'

function scrollsOnItsOwn(node: HTMLElement): boolean {
  const { overflowY } = window.getComputedStyle(node)
  return (overflowY === 'auto' || overflowY === 'scroll') && node.scrollHeight > node.clientHeight
}

export function boxOf(element: HTMLElement): HTMLElement | null {
  for (let node = element.parentElement; node !== null && node !== document.body && node !== document.documentElement; node = node.parentElement) {
    if (scrollsOnItsOwn(node)) return node
  }
  return null
}

export function scrollInItsBox(element: HTMLElement | null | undefined, where: Where, behavior: ScrollBehavior = 'auto'): void {
  if (element === null || element === undefined) return
  const box = boxOf(element)
  if (box === null) return
  const row = element.getBoundingClientRect()
  const frame = box.getBoundingClientRect()
  const top = row.top - frame.top
  const bottom = row.bottom - frame.bottom
  const by = where === 'center' ? top - (box.clientHeight - row.height) / 2 : top < 0 ? top : bottom > 0 ? Math.min(bottom, top) : 0
  if (by !== 0) box.scrollTo({ top: box.scrollTop + by, behavior })
}
