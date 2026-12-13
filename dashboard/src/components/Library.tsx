import { PageActionButton } from './PageActions'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { PromptGlyph } from './PromptIcons'
import { tileStyle } from './PromptColors'
import PromptEditor from './PromptEditor'
import CategoryManager from './CategoryManager'
import MagneticCard from './MagneticCard'
import { SearchIcon, PlusIcon, StarsIcon, RenameIcon, LogIcon } from './Icons'
import { store } from '../daemon'
import { listIn } from '../answered'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { useSubmitOnce } from '../submitOnce'
import { carried } from '../carry'
import { saidUnderneath, underneath } from '../underneath'
import { PageCard, PageEmpty, PageFrame, counted } from './PageFrame'
import { noun, plural } from '../plural'

export type Prompt = {
  id: number
  name: string
  category: string
  description: string
  icon: string
  body: string
  color: string
  favorite: boolean
  uses: number
  version?: string
}

type View =
  | { mode: 'browse' }
  | { mode: 'edit'; prompt: Prompt | null }
  | { mode: 'categories' }

function asPrompt(raw: unknown): Prompt {
  const row = raw as Record<string, unknown>
  return {
    id: Number(row.id ?? 0),
    name: String(row.name ?? ''),
    category: String(row.category ?? ''),
    description: String(row.description ?? ''),
    icon: String(row.icon ?? ''),
    body: String(row.body ?? ''),
    color: String(row.color ?? ''),
    favorite: row.favorite === true,
    uses: Number(row.uses ?? 0),
    version: row.version === undefined ? undefined : String(row.version),
  }
}

