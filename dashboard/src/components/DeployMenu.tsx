import { PageActionButton, PageActionInput } from './PageActions'
import { useEffect, useRef, useState } from 'react'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { ChevronIcon } from './Icons'
import { reply } from '../daemon'
import { listIn } from '../answered'
import { useSubmitOnce } from '../submitOnce'

type Target = {
  id: string
  label: string
  destinationAskedFor: string
  configured: boolean
  handsOver: boolean
}

export const HANDED_OVER_SAYS = 'Questions now go to that device.'

export const HAND_OVER_NEEDS_CONTROL = 'Requires interactive control. This page only watches.'

export default function DeployMenu({
  session,
  drivable,
  watching = false,
}: {
  session: string | null
  drivable: boolean
  watching?: boolean
}) {
  const [open, setOpen] = useState(false)
  const [targets, setTargets] = useState<Target[]>([])
  const [chosen, setChosen] = useState<Target | null>(null)
  const [destination, setDestination] = useState('')
  const [said, setSaid] = useState('')
  const [asking, setAsking] = useState(false)
  const [couldNotAsk, setCouldNotAsk] = useState('')
  const [sending, setSending] = useState(false)
  const onceSend = useSubmitOnce()
  const sendOnce = onceSend(() => send())

  const wrapRef = useRef<HTMLDivElement>(null)
  const triggerRef = useRef<HTMLButtonElement>(null)
  const menuRef = useRef<HTMLDivElement>(null)

  const reached = useTimesReached()
  const changed = useTimesChanged('settings')

  useEffect(() => {
    if (!open) return
    let dropped = false
    setAsking(true)
    setCouldNotAsk('')
    reply({ type: 'deploy.targets' })
      .then((data) => {
        if (dropped) return
        const held = data as { targets?: unknown }
        const rows = listIn(held, 'targets', 'places this session can be sent')
        setTargets(
          rows.map((raw) => {
            const row = raw as Record<string, unknown>
            return {
              id: String(row.id ?? ''),
              label: String(row.label ?? ''),
              destinationAskedFor: String(row.destination_asked_for ?? ''),
              configured: row.configured === true,
              handsOver: row.hands_over === true,
            }
          }),
        )
      })
      .catch((err: unknown) => {
        if (!dropped) setCouldNotAsk(err instanceof Error ? err.message : String(err))
      })
      .finally(() => {
        if (!dropped) setAsking(false)
      })
    return () => {
      dropped = true
    }
  }, [open, reached, changed])

  useEffect(() => {
    if (!open) return

    function onPointerDown(event: PointerEvent) {
      if (!wrapRef.current?.contains(event.target as Node)) setOpen(false)
    }

    document.addEventListener('pointerdown', onPointerDown)
    return () => document.removeEventListener('pointerdown', onPointerDown)
  }, [open])

  useEffect(() => {
    if (!open || chosen !== null) return
    const first = menuRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')
    ;(first ?? menuRef.current)?.focus()
  }, [open, chosen])

  function close(returnFocus: boolean) {
    setOpen(false)
    setChosen(null)
    if (returnFocus) triggerRef.current?.focus()
  }

  function send() {
    if (chosen === null || session === null || sending) return
    const to = destination.trim()
    if (!drivable && !watching) {
      setSaid('This page cannot act on this session. Nothing sent.')
      return
    }
    if (!chosen.configured) {
      setSaid('No token is configured for ' + chosen.label + '. Nothing sent.')
      return
    }
    if (to.length === 0) {
      setSaid(chosen.destinationAskedFor + ' required.')
      return
    }
    setSending(true)
    setSaid('')
    return reply({
      type: 'deploy',
      session_id: session,
      platform: chosen.id,
      destination: to,
    })
      .then((data) => {
        const held = data as { parts?: unknown; continues?: unknown }
        const carries = typeof held.continues === 'string' ? held.continues : ''
        setSaid(
          (typeof held.parts === 'number' ? 'Sent in ' + String(held.parts) + ' message(s).' : 'Sent.') +
            (carries.length > 0 ? ' ' + carries : ''),
        )
        setChosen(null)
      })
      .catch((err: unknown) => {
        setSaid(err instanceof Error ? err.message : String(err))
      })
      .finally(() => setSending(false))
  }

  function handOver(target: Target) {
    if (session === null || sending) return
    if (!drivable) {
      setSaid(watching ? HAND_OVER_NEEDS_CONTROL : 'This page cannot act on this session. Nothing handed over.')
      return
    }
    setSending(true)
    setSaid('')
    return reply({ type: 'deploy', session_id: session, platform: target.id })
      .then((data) => {
        const held = data as { handed_to?: unknown }
        const to = typeof held.handed_to === 'string' && held.handed_to.length > 0 ? held.handed_to : target.label
        setSaid('Handed over to ' + to + '. ' + HANDED_OVER_SAYS)
      })
      .catch((err: unknown) => setSaid(err instanceof Error ? err.message : String(err)))
      .finally(() => setSending(false))
  }

  const anyDevice = targets.some((target) => target.handsOver)
  const deviceName = (target: Target) =>
    targets.reduce((same, other) => same + (other.handsOver && other.label === target.label ? 1 : 0), 0) > 1
      ? `${target.label} (device ${target.id.replace(/^device:/, '').slice(0, 8)})`
      : target.label
  const anyPlatform = targets.some((target) => !target.handsOver)

  function onMenuKeyDown(event: React.KeyboardEvent<HTMLDivElement>) {
    if (event.key === 'Escape') {
      event.preventDefault()
      close(true)
      return
    }
    if (event.key === 'Tab') {
      close(false)
      return
    }
    const nodes = Array.from(
      menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [],
    )
    if (nodes.length === 0) return

    const current = nodes.indexOf(document.activeElement as HTMLButtonElement)
    let next: number

    switch (event.key) {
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
    <div className="deploy" ref={wrapRef}>
      <button
        type="button"
        ref={triggerRef}
        className={open ? 'pill modePill modePill--open' : 'pill modePill'}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        <span>Deploy</span>
        <ChevronIcon className="modePill__caret" />
      </button>

      {open ? (
        <div
          className="menu menu--up"
          role="menu"
          ref={menuRef}
          tabIndex={-1}
          aria-label="Send this conversation to"
          onKeyDown={onMenuKeyDown}
        >
          {chosen === null ? (
            <>
              {targets.map((target) => target.handsOver ? null : (
                <button
                  key={target.id}
                  type="button"
                  role="menuitem"
                  tabIndex={-1}
                  className={
                    target.configured ? 'menuItem menuItem--ready' : 'menuItem menuItem--off'
                  }
                  disabled={!target.configured || session === null || !(drivable || watching)}
                  onClick={() => {
                    setChosen(target)
                    setDestination('')
                    setSaid('')
                  }}
                >
                  <span>{target.label}</span>
                  {target.configured ? null : (
                    <span className="menuItem__note">no token configured</span>
                  )}
                </button>
              ))}
              {anyDevice ? (
                <div className="deploy__devices" role="group" aria-label="Hand over to a device">
                  {targets.map((target) => !target.handsOver ? null : (
                    <PageActionButton
                      key={target.id}
                      type="button"
                      role="menuitem"
                      tabIndex={-1}
                      className="menuItem menuItem--ready"
                      disabled={session === null || !drivable || sending}
                      title={watching && !drivable ? HAND_OVER_NEEDS_CONTROL : undefined}
                      onClick={() => void handOver(target)}
                    >
                      <span>Hand over to {deviceName(target)}</span>
                    </PageActionButton>
                  ))}
                </div>
              ) : null}
              {asking && targets.length === 0 ? (
                <p className="menuItem__note">Loading destinations.</p>
              ) : null}
              {couldNotAsk.length > 0 ? (
                <p className="menuItem__note">{couldNotAsk}</p>
              ) : null}
              {!asking && couldNotAsk.length === 0 && targets.length === 0 ? (
                <p className="menuItem__note">
                  No platforms.
                </p>
              ) : null}
              {session === null && targets.length > 0 ? (
                <p className="menuItem__note">
                  Open a session to deploy.
                </p>
              ) : null}
              {session !== null && anyPlatform && targets.every((t) => t.handsOver || !t.configured) ? (
                <p className="menuItem__note">
                  Bot token: Settings → Configurations.
                </p>
              ) : null}
            </>
          ) : (
            <div className="deploy__to">
              <label className="verify__label" htmlFor="deploy-destination">
                {chosen.destinationAskedFor}
              </label>
              <PageActionInput
                needed={chosen.handsOver ? 'write' : 'admin'}
                id="deploy-destination"
                className="field"
                autoFocus
                spellCheck={false}
                autoComplete="off"
                value={destination}
                onChange={(event) => setDestination(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') {
                    event.preventDefault()
                    sendOnce()
                  }
                }}
              />
              <PageActionButton
                needed={chosen.handsOver ? 'write' : 'admin'}
                type="button"
                className="btn btn--save"
                disabled={sending || !(drivable || watching) || !chosen.configured || destination.trim().length === 0}
                onClick={sendOnce}
              >
                Send to {chosen.label}
              </PageActionButton>
            </div>
          )}

          {said.length > 0 ? <p className="menuItem__note">{said}</p> : null}
        </div>
      ) : null}
    </div>
  )
}
