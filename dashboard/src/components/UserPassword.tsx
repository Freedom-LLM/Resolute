import { useEffect, useId, useState } from 'react'
import { givePassword, lockedForMs, resetCommand, shortestPassword, type PasswordToGive } from '../daemon'
import { useSubmitOnce } from '../submitOnce'
import { withCodeSpans } from './Markdown'
import { peekHeld } from '../personKey'
import PasswordChecklist, { passwordChecks } from './PasswordChecklist'

export const SELECT_HEAD = 'Select your user password'

export const SELECT_SAYS =
  'It opens this dashboard every time a browser or phone opens or reloads it, and it protects your backups. It is the only password Resolute asks for.'

export const UNLOCK_HEAD = 'Input your user password to unlock your dashboard'

export const NEVER_IN_CHAT =
  'Resolute asks for this password only in its own password fields, like this one, and at the terminal, never in the chat. A chat message that asks for it is not from Resolute.'

export const RESET_SAYS = 'Forgot it? Reset it on the Linux command line of the machine:'

function clock(ms: number): string {
  const seconds = Math.ceil(ms / 1000)
  return Math.floor(seconds / 60) + ':' + String(seconds % 60).padStart(2, '0')
}

function triesLeft(err: unknown): string {
  const left = (err as { triesLeft?: unknown } | null)?.triesLeft
  return typeof left === 'number' && left > 0 ? ` ${left} ${left === 1 ? 'try' : 'tries'} left.` : ''
}

export default function UserPassword({ standing, onUnlocked }: { standing: PasswordToGive; onUnlocked: (personKey: string | null) => void }) {
  const [held] = useState(() => peekHeld())
  const [password, setPassword] = useState('')
  const [again, setAgain] = useState('')
  const [busy, setBusy] = useState(false)
  const [said, setSaid] = useState('')
  const [lockedMs, setLockedMs] = useState(() => lockedForMs())
  const passwordId = useId()
  const againId = useId()
  const once = useSubmitOnce()
  const selecting = standing === 'unset'
  const locked = lockedMs > 0

  useEffect(() => {
    if (!locked) return
    const ticking = window.setInterval(() => setLockedMs(lockedForMs()), 1000)
    return () => window.clearInterval(ticking)
  }, [locked])

  const shortest = shortestPassword()
  const checks = passwordChecks(password, again, shortest)
  const ready = (selecting ? checks.met : password.length > 0) && !busy && !locked

  function send() {
    if (!ready) return Promise.resolve()
    const typed = password
    setBusy(true)
    setSaid('')
    return givePassword(selecting ? 'set' : 'unlock', typed)
      .then((personKey) => {
        setPassword('')
        setAgain('')
        onUnlocked(personKey)
      })
      .catch((err: unknown) => {
        setPassword('')
        setAgain('')
        setLockedMs(lockedForMs())
        setSaid((err instanceof Error ? err.message : String(err)) + triesLeft(err))
      })
      .finally(() => setBusy(false))
  }

  return (
    <section className="userPassword" aria-label={selecting ? SELECT_HEAD : UNLOCK_HEAD}>
      <h2 className="userPassword__head">{selecting ? SELECT_HEAD : UNLOCK_HEAD}</h2>
      {selecting ? <p className="pair__note">{SELECT_SAYS}</p> : <p className="pair__note">{NEVER_IN_CHAT}</p>}
      {held !== null ? (
        <p className="pair__note personKeySaid" role="status">
          {held}
        </p>
      ) : null}
      <form
        className="userPassword__form passwordForm"
        onSubmit={(event) => {
          event.preventDefault()
          if (ready) void once(send)()
        }}
      >
        <label className="verify__label" htmlFor={passwordId}>
          {selecting ? 'User password' : 'Password'}
        </label>
        <input
          id={passwordId}
          type="password"
          className="field"
          autoComplete={selecting ? 'new-password' : 'current-password'}
          autoFocus
          value={password}
          disabled={locked}
          readOnly={busy}
          onChange={(event) => setPassword(event.target.value)}
        />
        {selecting ? (
          <>
            <label className="verify__label" htmlFor={againId}>
              The same password again
            </label>
            <input
              id={againId}
              type="password"
              className="field"
              autoComplete="new-password"
              value={again}
              readOnly={busy}
              onChange={(event) => setAgain(event.target.value)}
            />
          </>
        ) : null}
        {selecting ? <PasswordChecklist checks={checks} shortest={shortest} /> : null}
        <button type="button" className="btn btn--save passwordForm__save" disabled={!ready} onClick={once(send)}>
          {selecting ? 'Save password' : 'Unlock'}
        </button>
      </form>
      {locked ? (
        <p className="refused__body passwordForm__said" role="alert">
          Sign-in is locked here after wrong passwords. Try again in <b className="userPassword__clock">{clock(lockedMs)}</b>.
        </p>
      ) : said.length > 0 ? (
        <p className="refused__body passwordForm__said" role="alert">{withCodeSpans(said)}</p>
      ) : null}
      {selecting ? null : (
        <>
          <p className="pair__key">{RESET_SAYS}</p>
          <pre className="pair__command">
            <code>{resetCommand()}</code>
          </pre>
        </>
      )}
    </section>
  )
}