export default function Library({ onUse }: { onUse: (text: string) => void }) {
  const [read, setPrompts] = useState<Prompt[] | null>(null)
  const prompts = useMemo(() => read ?? [], [read])
  const [query, setQuery] = useState('')
  const [category, setCategory] = useState('')
  const [favOnly, setFavOnly] = useState(false)
  const [view, setView] = useState<View>({ mode: 'browse' })
  const viewRef = useRef(view)
  viewRef.current = view
  const leaveIfStill = (from: View) => {
    if (viewRef.current === from) setView({ mode: 'browse' })
  }
  const [actionFailed, setFailed] = useState<string | null>(null)
  const [readFailed, setReadFailed] = useState<string | null>(null)
  const failed = actionFailed ?? readFailed

  const listing = useRef(0)
  const reload = useCallback(async () => {
    const mine = listing.current + 1
    listing.current = mine
    const data = await store('prompts', 'list')
    if (mine !== listing.current) return
    const rows = listIn(data, 'prompts', 'prompts')
    setPrompts(rows.map(asPrompt))
  }, [])

  const refresh = useCallback(
    () =>
      reload()
        .then(() => setReadFailed(null))
        .catch((err: unknown) => setReadFailed(err instanceof Error ? err.message : String(err))),
    [reload],
  )

  const reached = useTimesReached()
  const changed = useTimesChanged('prompts')
  const carry = useCallback(
    (work: Promise<unknown>): Promise<boolean> => carried(work, reload, setFailed, setReadFailed),
    [reload],
  )

  useEffect(() => {
    void refresh()
  }, [refresh, reached, changed])

  const categories = useMemo(() => {
    const names = new Set<string>()
    prompts.forEach((p) => {
      if (p.category) names.add(p.category)
    })
    return [...names].sort((a, b) => a.localeCompare(b))
  }, [prompts])

  const categoryRows = useMemo(
    () =>
      categories.map((name) => ({
        name,
        count: prompts.filter((p) => p.category === name).length,
      })),
    [categories, prompts],
  )

  const looseCount = prompts.filter((p) => !p.category).length

  const onceDelete = useSubmitOnce()

  function renameCategory(from: string, to: string): Promise<boolean> {
    return carry(store('prompts', 'category.rename', { from, to })).then((kept) => {
      if (kept) setCategory((active) => (active === from ? to : active))
      return kept
    })
  }

  function deleteCategory(name: string): Promise<boolean> {
    return carry(store('prompts', 'category.delete', { name })).then((kept) => {
      if (kept) setCategory((active) => (active === name ? '' : active))
      return kept
    })
  }

  const results = useMemo(() => {
    const term = query.trim().toLowerCase()
    let list = prompts.slice()

    if (category) list = list.filter((p) => p.category === category)

    if (favOnly) {
      const pinned = list.filter((p) => p.favorite)
      const used = list
        .filter((p) => !p.favorite && p.uses > 0)
        .sort((a, b) => b.uses - a.uses)
      list = pinned.concat(used).slice(0, 10)
    }

    if (term) {
      list = list.filter((p) =>
        `${p.name} ${p.category} ${p.description} ${p.body}`.toLowerCase().includes(term),
      )
    }

    return list
  }, [prompts, query, category, favOnly])

  const using = useRef(false)
  function use(prompt: Prompt) {
    if (using.current) return
    using.current = true
    let used: string | null = null
    void carry(
      store('prompts', 'use', { id: prompt.id }).then((data) => {
        used = asPrompt(data).body
      }),
    )
      .then((kept) => {
        if (kept && used !== null) onUse(used)
      })
      .finally(() => {
        using.current = false
      })
  }

  const held = underneath(view.mode === 'edit' ? view.prompt : null, read)

  function save(value: Prompt): Promise<void> {
    const fields = {
      name: value.name,
      category: value.category,
      description: value.description,
      icon: value.icon,
      body: value.body,
      color: value.color,
      favorite: value.favorite,
    }
    const from = viewRef.current
    return carry(
      value.id > 0
        ? store('prompts', 'update', { id: value.id, ...fields, ...(held.version === undefined ? {} : { version: held.version }) })
        : store('prompts', 'create', fields),
    ).then((kept) => {
      if (kept) leaveIfStill(from)
    })
  }

  if (view.mode === 'categories') {
    return (
      <CategoryManager
        refused={failed}
        rows={categoryRows}
        looseCount={looseCount}
        onRename={renameCategory}
        onDelete={deleteCategory}
        onBack={() => setView({ mode: 'browse' })}
      />
    )
  }

  if (view.mode === 'edit') {
    return (
      <PromptEditor
        prompt={view.prompt}
        categories={categories}
        refused={failed}
        notice={saidUnderneath('prompt', held)}
        onSave={save}
        onCancel={() => setView({ mode: 'browse' })}
        onDelete={(id) =>
          onceDelete(() => {
            const from = viewRef.current
            const version = view.mode === 'edit' ? view.prompt?.version : undefined
            return carry(store('prompts', 'delete', { id, ...(version === undefined ? {} : { version }) })).then((kept) => {
              if (kept) leaveIfStill(from)
            })
          })()
        }
      />
    )
  }

  const favorites = read === null ? null : prompts.filter((prompt) => prompt.favorite).length
  return (
    <PageFrame
      label="Prompt library at a glance"
      stripe={false}
      stat={counted(read === null ? null : prompts.length)}
      statSaid={noun(prompts.length, 'prompt')}
      heading={favorites === null ? 'Prompt library' : `${favorites.toLocaleString()} favorite${favorites === 1 ? '' : 's'} · ${categories.length.toLocaleString()} categor${categories.length === 1 ? 'y' : 'ies'}`}
      line="Prompts you keep for reuse; choosing one puts it in the message box."
    >
    <PageCard title={category === '' ? 'All prompts' : category}>
    <div className="library">
      <div className="library__bar">
        <div className="library__search">
          <SearchIcon className="library__searchIcon" />
          <label htmlFor="library-search" className="srOnly">
            Search prompts
          </label>
          <input
            id="library-search"
            className="library__input"
            type="text"
            placeholder="Search names, descriptions and prompt text"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
        </div>

        <button
          type="button"
          className={favOnly ? 'btn btn--on' : 'btn'}
          aria-pressed={favOnly}
          onClick={() => setFavOnly((v) => !v)}
        >
          <StarsIcon />
          <span>Favorites</span>
        </button>

        <button
          type="button"
          className="btn"
          onClick={() => setView({ mode: 'categories' })}
        >
          <LogIcon />
          <span>Categories</span>
        </button>

        <button
          type="button"
          className="btn btn--primary"
          onClick={() => setView({ mode: 'edit', prompt: null })}
        >
          <PlusIcon />
          <span>New prompt</span>
        </button>
      </div>

      <div className="library__cats">
        <button
          type="button"
          className={category === '' ? 'chip chip--on' : 'chip'}
          onClick={() => setCategory('')}
        >
          All
        </button>
        {categories.map((name) => (
          <button
            key={name}
            type="button"
            className={category === name ? 'chip chip--on' : 'chip'}
            onClick={() => setCategory(name)}
          >
            {name}
          </button>
        ))}
      </div>

      <div className="library__grid">
        {results.map((prompt) => (
          <MagneticCard key={prompt.id}>
            <PageActionButton
              type="button"
              className="card__use"
              title={prompt.body}
              onClick={() => use(prompt)}
            >
              <span className="card__icon" style={tileStyle(prompt.color)}>
                <PromptGlyph id={prompt.icon} size={22} />
              </span>
              <span className="card__text">
                <span className="card__name">
                  {prompt.name}
                  {prompt.favorite ? <span className="card__star">*</span> : null}
                </span>
                <span className="card__desc">{prompt.description}</span>
              </span>
            </PageActionButton>

            <div className="card__foot">
              <span className="card__meta">
                {prompt.category || 'Uncategorized'} &middot; {plural(prompt.uses, 'use')}
              </span>
              <button
                type="button"
                className="card__edit"
                aria-label={`Edit ${prompt.name}`}
                onClick={() => setView({ mode: 'edit', prompt })}
              >
                <RenameIcon />
              </button>
            </div>
          </MagneticCard>
        ))}

        {failed !== null ? (
          <p className="library__empty">{failed}</p>
        ) : read === null ? (
          <p className="library__empty">Reading the prompt library.</p>
        ) : results.length === 0 ? (
          <PageEmpty>
            <p className="library__empty">
              {prompts.length === 0
                ? 'No prompts yet.'
                : 'No prompts match that.'}
            </p>
          </PageEmpty>
        ) : null}
      </div>
    </div>
    </PageCard>
    </PageFrame>
  )
}
