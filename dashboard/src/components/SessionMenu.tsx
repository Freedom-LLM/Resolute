import { PageActionButton } from './PageActions'
import { usePageGrantsForTheSession } from './decideAsk'
import { useEffect, useRef, useState } from 'react'
import type { ComponentType } from 'react'
import { useSubmitOnce } from '../submitOnce'
import {
  StarsIcon,
  PinIcon,
  RenameIcon,
  LogIcon,
  StopIcon,
  TrashIcon,
} from './Icons'
import { reply } from '../daemon'
import ConfirmAction from './ConfirmAction'
import RenameSession from './RenameSession'

export type Session = {
  id: string
  label: string
  running: boolean
  state: string
  said?: string
  pinned: boolean
  project: string
  directory?: string
  named?: string
  waitsOnYou?: boolean
}

type Item = {
  key: string
  label: string
  Icon: ComponentType<{ className?: string }>
  danger?: boolean
}

function itemsFor(session: Session): Item[] {
  const items: Item[] = [
    { key: 'pin', label: session.pinned ? 'Unpin' : 'Pin', Icon: PinIcon },
    { key: 'rename', label: 'Rename', Icon: RenameIcon },
    { key: 'log', label: 'View log', Icon: LogIcon },
  ]

  if (session.running) {
    items.push({ key: 'stop', label: 'Stop session', Icon: StopIcon })
    items.push({ key: 'stopNow', label: 'Stop now', Icon: StopIcon, danger: true })
  } else {
    items.push({ key: 'delete', label: 'Delete', Icon: TrashIcon, danger: true })
  }
  return items
}

function spokenOf(session: Session): string {
  return session.directory && session.named === '' ? `${session.directory}, ${session.label}` : session.label
}

export const MENU_ROW_PX = 36

export function placeMenu(
  trigger: { top: number; bottom: number; right: number } | null,
  width: number,
  height: number,
  rows: number,
): { position: 'fixed'; right: number; top?: number; bottom?: number } | undefined {
  if (trigger === null) return undefined
  const tall = rows * MENU_ROW_PX + 8
  const right = Math.max(4, width - trigger.right)
  return trigger.bottom + 4 + tall <= height || trigger.top < tall
    ? { position: 'fixed', right, top: trigger.bottom + 4 }
    : { position: 'fixed', right, bottom: height - trigger.top + 4 }
}

