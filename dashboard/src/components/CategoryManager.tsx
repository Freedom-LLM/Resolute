import { PageActionButton, PageActionInput } from './PageActions'
import { usePageGrantsForTheSession } from './decideAsk'
import { useState } from 'react'
import { useSubmitOnce } from '../submitOnce'
import { RenameIcon, TrashIcon, CheckIcon, CloseIcon } from './Icons'
import { plural } from '../plural'

export type CategoryRow = { name: string; count: number }

export default function CategoryManager({
  rows,
  refused = null,
  looseCount,
  onRename,
  onDelete,
  onBack,
}: {
  rows: CategoryRow[]
  refused?: string | null
  looseCount: number
  onRename: (from: string, to: string) => Promise<boolean>
  onDelete: (name: string) => Promise<boolean>
  onBack: () => void
}) {
  const canDelete = usePageGrantsForTheSession()
  const once = useSubmitOnce()
  const [sending, setSending] = useState(false)
  const [renaming, setRenaming] = useState<string | null>(null)
  const [draft, setDraft] = useState('')
  const [confirming, setConfirming] = useState<string | null>(null)

  const taken = new Set(rows.map((r) => r.name))

  function startRename(name: string) {
    setConfirming(null)
    setRenaming(name)
    setDraft(name)
  }

  function commitRename(from: string) {
    const to = draft.trim()
    if (to.length === 0 || to === from) {
      setRenaming(null)
      return
    }
    setSending(true)
    return onRename(from, to)
      .then((kept) => { if (kept) setRenaming(null) })
      .finally(() => setSending(false))
  }


  return (
    <div className="editor">
      <div className="editor__head">
        <h3 className="editor__title">Categories</h3>
      </div>

      <div className="editor__body">
        {refused === null ? null : <p className="library__empty" role="alert">{refused}</p>}

        <div className="cats">
          {rows.map((row) => {
            const isRenaming = renaming === row.name
            const merges = isRenaming
              ? taken.has(draft.trim()) &&
                draft.trim() !== row.name
              : false

            return (
              <div key={row.name} className="cats__row">
                {isRenaming ? (
                  <>
                    <PageActionInput
                      className="field cats__input"
                      aria-label={'New name for ' + row.name}
                      disabled={sending}
                      autoFocus
                      value={draft}
                      onChange={(event) => setDraft(event.target.value)}
                      onKeyDown={(event) => {
                        if (event.key === 'Enter') {
                          event.preventDefault()
                          once(() => commitRename(row.name))()
                        }
                        if (event.key === 'Escape') {
                          event.preventDefault()
                          setRenaming(null)
                        }
                      }}
                    />
                    <span className="cats__count">
                      {merges ? `merges into ${draft.trim()}` : plural(row.count, 'prompt')}
                    </span>
                    <PageActionButton
                      type="button"
                      className="cats__act cats__act--ok"
                      aria-label="Confirm rename"
                      disabled={sending}
                      onClick={once(() => commitRename(row.name))}
                    >
                      <CheckIcon />
                    </PageActionButton>
                    <button
                      type="button"
                      className="cats__act cats__act--danger"
                      disabled={sending}
                      aria-label="Cancel rename"
                      onClick={() => setRenaming(null)}
                    >
                      <CloseIcon />
                    </button>
                  </>
                ) : confirming === row.name ? (
                  <>
                    <span className="cats__name">{row.name}</span>
                    <span className="cats__count cats__count--warn">
                      {plural(row.count, 'prompt')} {row.count === 1 ? 'stays' : 'stay'}, uncategorized
                    </span>
                    <PageActionButton
                      needed="admin"
                      type="button"
                      className="btn btn--danger cats__confirm" disabled={sending || !canDelete}
                      onClick={once(() => {
                        if (canDelete && confirming === row.name) {
                          setSending(true)
                          return onDelete(row.name)
                            .then((kept) => { if (kept) setConfirming(null) })
                            .finally(() => setSending(false))
                        }
                      })}
                    >
                      Delete category
                    </PageActionButton>
                    <button
                      type="button"
                      className="cats__act cats__act--danger"
                      disabled={sending}
                      aria-label="Keep category"
                      onClick={() => setConfirming(null)}
                    >
                      <CloseIcon />
                    </button>
                  </>
                ) : (
                  <>
                    <span className="cats__name">{row.name}</span>
                    <span className="cats__count">{plural(row.count, 'prompt')}</span>
                    <button
                      type="button"
                      className="cats__act"
                      disabled={sending}
                      aria-label={`Rename ${row.name}`}
                      onClick={() => startRename(row.name)}
                    >
                      <RenameIcon />
                    </button>
                    <button
                      type="button"
                      className="cats__act cats__act--danger"
                      aria-label={`Delete ${row.name}`}
                      disabled={sending || !canDelete}
                      onClick={() => {
                        if (!canDelete) return
                        setRenaming(null)
                        setConfirming(row.name)
                      }}
                    >
                      <TrashIcon />
                    </button>
                  </>
                )}
              </div>
            )
          })}

          {looseCount > 0 ? (
            <div className="cats__row cats__row--loose">
              <span className="cats__name">Uncategorized</span>
              <span className="cats__count">{plural(looseCount, 'prompt')}</span>
            </div>
          ) : null}

          {rows.length === 0 ? (
            <p className="library__empty">
              No categories yet.
            </p>
          ) : null}
        </div>
      </div>

      <div className="editor__foot">
        <div className="editor__actions">
          <button type="button" className="btn btn--primary" disabled={sending} onClick={onBack}>
            Back to library
          </button>
        </div>
      </div>
    </div>
  )
}
