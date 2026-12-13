import { usePageLevel } from './decideAsk'
import { PageActionButton } from './PageActions'
import { pageMay, pageNeeds, type PageLevel } from './pageLevel'
import { useEffect, useRef, useState } from 'react'
import { useSubmitOnce } from '../submitOnce'
import { REBEL_CHOICE } from './RebelCard'

export type Ask = {
  callId: string
  tool: string
  grantScope: string
  folderScope?: string
  whole?: string
  facts: string[]
  details: string[]
  kind: string
  heading?: string
  confirm: boolean
  needsUserPassword?: boolean
}

export const SSH_HOST_KEY = 'ssh_host_key'

export const SCHEDULE_DELETE = 'schedule_delete'

export const WAIVER = 'waiver'

export const SAFETY = 'safety'

export const APPLIANCE = 'appliance'

function headingInWords(heading: string | undefined): string {
  const said = (heading ?? '').trim()
  return said ? said.charAt(0).toUpperCase() + said.slice(1).toLowerCase() : 'Catastrophic risk'
}

function hidesHowItReads(code: number): boolean {
  return (
    code < 0x20 ||
    (code >= 0x7f && code <= 0x9f) ||
    code === 0xad ||
    code === 0x61c ||
    code === 0x180e ||
    (code >= 0x200b && code <= 0x200f) ||
    (code >= 0x202a && code <= 0x202e) ||
    (code >= 0x2060 && code <= 0x2064) ||
    (code >= 0x2066 && code <= 0x206f) ||
    code === 0xfeff ||
    (code >= 0xfff9 && code <= 0xfffb)
  )
}

export function plainPunctuation(code: number): boolean {
  return (code >= 0x2012 && code <= 0x2015) || code === 0x2026
}

function codeOf(code: number): string {
  return 'U+' + code.toString(16).toUpperCase().padStart(4, '0')
}

export function shownWhole(text: string): { shown: string; outside: string[] } {
  let shown = ''
  const outside: string[] = []
  for (const c of text) {
    const code = c.codePointAt(0) ?? 0
    if (c === '\n') shown += '\\n'
    else if (c === '\t') shown += '\\t'
    else if (c === '\r') shown += '\\r'
    else if (hidesHowItReads(code)) shown += '<' + codeOf(code) + '>'
    else {
      shown += c
      if (code > 0x7f && !plainPunctuation(code)) {
        const named = c + ' ' + codeOf(code)
        if (!outside.includes(named)) outside.push(named)
      }
    }
  }
  return { shown, outside }
}

export const CONFIRM_PHRASE = 'I understand'

export const USER_PASSWORD_RUNS_IT = 'Re-enter your user password to run exactly what is shown above.'

export const ANSWERS: { id: string; label: string }[] = [
  { id: 'once', label: 'Allow once' },
  { id: 'session', label: 'Allow for this session' },
  { id: 'folder', label: 'Allow the whole folder for this session' },
  { id: 'deny', label: 'Deny' },
]

const KEEPS_A_GRANT = ['session', 'folder', 'always']

const FOLDER_ANSWERS: { id: string; label: string }[] = [
  { id: 'once', label: 'This call' },
  { id: 'session', label: 'This session' },
  { id: 'always', label: 'Always' },
  { id: 'deny', label: 'Deny' },
]

const ONE_FILE = 'Allow this file for this session'

export function isFolderScope(scope: string): boolean {
  return /^(evidence|write):\/[^*?[\]]*\/\*\*$/.test(scope)
}

