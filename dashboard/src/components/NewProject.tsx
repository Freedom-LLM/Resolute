import { PageActionButton } from './PageActions'
import { useId, useState } from 'react'
import { reply } from '../daemon'
import { useSubmitOnce } from '../submitOnce'

type Where = 'new' | 'existing'

type CheckState = 'idle' | 'processing' | 'accepted' | 'rejected'

export const TEMPLATES: { id: string; label: string; line: string; folders: string[] }[] = [
  { id: 'none', label: 'None', line: 'Instructions file only.', folders: [] },
  { id: 'code', label: 'Code', line: 'Instructions for code.', folders: [] },
  { id: 'research', label: 'Research', line: 'Instructions, sources/ and notes/.', folders: ['sources/', 'notes/'] },
  { id: 'writing', label: 'Writing', line: 'Instructions, drafts/ and notes/.', folders: ['drafts/', 'notes/'] },
]

export const TEMPLATE_PURPOSE: Record<string, string> = {
  none: 'For any work: you write what it is for.',
  code: 'For software: the agent sets up Git when work begins and tells you.',
  research: 'For a question: every claim names its source.',
  writing: 'For a piece of writing: drafts kept apart from notes.',
}

export function whatIsCreated(template: string): string[] {
  const folders = TEMPLATES.find((one) => one.id === template)?.folders ?? []
  return ['.resolute/context.md, the instructions every session here reads', '.resolute/project.toml, the project definition', ...folders]
}

const NOTHING_MOVED = 'Existing files are not changed. Adds .resolute/.'

const NOTHING_THERE_MOVED = 'Existing files are not changed. Adds .resolute/,'

export function existingFolderSays(template: string): string {
  const folders = TEMPLATES.find((one) => one.id === template)?.folders ?? []
  return folders.length === 0 ? NOTHING_MOVED : `${NOTHING_THERE_MOVED} ${folders.join(' and ')}.`
}

const FIELD_STATE: Record<CheckState, string> = {
  idle: 'field--idle',
  processing: 'field--processing',
  accepted: 'field--accepted',
  rejected: 'field--rejected',
}

export default function NewProject({
  onCreated,
  onCancel,
}: {
  onCreated: (path: string, created: boolean, start: boolean) => void
  onCancel: () => void
}) {
  const nameId = useId()
  const pathId = useId()
  const [where, setWhere] = useState<Where>('new')
  const [name, setName] = useState('')
  const [path, setPath] = useState('')
  const [check, setCheck] = useState<CheckState>('idle')
  const [checkSaid, setCheckSaid] = useState('')
  const [template, setTemplate] = useState('none')
  const [refused, setRefused] = useState<string | null>(null)
  const once = useSubmitOnce()

  const ready = where === 'new' ? name.trim().length > 0 : path.length > 0

  const checkPath = () => {
    setCheck('processing')
    setCheckSaid('')
    return reply({ type: 'directory.check', path })
      .then((data) => {
        const writable = (data as { writable?: unknown }).writable === true
        setCheck(writable ? 'accepted' : 'rejected')
        setCheckSaid(writable ? 'Readable and writable.' : 'Not writable: a project cannot keep its log here.')
      })
      .catch((err: unknown) => {
        setCheck('rejected')
        setCheckSaid(err instanceof Error ? err.message : String(err))
      })
  }

  const create = (start: boolean) => () => {
    setRefused(null)
    return reply({
      type: 'project.create',
      ...(where === 'new' ? { name: name.trim() } : { path }),
      template,
    })
      .then((data) => {
        const made = data as { project_path?: unknown; created?: unknown }
        const at = String(made.project_path ?? '')
        if (at.length === 0) {
          setRefused('Created; location not returned.')
          return
        }
        onCreated(at, made.created === true, start)
      })
      .catch((err: unknown) => setRefused(err instanceof Error ? err.message : String(err)))
  }

  return (
    <section className="project newProject" aria-label="New project">
      <h3 className="newProject__title">New project</h3>

      <div className="newProject__where" role="radiogroup" aria-label="Location">
        <label>
          <input type="radio" name="where" checked={where === 'new'} onChange={() => setWhere('new')} /> A new folder
        </label>
        <label>
          <input type="radio" name="where" checked={where === 'existing'} onChange={() => setWhere('existing')} /> An existing folder
        </label>
      </div>

      {where === 'new' ? (
        <div className="row">
          <label className="row__label" htmlFor={nameId}>
            Name
          </label>
          <input
            id={nameId}
            type="text"
            className="field"
            spellCheck={false}
            autoComplete="off"
            placeholder="my-project"
            value={name}
            onChange={(event) => setName(event.target.value)}
          />
        </div>
      ) : (
        <>
          <label className="verify__label" htmlFor={pathId}>
            {checkSaid.length > 0 ? checkSaid : 'Folder'}
          </label>
          <div className="verify">
            <input
              id={pathId}
              type="text"
              className={`field field--wide ${FIELD_STATE[check]}`}
              spellCheck={false}
              autoComplete="off"
              placeholder="/home/operator/work"
              value={path}
              onChange={(event) => {
                setPath(event.target.value)
                setCheck('idle')
                setCheckSaid('')
              }}
            />
            <PageActionButton type="button" className="btn btn--save" disabled={path.length === 0 || check === 'processing'} onClick={once(checkPath)}>
              Check
            </PageActionButton>
          </div>
        </>
      )}
      <p className="hint">
        {where === 'new'
          ? 'Created in the projects folder.'
          : existingFolderSays(template)}
      </p>

      <fieldset className="newProject__templates" role="radiogroup" aria-label="Template">
        <legend className="row__label">Template</legend>
        {TEMPLATES.map((one) => (
          <label key={one.id} className="newProject__template">
            <input type="radio" name="template" value={one.id} checked={template === one.id} onChange={() => setTemplate(one.id)} />
            <span>
              <b>{one.label}</b> {one.line} <span className="newProject__purpose">{TEMPLATE_PURPOSE[one.id]}</span>
            </span>
          </label>
        ))}
      </fieldset>

      <div className="newProject__made" aria-label="What will be created">
        <span className="row__label">What will be created</span>
        <ul>
          {whatIsCreated(template).map((line) => (
            <li key={line}>
              <code>{line.split(',')[0]}</code>
              {line.includes(',') ? line.slice(line.indexOf(',')) : ''}
            </li>
          ))}
        </ul>
      </div>

      {refused !== null ? (
        <p className="project__refused" role="alert">
          {refused}
        </p>
      ) : null}

      <div className="newProject__acts">
        <PageActionButton type="button" className="btn btn--primary" disabled={!ready} onClick={once(create(true))}>
          Create and start a session
        </PageActionButton>
        <PageActionButton type="button" className="btn" disabled={!ready} onClick={once(create(false))}>
          Create the project
        </PageActionButton>
        <button type="button" className="btn" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </section>
  )
}
