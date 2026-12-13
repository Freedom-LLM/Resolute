import { PageActionButton } from './PageActions'
import { useEffect, useRef } from 'react'

export function leavingWithoutSaving(what: string): string {
  return 'Unsaved edits in ' + what + ' will be discarded.'
}

export default function Confirm({
  title = 'Unsaved changes',
  body,
  confirmLabel = 'Leave without saving',
  keepLabel = 'Keep editing',
  onConfirm,
  onKeep,
}: {
  title?: string
  body: string
  confirmLabel?: string
  keepLabel?: string
  onConfirm: () => void
  onKeep: () => void
}) {
  const keepRef = useRef<HTMLButtonElement>(null)

  useEffect(() => {
    keepRef.current?.focus()
  }, [])

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        event.stopPropagation()
        onKeep()
      }
    }
    document.addEventListener('keydown', onKeyDown, true)
    return () => document.removeEventListener('keydown', onKeyDown, true)
  }, [onKeep])

  return (
    <div className="confirm">
      <div
        className="confirm__box"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="confirm-title"
        aria-describedby="confirm-body"
      >
        <h3 className="confirm__title" id="confirm-title">
          {title}
        </h3>
        <p className="confirm__body" id="confirm-body">
          {body}
        </p>
        <div className="confirm__actions">
          <PageActionButton needed="read" type="button" className="btn btn--discard" onClick={onConfirm}>
            {confirmLabel}
          </PageActionButton>
          <button
            type="button"
            className="btn btn--primary"
            ref={keepRef}
            onClick={onKeep}
          >
            {keepLabel}
          </button>
        </div>
      </div>
    </div>
  )
}
