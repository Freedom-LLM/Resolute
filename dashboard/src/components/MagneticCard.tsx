import { useRef } from 'react'
import type { ReactNode } from 'react'

export default function MagneticCard({
  className = 'card card--magnetic',
  children,
}: {
  className?: string
  children: ReactNode
}) {
  const ref = useRef<HTMLDivElement>(null)
  const box = useRef<DOMRect | null>(null)
  const pull = useRef(0)

  function enter() {
    const node = ref.current
    if (!node) return
    if (!window.matchMedia('(hover: hover) and (pointer: fine)').matches) return
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return

    const declared = getComputedStyle(node).getPropertyValue('--magnet-pull')
    pull.current = parseFloat(declared) || 0
    box.current = node.getBoundingClientRect()
  }

  function move(event: React.MouseEvent<HTMLDivElement>) {
    const node = ref.current
    const rect = box.current
    if (!node || !rect || pull.current === 0) return

    const dx = (event.clientX - (rect.left + rect.width / 2)) / (rect.width / 2)
    const dy = (event.clientY - (rect.top + rect.height / 2)) / (rect.height / 2)
    node.style.transform = `translate(${dx * pull.current}px, ${dy * pull.current}px)`
  }

  function leave() {
    const node = ref.current
    if (node) node.style.transform = ''
    box.current = null
  }

  return (
    <div
      ref={ref}
      className={className}
      onMouseEnter={enter}
      onMouseMove={move}
      onMouseLeave={leave}
    >
      {children}
    </div>
  )
}
