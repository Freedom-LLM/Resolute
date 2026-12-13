import { PageActionButton, PageActionInput } from './PageActions'
import { useEffect, useId, useRef, useState } from 'react'
import { useSubmitOnce } from '../submitOnce'

const NAME_MAX = 80

export default function RenameSession({
  current,
  onRename,
  onCancel,
  refused = null,
}: {
  current: string
  onRename: (label: string) => Promise<void>
  onCancel: () => void
  refused?: string | null
}) {
  const onceRename = useSubmitOnce()
  const [sending, setSending] = useState(false)
  const renameOnce = onceRename(() => {
    setSending(true)
    return onRename(label).finally(() => setSending(false))
  })
  const id = useId()
  const [label, setLabel] = useState(current)
  const fieldRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    fieldRef.current?.focus()
    fieldRef.current?.select()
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
        role="dialog"
        aria-modal="true"
        aria-labelledby="rename-session-title"
      >
        <h3 className="confirm__title" id="rename-session-title">
          Rename session
        </h3>
        <label className="srOnly" htmlFor={id}>
          Session name
        </label>
        <PageActionInput
          id={id}
          ref={fieldRef}
          type="text"
          className="field confirm__field"
          spellCheck={false}
          autoComplete="off"
          maxLength={NAME_MAX}
          placeholder="Blank: directory name"
          value={label}
          onChange={(event) => setLabel(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault()
              renameOnce()
            }
          }}
        />
        {refused === null ? null : (
          <p className="ask__refused" role="status">
            {refused}
          </p>
        )}
        <div className="confirm__actions">
          <PageActionButton
            type="button"
            className="btn btn--primary"
            disabled={sending}
            onClick={renameOnce}
          >
            Rename
          </PageActionButton>
          <button type="button" className="btn btn--cancel" onClick={onCancel}>
            Cancel
          </button>
        </div>
      </div>
    </div>
  )
}
