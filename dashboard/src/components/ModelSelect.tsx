import { PageActionButton, PageActionScope } from './PageActions'
import { useEffect, useRef, useState } from 'react'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { ChevronIcon, CheckIcon } from './Icons'
import { reply, watch } from '../daemon'
import { listIn } from '../answered'
import { useSubmitOnce } from '../submitOnce'
import { isTheDaemonSayingItEnded } from '../attachment'

export type Model = {
  id: string
  name: string
  backend: string
  window: number
}

const MAKERS: Record<string, string> = {
  'z-ai': 'Z.ai',
  openai: 'OpenAI',
  anthropic: 'Anthropic',
  google: 'Google',
  'meta-llama': 'Meta',
  mistralai: 'Mistral',
  qwen: 'Qwen',
  'x-ai': 'xAI',
  moonshotai: 'MoonshotAI',
  minimax: 'MiniMax',
  nousresearch: 'Nous',
  cohere: 'Cohere',
  microsoft: 'Microsoft',
  nvidia: 'NVIDIA',
  amazon: 'Amazon',
  perplexity: 'Perplexity',
}

const SHOUTED = new Set(['glm', 'gpt', 'llm', 'vl', 'oss', 'r1', 'v3', 'qwq', 'ai', 'it'])

function wordOf(word: string): string {
  if (SHOUTED.has(word.toLowerCase())) return word.toUpperCase()
  if (/^\d/.test(word)) return word
  return word.charAt(0).toUpperCase() + word.slice(1)
}

export function modelLabel(model: { id: string; name: string }): string {
  if (model.name.length > 0 && model.name !== model.id) return model.name
  const slug = /^([a-z0-9][a-z0-9-]*)\/([^/\s]+)$/.exec(model.id)
  if (slug === null) return model.name.length > 0 ? model.name : model.id
  const [plain, variant] = slug[2].split(':')
  const maker = MAKERS[slug[1]] ?? slug[1].split('-').map(wordOf).join(' ')
  const named = plain.split('-').map(wordOf).join(' ')
  return `${maker}: ${named}${variant ? ` (${variant})` : ''}`
}