export default function PermissionAsk({
  ask,
  refused,
  onAnswer,
  grantsForTheSession = true,
  pageLevel: suppliedLevel,
  disabled = false,
  onRebel,
}: {
  ask: Ask
  refused: string | null
  onAnswer: (answer: string, typed: string) => unknown
  grantsForTheSession?: boolean
  pageLevel?: PageLevel | null
  disabled?: boolean
  onRebel?: () => void
}) {
  const denyRef = useRef<HTMLButtonElement>(null)
  const [typed, setTyped] = useState('')
  const [explained, setExplained] = useState(false)
  const onceAnswer = useSubmitOnce()
  const learnedLevel = usePageLevel()
  const pageLevel = suppliedLevel === undefined ? learnedLevel : suppliedLevel

  useEffect(() => {
    denyRef.current?.focus()
    setTyped('')
    setExplained(false)
  }, [ask.callId])

  const hostKeyTrust = ask.kind === SSH_HOST_KEY
  const grantable = ask.grantScope.length > 0
  const tool = shownWhole(ask.tool).shown
  const scope = shownWhole(ask.grantScope).shown
  const folderScope = shownWhole(ask.folderScope ?? '').shown
  const foldered = grantable && folderScope.length > 0
  const folderGrant = !hostKeyTrust && ask.kind === 'single' && isFolderScope(ask.grantScope) && !ask.confirm
  const waiver = ask.kind === WAIVER
  const safety = ask.kind === SAFETY
  const physical = safety || ask.kind === APPLIANCE
  const required = hostKeyTrust || waiver || ask.kind === 'catastrophic' || ask.kind === SCHEDULE_DELETE ? 'admin' : 'write'
  const mayApprove = pageMay(pageLevel, required)
  const approvalReason = pageNeeds(pageLevel, required)
  const offered = (hostKeyTrust
    ? ANSWERS.filter((answer) => !KEEPS_A_GRANT.includes(answer.id)).map((answer) => ({ id: answer.id, label: answer.id === 'once' ? 'Trust and save key' : answer.label }))
    : folderGrant
    ? FOLDER_ANSWERS
    : waiver
    ? ANSWERS.filter((answer) => !KEEPS_A_GRANT.includes(answer.id)).map((answer) => ({
        id: answer.id,
        label:
          answer.id === 'deny'
            ? 'Leave the tool blocked'
            : `Lift the filter for ${tool} this session`,
      }))
    : ask.confirm || !grantable || physical || !grantsForTheSession
      ? ANSWERS.filter((answer) => !KEEPS_A_GRANT.includes(answer.id))
      : ANSWERS.filter((answer) => answer.id !== 'folder' || foldered).map((answer) =>
          answer.id === 'session' && foldered ? { ...answer, label: ONE_FILE } : answer,
        )).filter(answer => answer.id === 'deny' || (KEEPS_A_GRANT.includes(answer.id) ? pageLevel === 'admin' : mayApprove))

  return (
    <section className="ask" role="alert" aria-labelledby="ask-title">
      <h3 className="ask__title" id="ask-title">
        {hostKeyTrust ? 'Trust and save SSH host key' : waiver ? `${tool} ended by SIGSYS` : folderGrant ? 'Folder access is requested' : ask.kind === 'catastrophic' ? `${headingInWords(ask.heading)}: ${tool} is asking to run` : `${tool} is asking to run`}
      </h3>
      {approvalReason ? <p className="hint" title={approvalReason}>{approvalReason}</p> : null}
      <ul className="ask__facts">
        {ask.facts.map((fact, index) => (
          <li className="ask__fact" key={index}>
            {shownWhole(fact).shown}
          </li>
        ))}
      </ul>

      {folderGrant && mayApprove ? (
        <p className="ask__scope">
          {pageLevel === 'admin'
            ? 'The same named folder applies to this call, this session, or always. Always is kept in the configuration.'
            : 'This call only. This session and Always need Admin.'}
        </p>
      ) : null}
      {ask.whole ? (
        <div className="ask__whole">
          <p className="ask__wholeLabel">Exactly what runs:</p>
          <pre className="ask__wholeText">{shownWhole(ask.whole).shown}</pre>
          {shownWhole(ask.whole).outside.length > 0 ? (
            <p className="hint">Non-ASCII characters: {shownWhole(ask.whole).outside.join(', ')}</p>
          ) : null}
        </div>
      ) : null}

      {ask.details.length > 0 ? (
        <>
          <button
            type="button"
            className="btn ask__explain"
            aria-expanded={explained}
            aria-controls="ask-details"
            onClick={() => setExplained((open) => !open)}
          >
            {explained ? 'Hide details' : 'Details'}
          </button>
          {explained ? (
            <pre className="ask__details" id="ask-details">
              {ask.details.map((line) => shownWhole(line).shown).join('\n')}
            </pre>
          ) : null}
        </>
      ) : null}

      {hostKeyTrust ? (
        <p className="ask__scope">This saves only this host key. The failed SSH call will not resume. Retry with a fresh approval to run the remote action.</p>
      ) : !mayApprove && !physical ? null : waiver ? (
        <>
          <p className="ask__scope">
            Lifts the syscall filter for {tool} for this session only; no other tool receives it. Each run is still
            asked, and the ceilings, cgroup and network door stay on. Type <strong>{tool}</strong> to lift it and retry.
          </p>
          <label className="srOnly" htmlFor="ask-typed">
            Type {tool} to lift the syscall filter for it
          </label>
          <input
            id="ask-typed"
            className="field ask__typed"
            autoComplete="off"
            spellCheck={false}
            placeholder={tool}
            value={typed}
            readOnly={disabled || !mayApprove}
            onChange={(event) => setTyped(event.target.value)}
          />
        </>
      ) : safety ? (
        <>
          <p className="ask__scope">
            Safety device: asked every time. No grant or Rebel Mode applies.
          </p>
        </>
      ) : physical ? (
        <p className="ask__scope">
          Appliance: asked every time, this call only. No grant or Rebel Mode applies.
        </p>
      ) : ask.needsUserPassword ? (
        <>
          <p className="ask__scope">{USER_PASSWORD_RUNS_IT}</p>
          <label className="verify__label" htmlFor="ask-typed">
            User password
          </label>
          <input
            id="ask-typed"
            type="password"
            className="field ask__typed"
            autoComplete="new-password"
            spellCheck={false}
            value={typed}
            readOnly={disabled || !mayApprove}
            onChange={(event) => setTyped(event.target.value)}
          />
        </>
      ) : ask.confirm ? (
        <>
          <p className="ask__scope">
            Type <strong>{CONFIRM_PHRASE}</strong> to allow it.
          </p>
          <label className="srOnly" htmlFor="ask-typed">
            Type {CONFIRM_PHRASE} to allow this
          </label>
          <input
            id="ask-typed"
            className="field ask__typed"
            autoComplete="off"
            spellCheck={false}
            placeholder={CONFIRM_PHRASE}
            value={typed}
            readOnly={disabled || !mayApprove}
            onChange={(event) => setTyped(event.target.value)}
          />
        </>
      ) : grantable && !folderGrant ? (
        <p className="ask__scope">
          {!grantsForTheSession || pageLevel !== 'admin'
            ? `This call only. A session grant of ${scope} needs Admin.`
            : foldered
            ? `This file: ${scope}. Whole folder: ${folderScope}.`
            : `Session grant: ${scope}.`}
        </p>
      ) : null}

      <div className="ask__actions">
        {offered.map((answer) => (
          <PageActionButton
            needed={answer.id === 'deny' ? 'read' : KEEPS_A_GRANT.includes(answer.id) ? 'admin' : required}
            key={answer.id}
            type="button"
            className={answer.id === 'deny' ? 'btn btn--danger' : 'btn btn--primary'}
            ref={answer.id === 'deny' ? denyRef : undefined}
            disabled={disabled || (answer.id === 'deny' && !pageMay(pageLevel, 'read')) || (ask.needsUserPassword === true && answer.id !== 'deny' && typed.length === 0)}
            title={answer.id === 'deny' ? pageNeeds(pageLevel, 'read') : approvalReason}
            onClick={onceAnswer(() => {
              if (disabled || (answer.id === 'deny' ? !pageMay(pageLevel, 'read') : !mayApprove) || (KEEPS_A_GRANT.includes(answer.id) && pageLevel !== 'admin')) return
              const given = typed
              if (ask.needsUserPassword) setTyped('')
              return onAnswer(answer.id, given)
            })}
          >
            {answer.label}
          </PageActionButton>
        ))}
        {onRebel !== undefined && !hostKeyTrust && !waiver && !physical && !ask.confirm ? (
          <PageActionButton needed="admin" type="button" className="btn btn--rebel" disabled={disabled} onClick={onRebel}>
            {REBEL_CHOICE}
          </PageActionButton>
        ) : null}
      </div>

      {refused === null ? null : (
        <p className="ask__refused" role="status">
          {refused}
        </p>
      )}
    </section>
  )
}
