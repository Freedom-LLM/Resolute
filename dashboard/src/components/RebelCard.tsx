import { useState } from 'react'
import { PageActionButton, PageActionInput } from './PageActions'

export const REBEL_CHOICE = 'Rebel Mode'
export const REBEL_TYPE_BACK = 'REBEL'

export const REBEL_WARNING = 'rebel_warning'
export const REBEL_QUESTION = 'rebel_question'
export const REBEL_CONFIRMED = 'rebel_confirmed'

export const REBEL_WARNING_LINES = [
  'No helmet. No seatbelt. No brakes. No adult supervision.',
  "Resolute stops asking. It writes, deletes, escalates, escapes the guard rails, force-pushes over your history, and",
  "let's be honest... it might also take your truck out for a joyride.",
  '⚡ All of it, the second you say the word.',
  "Break it and it's yours to explain. You knew the road. You picked it. Life on the wild side.",
  'Type REBEL for a green light. Anything else, and you go home the safe way.',
]

const SAFE_WAY = 'Go home the safe way'
const DOUBLE_RULE = '═══════════'
const SINGLE_RULE = '───────────'

export function cheerOf(said: string): { big: string; small: string } {
  const line = said.trim()
  const split = line.indexOf('. ')
  return split < 0 ? { big: line, small: '' } : { big: line.slice(0, split + 1), small: line.slice(split + 2) }
}

function Rule({ line }: { line: string }) {
  return (
    <div className="rebel__rule" aria-hidden="true">
      {line} <span className="rebel__star">★</span> {line} <span className="rebel__star">★</span> {line} <span className="rebel__star">★</span> {line}
    </div>
  )
}

export function RebelWarning({ live, onAnswer }: { live: boolean; onAnswer: (typed: string) => unknown }) {
  const [typed, setTyped] = useState('')
  const give = (answer: string) => {
    setTyped('')
    return onAnswer(answer)
  }
  return (
    <section className="rebel" aria-label="Rebel Mode">
      <Rule line={DOUBLE_RULE} />
      <h3 className="rebel__title">
        REBEL MODE
      </h3>
      <Rule line={SINGLE_RULE} />
      <div className="rebel__lines">
        <p className="rebel__first">{REBEL_WARNING_LINES[0]}</p>
        <p>
          {REBEL_WARNING_LINES[1]} <span className="rebel__aside">{REBEL_WARNING_LINES[2]}</span>
        </p>
        <p>{REBEL_WARNING_LINES[3]}</p>
        <p>{REBEL_WARNING_LINES[4]}</p>
        <p>
          Type <strong>{REBEL_TYPE_BACK}</strong> for a green light. Anything else, and you go home the safe way.
        </p>
      </div>
      <Rule line={DOUBLE_RULE} />
      {live ? (
        <div className="rebel__ask">
          <PageActionInput
            needed="admin"
            type="text"
            className="rebel__typed"
            aria-label="Type REBEL"
            placeholder="Type REBEL"
            autoComplete="off"
            spellCheck={false}
            value={typed}
            onChange={(event) => setTyped(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault()
                void give(typed)
              }
            }}
          />
          <PageActionButton needed="read" type="button" className="btn rebel__safe" onClick={() => give('')}>
            {SAFE_WAY}
          </PageActionButton>
        </div>
      ) : null}
    </section>
  )
}

export function RebelCheer({ line }: { line: { big: string; small: string } }) {
  return (
    <section className="rebel rebel--cheer" aria-label="Rebel Mode is on">
      <p className="rebel__big">{line.big}</p>
      {line.small.length > 0 ? <p className="rebel__small">{line.small}</p> : null}
    </section>
  )
}
