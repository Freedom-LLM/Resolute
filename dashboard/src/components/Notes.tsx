import { PageActionButton, PageActionInput } from './PageActions'
import { usePageGrantsForTheSession } from './decideAsk'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import NoteBrowser from './NoteBrowser'
import Markdown from './Markdown'
import Confirm, { leavingWithoutSaving } from './Confirm'
import { PlusIcon, SearchIcon } from './Icons'
import { store } from '../daemon'
import { listIn } from '../answered'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { useSubmitOnce } from '../submitOnce'
import { PageCard, PageFrame, counted } from './PageFrame'
import {
  BoldIcon,
  ItalicIcon,
  StrikeIcon,
  InlineCodeIcon,
  LinkIcon,
  QuoteBlockIcon,
  BulletListIcon,
  NumberListIcon,
  TaskListIcon,
  CodeBlockIcon,
  RuleIcon,
  TableIcon,
} from './NoteIcons'
import { noun, plural } from '../plural'

const ILLEGAL = /[\\/:*?"<>|]/g

const FENCE = '```'
const VIEWS: { id: 'write' | 'split' | 'read'; label: string }[] = [
  { id: 'write', label: 'Write' },
  { id: 'split', label: 'Split' },
  { id: 'read', label: 'Read' },
]

const TABLE_BLOCK = '| Column | Column |\n| --- | --- |\n|  |  |'

export type NoteFile = {
  id: string
  title: string
  folder: string
  updated: string
  body: string
  file?: string
}

export function keyOf(folder: string, title: string): string {
  return folder.length > 0 ? folder + '/' + title : title
}

function asNote(raw: unknown): NoteFile {
  const row = raw as Record<string, unknown>
  const title = String(row.title ?? '')
  const folder = String(row.folder ?? '')
  const modified = Number(row.modified ?? 0)
  return {
    id: keyOf(folder, title),
    title,
    folder,
    updated: modified > 0 ? new Date(modified * 1000).toISOString().slice(0, 10) : '',
    body: '',
    file: fileOf(row.path),
  }
}

function fileOf(path: unknown): string {
  const held = typeof path === 'string' ? path : ''
  return held.slice(held.lastIndexOf('/') + 1)
}

export function folderNameFor(raw: string): string | null {
  const clean = raw.trim().replace(ILLEGAL, '-').replace(/^\.+/, '')
  return clean.length > 0 ? clean : null
}

export function fileNameFor(title: string): string {
  const clean = title.trim().replace(ILLEGAL, '-')
  return clean.length > 0 ? clean + '.md' : 'untitled.md'
}

export default function Notes({
  onDirty,
  onCloseOverlay,
}: {
  onDirty: (dirty: boolean) => void
  onCloseOverlay: () => void
}) {
  const canDelete = usePageGrantsForTheSession()
  const [readNotes, setNotes] = useState<NoteFile[] | null>(null)
  const notes = useMemo(() => readNotes ?? [], [readNotes])
  const onceSave = useSubmitOnce()
  const onceFolder = useSubmitOnce()
  const folderOnce = onceFolder(() => {
    if (newFolder === null) return
    return createFolder(newFolder).then((made) => {
      if (made === null) return
      setFolder(made)
      setNewFolder(null)
    })
  })
  const onceRemove = useSubmitOnce()
  const [failed, setFailed] = useState<string | null>(null)
  const [currentId, setCurrentId] = useState<string | null>(null)
  const [title, setTitle] = useState('')
  const [body, setBody] = useState('')
  const [saved, setSaved] = useState<string | null>(null)
  const [stored, setStored] = useState<{
    folder: string
    title: string
    version: string
    file: string
  } | null>(null)
  const [removing, setRemoving] = useState(false)
  const [pending, setPending] = useState<NoteFile | null | 'new' | 'browse'>(null)
  const [browsing, setBrowsing] = useState(true)
  const [folders, setFolders] = useState<string[]>([])
  const [listFailed, setListFailed] = useState<string | null>(null)

  const reload = useCallback(async () => {
    try {
      const listed = await store('notes', 'list', { sort: 'recent' })
      const rows = listIn(listed, 'notes', 'notes')
      setNotes(rows.map(asNote))
      const held = await store('notes', 'folders')
      const named = listIn(held, 'folders', 'folders')
      setFolders(
        named
          .map((raw) => String((raw as Record<string, unknown>).name ?? ''))
          .filter((name) => name.length > 0)
          .sort((a, b) => a.localeCompare(b)),
      )
      setListFailed(null)
    } catch (err) {
      setListFailed(err instanceof Error ? err.message : String(err))
    }
  }, [])

  const reached = useTimesReached()
  const changed = useTimesChanged('notes')
  const carry = useCallback(
    (work: Promise<unknown>) =>
      work
        .then(() => reload())
        .then(() => setFailed(null))
        .catch((err: unknown) =>
          setFailed(err instanceof Error ? err.message : String(err)),
        ),
    [reload],
  )

  useEffect(() => {
    void reload()
  }, [reload, reached, changed])
  const [folder, setFolder] = useState('')
  const [newFolder, setNewFolder] = useState<string | null>(null)
  const [view, setView] = useState<'write' | 'split' | 'read'>('write')
  const editorRef = useRef<HTMLTextAreaElement>(null)
  const opening = useRef(0)

  const fileName = fileNameFor(title)
  const stamp = fileName + ' ' + folder + ' ' + body
  const dirty = saved !== stamp
  const words = body.trim() ? body.trim().split(/\s+/).length : 0
  const blank = title.trim().length === 0 && body.trim().length === 0

  useEffect(() => {
    onDirty(dirty && !blank)
  }, [dirty, blank, onDirty])

  function createFolder(raw: string): Promise<string | null> {
    const name = folderNameFor(raw)
    if (!name) return Promise.resolve(null)
    let made: string | null = null
    return carry(
      store('notes', 'folder.create', { folder: name }).then((data) => {
        const named = String(data.folder ?? '')
        made = named.length > 0 ? named : null
      }),
    ).then(() => made)
  }

  function open(note: NoteFile) {
    const mine = opening.current + 1
    opening.current = mine
    void store('notes', 'read', { folder: note.folder, title: note.title })
      .then((held) => {
        if (mine !== opening.current) return
        const body = String(held.body ?? '')
        setCurrentId(note.id)
        setTitle(note.title)
        setBody(body)
        setFolder(note.folder)
        setSaved(fileNameFor(note.title) + ' ' + note.folder + ' ' + body)
        setStored({
          folder: note.folder,
          title: note.title,
          version: String(held.version ?? ''),
          file: note.file ?? '',
        })
        setBrowsing(false)
        setFailed(null)
      })
      .catch((err: unknown) =>
        setFailed(err instanceof Error ? err.message : String(err)),
      )
  }

  function load(note: NoteFile | 'new') {
    if (note === 'new') {
      opening.current += 1
      setCurrentId(null)
      setTitle('')
      setBody('')
      setFolder('')
      setSaved(null)
      setStored(null)
      setBrowsing(false)
      return
    }
    open(note)
  }

  function revert() {
    const stored = notes.find((n) => n.id === currentId)
    if (stored) {
      open(stored)
      return
    }
    opening.current += 1
    setCurrentId(null)
    setTitle('')
    setBody('')
    setFolder('')
    setSaved(null)
    setStored(null)
  }

  function goBack() {
    revert()
    setBrowsing(true)
  }

  function cancel() {
    if (dirty && !blank) {
      setPending('browse')
      return
    }
    goBack()
  }

  function request(note: NoteFile | 'new') {
    if (dirty && !blank) {
      setPending(note)
      return
    }
    load(note)
  }

  function save() {
    const named = title.trim()
    if (named.length === 0) {
      setFailed('Title required.')
      return
    }
    const held = stored
    const mine = opening.current
    const here = () => mine === opening.current
    const renamed =
      held !== null && (held.folder !== folder || held.title !== named)
    const work =
      held === null
        ? store('notes', 'create', { folder, title: named, body })
        : renamed
          ? store('notes', 'save', {
              folder: held.folder,
              title: held.title,
              body,
              version: held.version,
            }).then((kept) => {
              if (here()) setStored({ folder: held.folder, title: held.title, version: String(kept.version ?? ''), file: fileOf(kept.path) })
              return store('notes', 'move', {
                folder: held.folder,
                title: held.title,
                to_folder: folder,
                to_title: named,
              }).then(
                (moved): Record<string, unknown> => ({ ...kept, path: moved.path, title: moved.title }),
                (err: unknown) => {
                  throw new Error(
                    `Saved as ${held.title}, and not renamed: ${err instanceof Error ? err.message : String(err)}`,
                  )
                },
              )
            })
          : store('notes', 'save', { folder, title: named, body, version: held.version })
    void work
      .then((kept) => {
        if (!here()) return reload()
        const kept_as = typeof kept.title === 'string' && kept.title.length > 0 ? kept.title : named
        setSaved(fileNameFor(kept_as) + ' ' + folder + ' ' + body)
        setStored({ folder, title: kept_as, version: String(kept.version ?? ''), file: fileOf(kept.path) })
        setCurrentId(keyOf(folder, kept_as))
        if (kept_as !== named) setTitle(kept_as)
        return reload()
      })
      .then(() => {
        if (here()) setFailed(null)
      })
      .catch((err: unknown) => {
        const said = err instanceof Error ? err.message : String(err)
        setFailed(here() ? said : `${named} was not saved: ${said}`)
      })
  }

  function remove() {
    if (!canDelete) return
    const held = stored
    if (held === null) return
    setRemoving(false)
    const mine = opening.current
    const here = () => mine === opening.current
    void store('notes', 'delete', { folder: held.folder, title: held.title, version: held.version })
      .then(() => {
        if (!here()) return reload()
        setStored(null)
        setCurrentId(null)
        setTitle('')
        setBody('')
        setFolder('')
        setSaved(null)
        setBrowsing(true)
        return reload()
      })
      .then(() => {
        if (here()) setFailed(null)
      })
      .catch((err: unknown) => {
        const said = err instanceof Error ? err.message : String(err)
        setFailed(here() ? said : `${held.title} was not deleted: ${said}`)
      })
  }

  function edit(
    fn: (
      text: string,
      start: number,
      end: number,
    ) => { text: string; start: number; end: number },
  ) {
    const node = editorRef.current
    if (!node) return
    const next = fn(body, node.selectionStart, node.selectionEnd)
    setBody(next.text)
    window.requestAnimationFrame(() => {
      node.focus()
      node.setSelectionRange(next.start, next.end)
    })
  }

  function wrap(open: string, close = open) {
    edit((text, start, end) => ({
      text:
        text.slice(0, start) + open + text.slice(start, end) + close + text.slice(end),
      start: start + open.length,
      end: end + open.length,
    }))
  }

  function prefix(make: (index: number) => string) {
    edit((text, start, end) => {
      const from = text.lastIndexOf('\n', start - 1) + 1
      const tail = text.indexOf('\n', end)
      const to = start === end ? (tail === -1 ? text.length : tail) : end
      const block = text
        .slice(from, to)
        .split('\n')
        .map((line, index) => make(index) + line)
        .join('\n')
      return {
        text: text.slice(0, from) + block + text.slice(to),
        start: from,
        end: from + block.length,
      }
    })
  }

  function insert(block: string) {
    edit((text, start, end) => {
      const before = text.slice(0, start)
      const pad = before.length === 0 || before.endsWith('\n') ? '' : '\n'
      const out = before + pad + block + '\n' + text.slice(end)
      const at = before.length + pad.length + block.length + 1
      return { text: out, start: at, end: at }
    })
  }

  const TOOLS = [
    { key: 'h1', label: 'Heading 1', text: 'H1', run: () => prefix(() => '# ') },
    { key: 'h2', label: 'Heading 2', text: 'H2', run: () => prefix(() => '## ') },
    { key: 'h3', label: 'Heading 3', text: 'H3', run: () => prefix(() => '### ') },
    { key: 'bold', label: 'Bold', Icon: BoldIcon, run: () => wrap('**') },
    { key: 'italic', label: 'Italic', Icon: ItalicIcon, run: () => wrap('*') },
    { key: 'strike', label: 'Strikethrough', Icon: StrikeIcon, run: () => wrap('~~') },
    { key: 'code', label: 'Inline code', Icon: InlineCodeIcon, run: () => wrap('`') },
    { key: 'link', label: 'Link', Icon: LinkIcon, run: () => wrap('[', '](url)') },
    {
      key: 'bullet',
      label: 'Bulleted list',
      Icon: BulletListIcon,
      run: () => prefix(() => '- '),
    },
    {
      key: 'number',
      label: 'Numbered list',
      Icon: NumberListIcon,
      run: () => prefix((index) => index + 1 + '. '),
    },
    {
      key: 'task',
      label: 'Task list',
      Icon: TaskListIcon,
      run: () => prefix(() => '- [ ] '),
    },
    { key: 'quote', label: 'Quote', Icon: QuoteBlockIcon, run: () => prefix(() => '> ') },
    {
      key: 'block',
      label: 'Code block',
      Icon: CodeBlockIcon,
      run: () => insert(FENCE + '\n\n' + FENCE),
    },
    { key: 'rule', label: 'Horizontal rule', Icon: RuleIcon, run: () => insert('---') },
    { key: 'table', label: 'Table', Icon: TableIcon, run: () => insert(TABLE_BLOCK) },
  ]

  return (
    <PageFrame
      label="Notes at a glance"
      stripe={false}
      stat={counted(readNotes === null ? null : notes.length)}
      statSaid={noun(notes.length, 'note')}
      heading={title.trim().length > 0 ? title : 'A new note'}
      line="Your own notes, kept as Markdown files you can open from any session."
    >
    <PageCard title={folder.length > 0 ? folder : 'Notes'}>
    <div className={browsing ? 'notes notes--browsing' : 'notes'}>
      <div className="notes__head">
        <label htmlFor="note-title" className="srOnly">
          Note title
        </label>
        <input
          id="note-title"
          className="notes__title"
          type="text"
          placeholder="Untitled note"
          value={title}
          onChange={(event) => setTitle(event.target.value)}
        />
        <button type="button" className="btn" onClick={() => setBrowsing(true)}>
          <SearchIcon />
          <span>Open</span>
        </button>

        <button type="button" className="btn" onClick={() => request('new')}>
          <PlusIcon />
          <span>New note</span>
        </button>
      </div>

      <div className="notes__path">
        <label htmlFor="note-folder" className="srOnly">
          Folder
        </label>
        <select
          id="note-folder"
          className="field select notes__folder"
          value={folder}
          onChange={(event) => {
            if (event.target.value === '__new__') {
              setNewFolder('')
              return
            }
            setFolder(event.target.value)
          }}
        >
          <option value="">Notes root</option>
          {folders.map((name) => (
            <option key={name} value={name}>
              {name}
            </option>
          ))}
          <option value="__new__">New folder...</option>
        </select>

        <span className="notes__file">
          {folder ? folder + '/' : ''}
          {fileName}
        </span>
      </div>

      {newFolder !== null ? (
        <div className="notes__newFolder">
          <label htmlFor="new-folder" className="srOnly">
            New folder name
          </label>
          <PageActionInput
            id="new-folder"
            className="field"
            autoFocus
            placeholder="Folder name"
            value={newFolder}
            onChange={(event) => setNewFolder(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault()
                folderOnce()
              }
              if (event.key === 'Escape') {
                event.preventDefault()
                setNewFolder(null)
              }
            }}
          />
          <PageActionButton
            type="button"
            className="btn btn--save"
            disabled={folderNameFor(newFolder) === null}
            onClick={folderOnce}
          >
            Create folder
          </PageActionButton>
          <button type="button" className="btn btn--cancel" onClick={() => setNewFolder(null)}>
            Cancel
          </button>
        </div>
      ) : null}

      <div className="ribbon" role="toolbar" aria-label="Markdown formatting">
        <span className="ribbon__views">
          {VIEWS.map((option) => (
            <button
              key={option.id}
              type="button"
              className={view === option.id ? 'chip chip--on' : 'chip'}
              aria-pressed={view === option.id}
              onClick={() => setView(option.id)}
            >
              {option.label}
            </button>
          ))}
          <span className="ribbon__split" aria-hidden />
        </span>

        {TOOLS.map(({ key, label, text, Icon, run }, index) => (
          <span key={key} className="ribbon__slot">
            {index === 3 || index === 8 || index === 12 ? (
              <span className="ribbon__split" aria-hidden />
            ) : null}
            <button
              type="button"
              className={text ? 'ribbon__btn ribbon__btn--text' : 'ribbon__btn'}
              title={label}
              aria-label={label}
              onClick={run}
            >
              {text ? text : Icon ? <Icon /> : null}
            </button>
          </span>
        ))}
      </div>

      <div className={'notes__stage notes__stage--' + view}>
        {view !== 'read' ? (
          <>
            <label htmlFor="note-body" className="srOnly">
              Note
            </label>
            <textarea
              id="note-body"
              ref={editorRef}
              className="notes__editor"
              spellCheck
              placeholder="Markdown."
              value={body}
              onChange={(event) => setBody(event.target.value)}
            />
          </>
        ) : null}

        {view !== 'write' ? (
          <div className="notes__preview">
            <Markdown text={body} />
          </div>
        ) : null}
      </div>

      <div className="notes__foot">
        <div className="editor__actions">
          <PageActionButton
            type="button"
            className="btn btn--save"
            disabled={!dirty}
            onClick={onceSave(save)}
          >
            Save
          </PageActionButton>
          <button type="button" className="btn btn--cancel" onClick={cancel}>
            Cancel
          </button>
          {stored === null ? null : (
            <button
              type="button"
              className="btn btn--danger"
              disabled={!canDelete}
              onClick={() => setRemoving(true)}
            >
              Delete
            </button>
          )}
        </div>
        <span className="notes__meta">
          {failed !== null ? failed + ' \u00b7 ' : ''}
          {plural(words, 'word')}, {plural(body.length, 'character')}
          {dirty ? '' : ', saved'}
        </span>
      </div>

      {browsing ? (
        <NoteBrowser
          notes={readNotes}
          listFailed={listFailed}
          folders={folders}
          onCreateFolder={createFolder}
          currentId={currentId}
          canReturn={currentId !== null || !blank}
          onCloseNotes={onCloseOverlay}
          onNew={() => request('new')}
          onOpen={(note) => request(note)}
          onClose={() => setBrowsing(false)}
        />
      ) : null}

      {removing && stored !== null && canDelete ? (
        <Confirm
          title="Delete this note"
          body={
            'Deletes ' +
            (stored.folder.length > 0 ? stored.folder + '/' : '') +
            (stored.file || fileNameFor(stored.title)) +
            ' from the note storage directory. It cannot be undone.'
          }
          confirmLabel="Delete it"
          keepLabel="Keep the note"
          onConfirm={onceRemove(remove)}
          onKeep={() => setRemoving(false)}
        />
      ) : null}

      {pending ? (
        <Confirm
          body={leavingWithoutSaving('this note')}
          confirmLabel={pending === 'browse' ? 'Discard and go back' : 'Discard and switch'}
          onConfirm={() => {
            if (pending === 'browse') goBack()
            else load(pending)
            setPending(null)
          }}
          onKeep={() => setPending(null)}
        />
      ) : null}
    </div>
    </PageCard>
    </PageFrame>
  )
}