export default function SessionMenu({
  session,
  onViewLog,
  onChanged,
  onRemoved,
}: {
  session: Session
  onViewLog: (id: string) => void
  onChanged: (said?: string) => void
  onRemoved?: (id: string) => void
}) {
  const canDelete = usePageGrantsForTheSession()
  const [open, setOpen] = useState(false)
  const [said, setSaid] = useState('')
  const [confirming, setConfirming] = useState<'forget' | 'stopNow' | null>(null)
  const onceAsk = useSubmitOnce()
  const [renaming, setRenaming] = useState(false)
  const [renameRefused, setRenameRefused] = useState<string | null>(null)
  const [at, setAt] = useState<ReturnType<typeof placeMenu>>(undefined)
  const wrapRef = useRef<HTMLDivElement>(null)
  const triggerRef = useRef<HTMLButtonElement>(null)
  const menuRef = useRef<HTMLDivElement>(null)

  const items = itemsFor(session).filter(item => item.key !== 'delete' || canDelete)

  function ask(
    message: Record<string, unknown> & { type: string; session_id: string },
    note?: (data: unknown) => string,
  ): Promise<boolean> {
    return reply(message)
      .then((data) => {
        const told = note === undefined ? '' : note(data)
        setSaid(told)
        onChanged(told)
        return true
      })
      .catch((err: unknown) => {
        setSaid(err instanceof Error ? err.message : String(err))
        return false
      })
  }

  function act(key: string) {
    close(true)
    if (key === 'log') {
      onViewLog(session.id)
      return
    }
    if (key === 'pin') {
      onceAsk(() => ask({ type: 'session.pin', session_id: session.id, pinned: !session.pinned }))()
      return
    }
    if (key === 'rename') {
      setRenaming(true)
      return
    }
    if (key === 'stop') {
      onceAsk(() =>
        ask({ type: 'end', session_id: session.id }, (data) =>
          (data as { closing?: unknown }).closing === 'at_next_turn_boundary'
            ? 'Stops after this turn. Stop now ends the running tool.'
            : '',
        ),
      )()
      return
    }
    if (key === 'stopNow') {
      setConfirming('stopNow')
      return
    }
    if (key === 'delete' && canDelete) {
      setConfirming('forget')
    }
  }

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
    const first = menuRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')
    first?.focus()
  }, [open])

  function close(returnFocus: boolean) {
    setOpen(false)
    if (returnFocus) triggerRef.current?.focus()
  }

  function onMenuKeyDown(event: React.KeyboardEvent<HTMLDivElement>) {
    const nodes = Array.from(
      menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [],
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

  return (
    <div className={open ? 'sessionMenu sessionMenu--open' : 'sessionMenu'} ref={wrapRef}>
      <button
        type="button"
        ref={triggerRef}
        className="sessionMenu__trigger"
        aria-label={`Actions for ${spokenOf(session)}`}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => {
          if (!open) setAt(placeMenu(triggerRef.current?.getBoundingClientRect() ?? null, window.innerWidth, window.innerHeight, items.length))
          setOpen((v) => !v)
        }}
      >
        <StarsIcon />
      </button>

      {open ? (
        <div
          className="menu"
          role="menu"
          ref={menuRef}
          style={at}
          aria-label={`Actions for ${spokenOf(session)}`}
          onKeyDown={onMenuKeyDown}
        >
          {items.map(({ key, label, Icon, danger }) => (
            <PageActionButton
              key={key}
              needed={key === 'log' ? 'read' : key === 'delete' ? 'admin' : 'write'}
              type="button"
              role="menuitem"
              tabIndex={-1}
              className={danger ? 'menuItem menuItem--danger' : 'menuItem'}
              onClick={() => act(key)}
            >
              <Icon className="menuItem__icon" />
              <span>{label}</span>
            </PageActionButton>
          ))}
        </div>
      ) : null}

      {said.length > 0 ? (
        <p className="sessionMenu__said" role="status">
          {said}
        </p>
      ) : null}

      {renaming ? (
        <RenameSession
          current={session.named ?? session.label}
          refused={renameRefused}
          onRename={(label) => {
            setRenameRefused(null)
            return reply({ type: 'session.rename', session_id: session.id, label })
              .then(() => {
                setRenaming(false)
                onChanged()
              })
              .catch((err: unknown) =>
                setRenameRefused(err instanceof Error ? err.message : String(err)),
              )
          }}
          onCancel={() => {
            setRenameRefused(null)
            setRenaming(false)
          }}
        />
      ) : null}

      {confirming === 'stopNow' ? (
        <ConfirmAction
          title={`Stop ${spokenOf(session)} now?`}
          body={
            'Ends the session and any running tool. A file being written may be left half written.'
          }
          confirmLabel="Stop it now"
          onConfirm={onceAsk(() => {
            setConfirming(null)
            return ask({ type: 'kill', session_id: session.id, force: false }, (data) => {
              const was = (data as { abandoned_from?: unknown } | null)?.abandoned_from
              return typeof was === 'string' && was.length > 0
                ? `${spokenOf(session)} was ${was} and is now stopped. Abandoned; its remaining work did not run.`
                : ''
            })
          })}
          onCancel={() => setConfirming(null)}
        />
      ) : null}

      {confirming === 'forget' && canDelete ? (
        <ConfirmAction
          title={`Remove ${spokenOf(session)}?`}
          body={
            "Removes the session's records and its sub-agent runs from this machine. Cannot be undone."
          }
          confirmLabel="Remove it"
          needed="admin"
          onConfirm={onceAsk(() => {
            setConfirming(null)
            return ask({ type: 'session.forget', session_id: session.id }, (data) => {
              const report = (data as { report?: unknown } | null)?.report
              return typeof report === 'string' ? report : ''
            }).then((removed) => {
              if (removed) onRemoved?.(session.id)
            })
          })}
          onCancel={() => setConfirming(null)}
        />
      ) : null}
    </div>
  )
}
