import { useId, useState } from 'react'
import { devices, resetCommand, shortestPassword } from '../daemon'
import { holdUntilUnlocked, personKeySaid } from '../personKey'
import { useSubmitOnce } from '../submitOnce'
import { PageActionButton, PageActionInput } from './PageActions'
import PasswordChecklist, { passwordChecks } from './PasswordChecklist'

export const USER_PASSWORD_SAYS =
  'Your user password is the only password Resolute asks for. You chose it on the first screen after your first launch link. Every browser and phone asks for it each time it opens or reloads this dashboard, and it protects your backups and lifts a lockdown.'

export const CHANGED = 'Your user password is changed. Your backups are protected by the new one.'

export const RESET_SAYS = 'Forgot it? Reset it on the Linux command line of the machine:'

export default function SettingsUserPassword() {
  const currentId = useId()
  const nextId = useId()
  const againId = useId()
  const [current, setCurrent] = useState('')
  const [next, setNext] = useState('')
  const [again, setAgain] = useState('')
  const [busy, setBusy] = useState(false)
  const [said, setSaid] = useState<{ text: string; refused: boolean; personKey?: string | null }>({ text: '', refused: false })
  const once = useSubmitOnce()
  const shortest = shortestPassword()
  const checks = passwordChecks(next, again, shortest)
  const ready = current.length > 0 && checks.met && !busy

  function change() {
    if (!ready) return Promise.resolve()
    const held = { password: current, new_password: next }
    setCurrent('')
    setNext('')
    setAgain('')
    setBusy(true)
    setSaid({ text: '', refused: false })
    return devices({ action: 'password_change', ...held })
      .then((answer) => {
        const personKey = personKeySaid(answer)
        holdUntilUnlocked(personKey === null ? CHANGED : `${CHANGED} ${personKey}`)
        setSaid({ text: CHANGED, refused: false, personKey })
      })
      .catch((err: unknown) => setSaid({ text: err instanceof Error ? err.message : String(err), refused: true }))
      .finally(() => setBusy(false))
  }

  return (
    <section className="fields" aria-label="User password">
      <h4 className="fields__heading">User password</h4>
      <p className="hint">{USER_PASSWORD_SAYS}</p>
      <div className="prov__line passwordForm" aria-label="Change your user password">
        <label className="verify__label" htmlFor={currentId}>
          Current user password
        </label>
        <PageActionInput id={currentId} type="password" className="field" autoComplete="current-password" value={current} readOnly={busy} onChange={(event) => setCurrent(event.target.value)} />
        <label className="verify__label" htmlFor={nextId}>
          New user password
        </label>
        <PageActionInput id={nextId} type="password" className="field" autoComplete="new-password" value={next} readOnly={busy} onChange={(event) => setNext(event.target.value)} />
        <label className="verify__label" htmlFor={againId}>
          The new password again
        </label>
        <PageActionInput id={againId} type="password" className="field" autoComplete="new-password" value={again} readOnly={busy} onChange={(event) => setAgain(event.target.value)} />
        <PasswordChecklist checks={checks} shortest={shortest} />
        <PageActionButton type="button" className="btn btn--save passwordForm__save" disabled={!ready} onClick={once(change)}>
          Change password
        </PageActionButton>
      </div>
      {said.text.length > 0 ? (
        <p className={said.refused ? 'passwordForm__said passwordForm__said--refused' : 'passwordForm__said'} role={said.refused ? 'alert' : 'status'}>
          {said.text}
        </p>
      ) : null}
      {!said.refused && typeof said.personKey === 'string' ? (
        <p className="prov__note personKeySaid" role="status">
          {said.personKey}
        </p>
      ) : null}
      <p className="pair__key">{RESET_SAYS}</p>
      <pre className="pair__command">
        <code>{resetCommand()}</code>
      </pre>
    </section>
  )
}
