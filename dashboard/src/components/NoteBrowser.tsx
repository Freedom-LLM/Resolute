import { PageActionInput } from './PageActions'
import { useEffect, useMemo, useState } from 'react'

export const NOTES_AT_ONCE = 200
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { SearchIcon, CloseIcon, PlusIcon } from './Icons'
import type { NoteFile } from './Notes'
import { keyOf } from './Notes'
import { store } from '../daemon'
import { listIn } from '../answered'
import { plural } from '../plural'

type Sort = 'updated' | 'title' | 'folder'

const SORTS: { id: Sort; label: string }[] = [
  { id: 'updated', label: 'Recent' },
  { id: 'title', label: 'Name' },
  { id: 'folder', label: 'Folder' },
]

const BODIES_WERE_NOT_SEARCHED =
  'Only titles and folders were searched; contents could not be read: '

export default function NoteBrowser({
  notes: read,
  listFailed,
  folders,
  onCreateFolder,
  currentId,
  canReturn,
  onNew,
  onCloseNotes,
  onOpen,
  onClose,
}: {
  notes: NoteFile[] | null
  listFailed: string | null
  folders: string[]
  onCreateFolder: (raw: string) => Promise<string | null>
  currentId: string | null
  canReturn: boolean
  onNew: () => void
  onCloseNotes: () => void
  onOpen: (note: NoteFile) => void
  onClose: () => void
}) {
  const [term, setTerm] = useState('')
  const [hits, setHits] = useState<Map<string, string> | null>(null)
  const [searchFailed, setSearchFailed] = useState<string | null>(null)
  const [searching, setSearching] = useState(false)
  const [folder, setFolder] = useState('')
  const [sort, setSort] = useState<Sort>('updated')
  const [draftFolder, setDraftFolder] = useState<string | null>(null)
  const [shown, setShown] = useState(NOTES_AT_ONCE)
  const notes = useMemo(() => read ?? [], [read])

  const counts = useMemo(() => {
    const map = new Map<string, number>()
    notes.forEach((note) => {
      const key = note.folder || ''
      map.set(key, (map.get(key) ?? 0) + 1)
    })
    return map
  }, [notes])

  const reached = useTimesReached()
  const changed = useTimesChanged('notes')

  useEffect(() => {
    const needle = term.trim()
    if (needle.length === 0) {
      setHits(null)
      setSearchFailed(null)
      setSearching(false)
      return
    }
    let dropped = false
    setSearching(true)
    const timer = window.setTimeout(() => {
      void store('notes', 'search', { query: needle })
        .then((data) => {
          if (dropped) return
          setSearchFailed(null)
          const rows = listIn(data, 'hits', 'search results')
          const found = new Map<string, string>()
          for (const raw of rows) {
            const row = raw as Record<string, unknown>
            found.set(
              keyOf(String(row.folder ?? ''), String(row.title ?? '')),
              String(row.excerpt ?? ''),
            )
          }
          setHits(found)
        })
        .catch((err: unknown) => {
          if (dropped) return
          setHits(null)
          setSearchFailed(err instanceof Error ? err.message : String(err))
        })
        .finally(() => {
          if (!dropped) setSearching(false)
        })
    }, 150)
    return () => {
      dropped = true
      window.clearTimeout(timer)
    }
  }, [term, reached, changed])

  const results = useMemo(() => {
    let list = notes.slice()
    if (folder) list = list.filter((note) => note.folder === folder)

    const needle = term.trim().toLowerCase()
    if (needle) {
      list = list.filter(
        (note) =>
          `${note.title} ${note.folder}`.toLowerCase().includes(needle) ||
          (hits?.has(note.id) ?? false),
      )
    }

    list.sort((a, b) => {
      if (sort === 'title') return a.title.localeCompare(b.title)
      if (sort === 'folder') {
        const byFolder = a.folder.localeCompare(b.folder)
        return byFolder !== 0 ? byFolder : a.title.localeCompare(b.title)
      }
      return b.updated.localeCompare(a.updated)
    })

    return list
  }, [notes, folder, term, sort, hits])

  useEffect(() => {
    setShown(NOTES_AT_ONCE)
  }, [folder, term, sort])

  function clearSearch() {
    setTerm('')
  }

  return (
    <div className="browser">
      <div className="browser__bar">
        <div className="browser__search">
          <SearchIcon className="browser__searchIcon" />
          <label htmlFor="note-search" className="srOnly">
            Search notes
          </label>
          <input
            id="note-search"
            className="browser__input"
            type="text"
            placeholder="Search names, folders and contents"
            value={term}
            onChange={(event) => setTerm(event.target.value)}
          />
          {term ? (
            <button
              type="button"
              className="browser__clear"
              aria-label="Clear search"
              onClick={clearSearch}
            >
              <CloseIcon />
            </button>
          ) : null}
        </div>

        <button type="button" className="btn btn--save" onClick={onNew}>
          <PlusIcon />
          <span>New note</span>
        </button>

        {canReturn ? (
          <button type="button" className="btn" onClick={onClose}>
            Back to note
          </button>
        ) : null}

        <button
          type="button"
          className="iconBtn browser__close"
          aria-label="Close Notes"
          onClick={onCloseNotes}
        >
          <CloseIcon />
        </button>
      </div>

      <div className="browser__filters">
        <div className="browser__chips">
          <button
            type="button"
            className={folder === '' ? 'chip chip--on' : 'chip'}
            onClick={() => setFolder('')}
          >
            All folders
            {listFailed === null && read !== null ? (
              <span className="chip__count">{notes.length}</span>
            ) : null}
          </button>
          {folders.map((name) => (
            <button
              key={name}
              type="button"
              className={folder === name ? 'chip chip--on' : 'chip'}
              onClick={() => setFolder(name)}
            >
              {name}
              {listFailed === null && read !== null ? (
                <span className="chip__count">{counts.get(name) ?? 0}</span>
              ) : null}
            </button>
          ))}

          {draftFolder === null ? (
            <button
              type="button"
              className="chip chip--add"
              onClick={() => setDraftFolder('')}
            >
              <PlusIcon />
              <span>New folder</span>
            </button>
          ) : (
            <span className="chip__new">
              <label htmlFor="browser-new-folder" className="srOnly">
                New folder name
              </label>
              <PageActionInput
                id="browser-new-folder"
                className="chip__input"
                autoFocus
                placeholder="Folder name"
                value={draftFolder}
                onChange={(event) => setDraftFolder(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') {
                    event.preventDefault()
                    const asked = draftFolder
                    setDraftFolder(null)
                    void onCreateFolder(asked).then((made) => {
                      if (made) setFolder(made)
                    })
                  }
                  if (event.key === 'Escape') {
                    event.preventDefault()
                    setDraftFolder(null)
                  }
                }}
                onBlur={() => setDraftFolder(null)}
              />
            </span>
          )}
        </div>

        <div className="browser__sorts">
          {SORTS.map((option) => (
            <button
              key={option.id}
              type="button"
              className={sort === option.id ? 'chip chip--on' : 'chip'}
              onClick={() => setSort(option.id)}
            >
              {option.label}
            </button>
          ))}
        </div>
      </div>

      <p className="browser__count">
        {listFailed === null && read !== null
          ? results.length.toLocaleString() + ' of ' + plural(notes.length, 'note')
          : null}
      </p>

      <div className="browser__list">
        {results.slice(0, shown).map((note) => (
          <button
            key={note.id}
            type="button"
            className={note.id === currentId ? 'noteRow noteRow--on' : 'noteRow'}
            onClick={() => onOpen(note)}
          >
            <span className="noteRow__head">
              <span className="noteRow__title">{note.title}</span>
              <span className="noteRow__date">{note.updated ? `${note.updated} UTC` : ''}</span>
            </span>
            <span className="noteRow__path">
              {note.folder ? `${note.folder}/` : ''}
              {note.title}.md
            </span>
            <span className="noteRow__excerpt">
              {term.trim().length === 0
                ? note.folder
                : searching && hits === null
                  ? 'Searching…'
                  : (hits?.get(note.id) ?? '')}
            </span>
          </button>
        ))}

        {results.length > shown ? (
          <p className="browser__empty" role="status">
            Showing {shown.toLocaleString()} of {results.length.toLocaleString()}.{' '}
            <button type="button" className="btn" onClick={() => setShown((held) => held + NOTES_AT_ONCE)}>
              show {Math.min(NOTES_AT_ONCE, results.length - shown).toLocaleString()} more
            </button>
          </p>
        ) : null}

        {searchFailed !== null ? (
          <p className="browser__empty" role="status">
            {BODIES_WERE_NOT_SEARCHED + searchFailed}
          </p>
        ) : null}

        {listFailed !== null ? (
          <p className="browser__empty" role="status">
            {listFailed}
          </p>
        ) : read === null ? (
          <p className="browser__empty" role="status">
            Reading the notes folder.
          </p>
        ) : results.length === 0 ? (
          <p className="browser__empty">
            {notes.length === 0
              ? 'No notes yet.'
              : 'No notes match that.'}
          </p>
        ) : null}
      </div>
    </div>
  )
}
