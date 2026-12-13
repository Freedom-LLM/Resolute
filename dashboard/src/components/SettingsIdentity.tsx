import { useEffect, useId, useState } from 'react'
import { reply } from '../daemon'
import { useTimesReached } from '../reachable'
import { useSubmitOnce } from '../submitOnce'
import { PageActionButton, PageActionTextarea } from './PageActions'
import { Reading } from './Reading'
import { plural } from '../plural'

export const STORE = 'identity'

export const IDENTITY_SAYS =
  'identity.md is loaded into every session: the name of the agent, its role, its personality and your standing instructions to it. Plain text. A running session reads it again at its next message, and the agent can change it when you ask it to. Every chat the agent answers, group chats included, sees it too, so keep anything private out of it.'

export const SAVED = 'identity.md is saved. Every new session starts with it, and a running one reads it at its next message.'

type Held = { text: string; file: string; most: number }

function heldIn(answer: unknown): Held {
  const body = (answer ?? {}) as { text?: unknown; file?: unknown; most_chars?: unknown }
  if (typeof body.text !== 'string') throw new Error('The daemon answered without the text of identity.md.')
  return { text: body.text, file: typeof body.file === 'string' ? body.file : 'identity.md', most: typeof body.most_chars === 'number' ? body.most_chars : 0 }
}

export default function SettingsIdentity() {
  const fieldId = useId()
  const [held, setHeld] = useState<Held | null>(null)
  const [text, setText] = useState('')
  const [busy, setBusy] = useState(false)
  const [said, setSaid] = useState<{ text: string; refused: boolean }>({ text: '', refused: false })
  const once = useSubmitOnce()
  const reached = useTimesReached()

  useEffect(() => {
    reply({ type: 'store', store: STORE, action: 'get', args: {} })
      .then((answer) => {
        const read = heldIn(answer)
        setHeld(read)
        setText(read.text)
      })
      .catch((err: unknown) => setSaid({ text: err instanceof Error ? err.message : String(err), refused: true }))
  }, [reached])

  const changed = held !== null && text !== held.text
  const over = held !== null && held.most > 0 && text.length > held.most

  function save() {
    const sending = text
    setBusy(true)
    setSaid({ text: '', refused: false })
    return reply({ type: 'store', store: STORE, action: 'set', args: { text: sending } })
      .then(() => {
        setHeld((was) => (was === null ? was : { ...was, text: sending }))
        setSaid({ text: SAVED, refused: false })
      })
      .catch((err: unknown) => setSaid({ text: err instanceof Error ? err.message : String(err), refused: true }))
      .finally(() => setBusy(false))
  }

  return (
    <section className="fields" aria-label="Identity">
      <h4 className="fields__heading">Identity</h4>
      <p className="hint">{IDENTITY_SAYS}</p>
      {held === null && said.text.length === 0 ? <Reading what="identity.md" /> : null}
      {held !== null ? (
        <>
          <label className="verify__label" htmlFor={fieldId}>
            {held.file}
          </label>
          <PageActionTextarea
            id={fieldId}
            className="field identity__text"
            rows={12}
            spellCheck
            value={text}
            readOnly={busy}
            placeholder={'Name: Spark\nRole: research assistant\nPersonality: direct and brief\nAlways: say what you did and what is left.'}
            onChange={(event) => setText(event.target.value)}
          />
          {over ? <p className="hint devices__refused" role="status">{plural(text.length, 'character')}; identity.md holds at most {held.most}.</p> : null}
          <PageActionButton type="button" className="btn btn--save" disabled={!changed || busy || over} onClick={once(save)}>
            Save identity
          </PageActionButton>
        </>
      ) : null}
      {said.text.length > 0 ? (
        <p className={said.refused ? 'prov__note devices__refused' : 'prov__note'} role={said.refused ? 'alert' : 'status'}>
          {said.text}
        </p>
      ) : null}
    </section>
  )
}
