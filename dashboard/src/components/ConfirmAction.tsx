import type { PageLevel } from './pageLevel'
import { PageActionButton } from './PageActions'
import { useEffect, useRef } from 'react'

export default function ConfirmAction({
  title,
  body,
  confirmLabel,
  onConfirm,
  onCancel,
  needed = 'write',
}: {
  title: string
  body: string
  confirmLabel: string
  onConfirm: () => void
  onCancel: () => void
  needed?: PageLevel
}) {
  const cancelRef = useRef<HTMLButtonElement>(null)

  useEffect(() => {
    cancelRef.current?.focus()
  }, [])

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape') {
        event.stopPropagation()
        onCancel()
      }
    }
    document.addEventListener('keydown', onKeyDown, true)
    return () => document.removeEventListener('keydown', onKeyDown, true)
  }, [onCancel])

  return (
    <div className="confirm">
      <div
        className="confirm__box"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="confirm-action-title"
        aria-describedby="confirm-action-body"
      >
        <h3 className="confirm__title" id="confirm-action-title">
          {title}
        </h3>
        <p className="confirm__body" id="confirm-action-body">
          {body}
        </p>
        <div className="confirm__actions">
          <PageActionButton needed={needed} type="button" className="btn btn--danger" onClick={onConfirm}>
            {confirmLabel}
          </PageActionButton>
          <button
            type="button"
            className="btn btn--primary"
            ref={cancelRef}
            onClick={onCancel}
          >
            Cancel
          </button>
        </div>
      </div>
    </div>
  )
}
