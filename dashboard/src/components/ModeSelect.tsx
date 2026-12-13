import { PageActionButton } from './PageActions'
import type { PageLevel } from './pageLevel'
import { useCallback, useEffect, useRef, useState } from 'react'
import { ChevronIcon, CheckIcon } from './Icons'
import { call, ok, reply, watch } from '../daemon'
import { listIn } from '../answered'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { useSubmitOnce } from '../submitOnce'
import { REBEL_CHOICE } from './RebelCard'

export const NO_MODE = 'Standard'
export const REBEL_SHOWN = 'REBEL'
const REBEL_MODE = 'rebel'
const TURN_REBEL_ON = '/rebel'

export const MODE_NEEDS_A_SESSION = 'A mode belongs to a session: start one with New session or open one from the list, then choose its mode here.'

export function isRebel(name: string): boolean {
  return name.toLowerCase() === REBEL_MODE
}

type Installed = { name: string; summary: string; activateLevel: PageLevel; deactivateLevel: PageLevel }

export default function ModeSelect({
  session,
  drivable,
  onRebel,
}: {
  session: string | null
  drivable: boolean
  onRebel?: (on: boolean) => void
}) {
  const [open, setOpen] = useState(false)
  const [installed, setInstalled] = useState<Installed[]>([])
  const [unreadable, setUnreadable] = useState<string[]>([])
  const [held, setActive] = useState<string[] | null>(null)
  const active = held ?? []
  const [refused, setRefused] = useState<string | null>(null)
  const [sending, setSending] = useState(false)

  const modesChanged = useTimesChanged('modes')
  const reached = useTimesReached()
  const [announced, setAnnounced] = useState(0)
  const oncePick = useSubmitOnce()

  useEffect(() => {
    return watch((message) => {
      if (message.type !== 'session.changed' || message.session_id !== session) return
      setAnnounced((seen) => seen + 1)
    })
  }, [session])

  const reading = useRef(0)

  const read = useCallback(async () => {
    const mine = reading.current + 1
    reading.current = mine
    const data = (await reply({ type: 'modes', session_id: session ?? '' })) as {
      installed?: unknown
      active?: unknown
      unreadable?: unknown
    }
    if (mine !== reading.current) return
    setUnreadable(Array.isArray(data.unreadable) ? data.unreadable.map(String) : [])
    const rows = listIn(data, 'installed', 'modes')
    setInstalled(
      rows.map((raw) => {
        const row = raw as Record<string, unknown>
        return { name: String(row.name ?? ''), summary: String(row.summary ?? ''), activateLevel: row.activate_level === 'write' ? 'write' : 'admin', deactivateLevel: row.deactivate_level === 'write' ? 'write' : 'admin' }
      }),
    )
    setActive(
      (Array.isArray(data.active) ? data.active : []).map((name) => String(name)),
    )
  }, [session])

  useEffect(() => {
    let dropped = false
    read()
      .then(() => {
        if (!dropped) setRefused(null)
      })
      .catch((err: unknown) => {
        if (dropped) return
        setRefused(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [read, reached, announced, modesChanged])

  const rebel = active.some(isRebel)
  const modesOnly = active.filter((name) => !isRebel(name))

  useEffect(() => {
    onRebel?.(rebel)
  }, [rebel, onRebel])

  const waiting = sending || held === null
  const mode =
    held === null
      ? refused === null
        ? 'Loading modes'
        : 'Modes not read'
      : rebel
        ? [REBEL_SHOWN, ...modesOnly].join(', ')
        : modesOnly.length > 0
          ? modesOnly.join(', ')
          : NO_MODE
  const names = [NO_MODE, ...installed.map((one) => one.name).filter((name) => !isRebel(name)), REBEL_CHOICE]
  const sameMode = (one: string, other: string) => one === other || (isRebel(one) && isRebel(other))
  function isOn(label: string): boolean {
    if (label === NO_MODE) return modesOnly.length === 0
    if (label === REBEL_CHOICE) return rebel
    return active.some((name) => sameMode(name, label))
  }
  function levelFor(next: string): PageLevel {
    if (next === REBEL_CHOICE) return rebel ? 'write' : 'admin'
    const wanted = next === NO_MODE ? [] : [next]
    const off = active.filter(name => !wanted.some(held => sameMode(held, name)) && (next === NO_MODE || !isRebel(name)))
    const on = wanted.filter(name => !active.some(held => sameMode(held, name)))
    return off.some(name => (installed.find(mode => sameMode(mode.name, name))?.deactivateLevel ?? 'write') !== 'write') || on.some(name => installed.find(mode => sameMode(mode.name, name))?.activateLevel !== 'write') ? 'admin' : 'write'
  }

  const wrapRef = useRef<HTMLDivElement>(null)
  const triggerRef = useRef<HTMLButtonElement>(null)
  const menuRef = useRef<HTMLDivElement>(null)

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
      menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]:not(:disabled)') ?? [],
    )
    const checked = nodes.find((node) => node.getAttribute('aria-checked') === 'true')
    const target = checked ?? nodes[0]
    target?.focus()
  }, [open])

  function close(returnFocus: boolean) {
    setOpen(false)
    if (returnFocus) triggerRef.current?.focus()
  }

  async function switchRebel() {
    if (rebel) {
      await ok({ type: 'mode.set', session_id: session ?? '', mode: REBEL_MODE, activate: false })
    } else {
      const answered = await call({ type: 'input', session_id: session ?? '', text: TURN_REBEL_ON })
      const refusal = answered.find((one) => one.type === 'error')
      if (refusal) throw new Error(String(refusal.message ?? ''))
    }
    await read()
  }

  async function change(next: string) {
    if (next === REBEL_CHOICE) return switchRebel()
    const fresh = (await reply({ type: 'modes', session_id: session ?? '' })) as { active?: unknown }
    const inForce = (Array.isArray(fresh.active) ? fresh.active : []).map((name) => String(name))
    const wanted = next === NO_MODE ? [] : [next]
    const turnOff = inForce.filter((held) => !wanted.some(name => sameMode(held, name)) && (next === NO_MODE || !isRebel(held)))
    const turnOn = wanted.filter((held) => !inForce.some(name => sameMode(held, name)))
    const turnedOff: string[] = []
    const set = (mode: string, activate: boolean) =>
      ok({ type: 'mode.set', session_id: session ?? '', mode: isRebel(mode) ? REBEL_MODE : installed.find(held => sameMode(held.name, mode))?.name ?? mode, activate })
    const putBack = async (err: unknown): Promise<never> => {
      const said = err instanceof Error ? err.message : String(err)
      const back: string[] = []
      const stuck: string[] = []
      for (const held of turnedOff) {
        try {
          await set(held, true)
          back.push(held)
        } catch {
          stuck.push(held)
        }
      }
      const after = [
        back.length > 0 ? `${back.join(', ')}, turned off to make the switch, ${back.length === 1 ? 'was' : 'were'} turned back on.` : '',
        stuck.length > 0 ? `${stuck.join(', ')} ${stuck.length === 1 ? 'was' : 'were'} turned off to make the switch and could not be turned back on, so ${stuck.length === 1 ? 'it is' : 'they are'} off.` : '',
      ].filter((part) => part.length > 0)
      throw new Error([said, ...after].join(' '))
    }
    for (const name of turnOff) {
      try {
        await set(name, false)
      } catch (err) {
        await putBack(err)
      }
      turnedOff.push(name)
    }
    for (const name of turnOn) {
      try {
        await set(name, true)
      } catch (err) {
        await putBack(err)
      }
    }
    await read()
  }

  function pick(next: string) {
    close(true)
    setSending(true)
    return change(next)
      .then(() => setRefused(null))
      .catch((err: unknown) => {
        const said = err instanceof Error ? err.message : String(err)
        setRefused(said)
        return read().catch((again: unknown) =>
          setRefused(
            `${said} The modes could not be read again (${again instanceof Error ? again.message : String(again)}), so the mode shown may not be the one in force.`,
          ),
        )
      })
      .finally(() => setSending(false))
  }

  function onMenuKeyDown(event: React.KeyboardEvent<HTMLDivElement>) {
    const nodes = Array.from(
      menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]:not(:disabled)') ?? [],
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
    <div className="modeSelect" ref={wrapRef}>
      <button
        type="button"
        ref={triggerRef}
        className={['pill modePill', open ? 'modePill--open' : '', rebel ? 'modePill--rebel' : ''].filter(Boolean).join(' ')}
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={session !== null && (!drivable || waiting)}
        onClick={() => {
          if (session === null) {
            setRefused(MODE_NEEDS_A_SESSION)
            return
          }
          setOpen((v) => !v)
        }}
      >
        <span className="modePill__name">{mode}</span>
        <ChevronIcon className="modePill__caret" />
      </button>
      {refused !== null ? (
        <span className="modelSelect__said" role="alert">
          {refused}
        </span>
      ) : null}

      {open ? (
        <div
          className="menu menu--up"
          role="menu"
          ref={menuRef}
          aria-label="Mode"
          onKeyDown={onMenuKeyDown}
        >
          {unreadable.length > 0 ? (
            <p className="menuItem__note">
              {unreadable.length.toLocaleString()} mode{unreadable.length === 1 ? '' : 's'} not read: {unreadable.join('; ')}
            </p>
          ) : null}
          {names.map((label) => (
            <PageActionButton
              needed={levelFor(label)}
              key={label}
              type="button"
              role="menuitemradio"
              aria-checked={isOn(label)}
              tabIndex={-1}
              className={[
                'menuItem',
                isOn(label) ? 'menuItem--on' : '',
                label === REBEL_CHOICE ? 'menuItem--rebel' : '',
              ].filter(Boolean).join(' ')}
              onClick={oncePick(() => pick(label))}
            >
              <CheckIcon className="menuItem__icon menuItem__check" />
              <span>{label}</span>
            </PageActionButton>
          ))}
        </div>
      ) : null}
    </div>
  )
}