export default function ModelSelect({
  session = null,
  drivable = false,
  ended = false,
  chosen,
  onChoose,
}: {
  session?: string | null
  drivable?: boolean
  ended?: boolean
  chosen: string
  onChoose: (id: string) => void
}) {
  const [open, setOpen] = useState(false)
  const [read, setModels] = useState<Model[] | null>(null)
  const models = read ?? []
  const [said, setSaid] = useState('')
  const [problems, setProblems] = useState<string[]>([])
  const [switching, setSwitching] = useState('')
  const [moved, setMoved] = useState(0)
  const [refused, setRefused] = useState('')
  const [canServe, setCanServe] = useState<string[] | null>(null)

  const wrapRef = useRef<HTMLDivElement>(null)
  const triggerRef = useRef<HTMLButtonElement>(null)
  const menuRef = useRef<HTMLDivElement>(null)

  const reached = useTimesReached()
  const changed = useTimesChanged('settings', 'models')
  const oncePick = useSubmitOnce()

  useEffect(() => {
    if (session === null) return
    return watch((message) => {
      if (message.session_id !== session) return
      const landed = message.type === 'event' && (message.event as { type?: unknown } | undefined)?.type === 'model_change'
      if (landed) setRefused('')
      if (message.type === 'session.changed' || landed) setMoved((seen) => seen + 1)
    })
  }, [session])

  useEffect(() => {
    let dropped = false
    if (session !== null && ended) return
    Promise.all([reply({ type: 'models' }), session === null ? null : reply({ type: 'status', session_id: session }).then(
      (data) => ({ data, failed: '' }),
      (err: unknown) => ({ data: null, failed: err instanceof Error ? err.message : String(err) }),
    )])
      .then(([data, status]) => {
        if (dropped) return
        const held = data as { models?: unknown; chosen?: unknown; problems?: unknown }
        const rows = listIn(held, 'models', 'models')
        setModels(
          rows.map((raw) => {
            const row = raw as Record<string, unknown>
            return {
              id: String(row.id ?? ''),
              name: String(row.name ?? ''),
              backend: String(row.backend ?? ''),
              window: Number(row.window ?? 0),
            }
          }),
        )
        setProblems(Array.isArray(held.problems) ? held.problems.map(String) : [])
        const served = (status?.data as { can_serve?: unknown } | null | undefined)?.can_serve
        setCanServe(session !== null && Array.isArray(served) && served.length > 0 ? served.map(String) : null)
        setSaid('')
        if (status !== null && status.failed.length > 0 && !isTheDaemonSayingItEnded(status.failed)) setSaid('Session model not read: ' + status.failed)
        const already = String((session === null ? held.chosen : (status?.data as { model?: unknown } | null)?.model) ?? '')
        if (already.length > 0 && already !== chosen) onChoose(already)
      })
      .catch((err: unknown) => {
        if (!dropped) setSaid(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [session, ended, chosen, onChoose, reached, changed, moved])

  useEffect(() => {
    setRefused('')
  }, [session])

  useEffect(() => {
    if (!open) return

    function onPointerDown(event: PointerEvent) {
      if (!wrapRef.current?.contains(event.target as Node)) setOpen(false)
    }

    document.addEventListener('pointerdown', onPointerDown)
    return () => document.removeEventListener('pointerdown', onPointerDown)
  }, [open])

  useEffect(() => {
    if (!open) return
    const nodes = Array.from(
      menuRef.current?.querySelectorAll<HTMLButtonElement>('[role^="menuitem"]:not(:disabled)') ?? [],
    )
    const checked = nodes.find((node) => node.getAttribute('aria-checked') === 'true')
    ;(checked ?? nodes[0])?.focus()
  }, [open, read])

  function close(returnFocus: boolean) {
    setOpen(false)
    if (returnFocus) triggerRef.current?.focus()
  }

  function onMenuKeyDown(event: React.KeyboardEvent<HTMLDivElement>) {
    const nodes = Array.from(
      menuRef.current?.querySelectorAll<HTMLButtonElement>('[role^="menuitem"]:not(:disabled)') ?? [],
    )
    if (nodes.length === 0) return

    const current = nodes.indexOf(document.activeElement as HTMLButtonElement)
    let next: number

    switch (event.key) {
      case 'Escape':
        event.preventDefault()
        close(true)
        return
      case 'Tab':
        close(false)
        return
      case 'ArrowDown':
        next = current === nodes.length - 1 ? 0 : current + 1
        break
      case 'ArrowUp':
        next = current <= 0 ? nodes.length - 1 : current - 1
        break
      case 'Home':
        next = 0
        break
      case 'End':
        next = nodes.length - 1
        break
      default:
        return
    }

    event.preventDefault()
    nodes[next]?.focus()
  }

  const showing = models.find((model) => model.id === chosen)

  function switchTo(session: string, id: string): Promise<void> {
    setSwitching(id)
    setRefused('')
    return reply({ type: 'model.set', session_id: session, model: id })
      .then((data) => {
        const now = String((data as { model?: unknown } | null)?.model ?? '')
        if (now.length === 0) {
          setRefused('Unconfirmed: which model the session serves now. Showing the last confirmed one.')
          return
        }
        onChoose(now)
      })
      .finally(() => setSwitching(''))
  }

  if (session !== null && ended) return null

  return (
    <PageActionScope needed={session === null ? 'admin' : 'write'}><div className="modelSelect" ref={wrapRef}>
      <PageActionButton
        type="button"
        ref={triggerRef}
        className="modelBtn"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={showing ? 'Model: ' + modelLabel(showing) : undefined}
        onClick={() => setOpen((v) => !v)}
      >
        <span className="modelBtn__name">
          {showing
            ? modelLabel(showing) + (session === null ? ' · Configured' : '')
            : read === null
              ? said.length > 0
                ? 'Models not read'
                : 'Loading models'
              : 'Select a model'}
        </span>
        <ChevronIcon />
      </PageActionButton>
      {switching.length > 0 ? (
        <span className="modelSelect__said modelSelect__said--quiet" role="status">
          Switching to {modelLabel(models.find((model) => model.id === switching) ?? { id: switching, name: '' })}
        </span>
      ) : null}
      {said.length > 0 ? (
        <span className="modelSelect__said" role="alert">
          {said}
        </span>
      ) : null}
      {refused.length > 0 ? (
        <span className="modelSelect__said" role="alert">
          {refused}
        </span>
      ) : null}

      {open ? (
        <div
          className="menu menu--up"
          role="menu"
          ref={menuRef}
          aria-label="Model"
          onKeyDown={onMenuKeyDown}
        >
          {read === null ? (
            <p className="menuItem__note">
              {said.length > 0 ? said : 'Loading models.'}
            </p>
          ) : null}
          {read !== null && problems.length > 0 ? (
            <p className="menuItem__note">
              {problems.length.toLocaleString()} model{problems.length === 1 ? '' : 's'} not read: {problems.join('; ')}
            </p>
          ) : null}
          {read === null || models.length > 0 ? null : problems.length > 0 ? (
            <p className="menuItem__note">No readable models.</p>
          ) : (
            <p className="menuItem__note">
              No model is set up yet. In Settings &gt; Providers, save a provider&apos;s key or a local server&apos;s address, then add its model.
            </p>
          )}
          {models.map((model) => {
            const late = session !== null && canServe !== null && !canServe.includes(model.id)
            return (
            <PageActionButton
              key={model.id}
              type="button"
              role="menuitemradio"
              aria-checked={model.id === chosen}
              tabIndex={-1}
              disabled={(session !== null && !drivable) || late}
              title={late ? 'Added after this session started. Available to new or resumed sessions.' : undefined}
              className={model.id === chosen ? 'menuItem menuItem--on' : 'menuItem'}
              onClick={oncePick(() => {
                close(true)
                const recorded = session === null
                  ? reply({ type: 'setting.set', key: 'starting_model', value: model.id }).then(() => {
                      onChoose(model.id)
                      setRefused('')
                    })
                  : switchTo(session, model.id)
                return recorded.catch((err: unknown) =>
                  setRefused(err instanceof Error ? err.message : String(err)),
                )
              })}
            >
              <CheckIcon className="menuItem__icon menuItem__check" />
              <span className="menuItem__name">{modelLabel(model)}</span>
              {late ? <span className="menuItem__note">added after this session started</span> : null}
            </PageActionButton>
            )
          })}
        </div>
      ) : null}
    </div></PageActionScope>
  )
}
