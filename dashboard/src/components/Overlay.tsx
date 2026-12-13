import { useEffect, useRef } from 'react'
import type { ReactNode } from 'react'
import { CloseIcon } from './Icons'
import { PageGlow } from './PageFrame'

export default function Overlay({
  title,
  onClose,
  children,
}: {
  title: string
  onClose: () => void
  children?: ReactNode
}) {
  const panelRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape' && !event.defaultPrevented) onClose()
    }
    document.addEventListener('keydown', onKeyDown)
    return () => document.removeEventListener('keydown', onKeyDown)
  }, [onClose])

  useEffect(() => {
    const opener = document.activeElement as HTMLElement | null
    panelRef.current?.focus()
    return () => {
      if (opener && opener.isConnected && typeof opener.focus === 'function') opener.focus()
    }
  }, [])

  return (
    <section
      className="overlay"
      role="dialog"
      aria-label={title}
      tabIndex={-1}
      ref={panelRef}
    >
      <PageGlow />
      <header className="overlay__bar">
        <h2 className="overlay__title">{title}</h2>
        <button
          type="button"
          className="overlay__close"
          aria-label={`Close ${title}`}
          onClick={onClose}
        >
          <CloseIcon />
        </button>
      </header>

      <div className="overlay__body">{children}</div>
    </section>
  )
}
