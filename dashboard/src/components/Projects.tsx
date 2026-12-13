import { PageActionButton } from './PageActions'
import { useEffect, useState } from 'react'
import { useTimesReached } from '../reachable'
import { useSubmitOnce } from '../submitOnce'
import { reply } from '../daemon'
import { listIn } from '../answered'
import { useTimesChanged } from '../changes'
import { sessionName, startedAt } from '../sessionName'
import ProjectPage from './ProjectPage'
import NewProject from './NewProject'
import { formatWhen } from './schedule'
import { TERMINAL } from '../attachment'
import { plural } from '../plural'
import { projectNamed, type ProjectNamed } from '../projectNamed'

type Held = {
  id: string
  label: string
  state: string
  said: string
  lastActivity: string
  notWhole: string
  live: boolean
}

type InBrief = {
  goals: number
  cards: number
  openCards: number
  openQuestions: number
  percent: number | null
  partial: boolean
  missing: string | null
  unreadable: string | null
  definitionUnreadable: string | null
}

type Project = {
  id: string | null
  key: string
  path: string
  name: string
  exists: boolean
  sessions: number
  live: number
  rows: Held[]
  closed: boolean
  template: string
  lastActivity: string
  board: InBrief | null
}

type Deleting = {
  key: string
  named: ProjectNamed
  plan: { files: number; bytes: number; name: string; open: number; token: string } | null
  typed: string
}

type Copy = {
  path: string
  of: { id: string; name: string; path: string }
  keeps: string
}

type Adopting = { path: string; name: string; refused: string | null }

type HeldForYou = { id: string; path: string; identity: string | null; said: string }

type Accepting = { id: string; identity: string; password: string; refused: string | null }

function asHeldForYou(raw: unknown): HeldForYou {
  const held = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>
  return {
    id: String(held.id ?? ''),
    path: String(held.path ?? ''),
    identity: typeof held.identity === 'string' && held.identity.length > 0 ? held.identity : null,
    said: String(held.said ?? ''),
  }
}

export const ACCEPT_SAYS =
  'Accept this folder only when you know it is the project: it then has the project\'s memory, history, permissions, share and status. It needs your user password, and it is refused if the folder has changed since this page read it or while a session is open in it, beneath it, or in any folder that holds it.'

function asCopy(raw: unknown): Copy {
  const held = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>
  const of = (typeof held.copy_of === 'object' && held.copy_of !== null ? held.copy_of : {}) as Record<string, unknown>
  const path = String(of.project_path ?? '')
  return {
    path: String(held.path ?? ''),
    of: { id: String(of.project_id ?? ''), name: typeof of.name === 'string' && of.name.trim().length > 0 ? of.name : nameOf(path), path },
    keeps: String(held.keeps ?? ''),
  }
}

export function copySays(copy: Copy): string {
  return `A copy of ${copy.of.name}, whose folder ${copy.of.path} is still in place, so this folder is not a project and nothing here acts on ${copy.of.name}.`
}

export const NEW_FROM_COPY_SAYS =
  'Make it a new project gives this folder its own id and a fresh board. The copied board, scoreboard, metrics and handoff are set aside in one record folder, never deleted. It takes nothing from the original: no history, memory, share or permissions.'

type Moving = {
  key: string
  named: ProjectNamed
  to: string
  password: string
  refused: string | null
}

type Regrant = { source: string; command: string; instruction: string }

type MovedTo = { key: string; to: string; from: string; regrant: Regrant[] | null }

function asRegrant(raw: unknown): Regrant {
  const held = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>
  return { source: String(held.source ?? ''), command: String(held.command ?? ''), instruction: String(held.instruction ?? '') }
}

export const MOVE_SAYS =
  'Move tells Resolute the folder\'s new place. It needs your user password, and it is refused while a session is open in either folder. Permissions given for the old place are not carried: once it is moved, each is listed here with what grants it again.'

export const TEMPLATE_MARKS: Record<string, { mark: string; label: string }> = {
  none: { mark: '◆', label: 'Project' },
  code: { mark: '</>', label: 'Code' },
  research: { mark: '❦', label: 'Research' },
  writing: { mark: '✎', label: 'Writing' },
}

export const LIFECYCLE_SAYS = {
  close: 'Close takes it off this list and keeps its folder, board and history; it takes no new session or board change until Reopen brings it back.',
  remove: 'Remove forgets it in Resolute and does not touch the folder or anything in it.',
  share: 'Its share, held ready to share, is deleted; sharing again remakes it from the folder.',
  delete: 'Delete removes it from Resolute and deletes the folder and everything in it.',
}

const WAITS: Record<string, string> = {
  running: 'working',
  created: 'starting',
  queued: 'starting',
  waiting_permission: 'waiting on a permission',
  waiting_user_input: 'waiting for you',
  waiting_plan_approval: 'waiting for you',
  waiting_mode_resolution: 'waiting for you',
  detached: 'waiting for you',
}

export function sessionsOpenSaid(rows: { state: string; live: boolean }[]): string {
  const open = rows.filter((row) => row.live && !TERMINAL.has(row.state))
  if (open.length === 0) return '0 sessions open'
  const counts = new Map<string, number>()
  for (const row of open) {
    const doing = WAITS[row.state] ?? 'open'
    counts.set(doing, (counts.get(doing) ?? 0) + 1)
  }
  const parts = Array.from(counts.entries()).map(([doing, count]) => (open.length === 1 ? doing : `${count} ${doing}`))
  return `${open.length} session${open.length === 1 ? '' : 's'} open: ${parts.join(', ')}`
}

function boardSaid(board: InBrief): string {
  const state = boardStateSaid(board)
  return board.definitionUnreadable === null ? state : `Project definition not read: ${board.definitionUnreadable} · ${state}`
}

function boardStateSaid(board: InBrief): string {
  if (board.unreadable !== null) return `Board not read: ${board.unreadable}`
  if (board.goals === 0 && !board.partial) return 'Board empty: open the project to add its first goal'
  const parts = [
    ...(board.missing === null ? [] : [`Records ${board.missing} missing from its log, so it takes no new record until the log is restored or the loss is accepted`]),
    `${board.goals} goal${board.goals === 1 ? '' : 's'}`,
    board.percent === null ? board.partial ? 'Percentage unknown; counts cover readable records only' : 'No checks defined' : `${board.percent}% of checks pass`,
    `${board.openCards} open card${board.openCards === 1 ? '' : 's'}`,
  ]
  if (board.openQuestions > 0) parts.push(`${board.openQuestions} open question${board.openQuestions === 1 ? '' : 's'}`)
  return parts.join(' · ')
}

function asBrief(raw: unknown): InBrief | null {
  if (typeof raw !== 'object' || raw === null) return null
  const held = raw as Record<string, unknown>
  return {
    goals: Number(held.goals ?? 0),
    cards: Number(held.cards ?? 0),
    openCards: Number(held.open_cards ?? 0),
    openQuestions: Number(held.open_questions ?? 0),
    percent: typeof held.percent === 'number' ? held.percent : null,
    partial: held.partial === true,
    missing: typeof held.missing === 'string' && held.missing.length > 0 ? held.missing : null,
    unreadable: typeof held.unreadable === 'string' ? held.unreadable : null,
    definitionUnreadable: typeof held.definition_unreadable === 'string' && held.definition_unreadable.trim().length > 0 ? held.definition_unreadable : null,
  }
}

function nameOf(path: string): string {
  const parts = path.split('/').filter((part) => part.length > 0)
  return parts.length > 0 ? parts[parts.length - 1] : path
}

function activityAt(raw: unknown): string {
  const text = String(raw ?? '')
  const at = new Date(text)
  return text.length > 0 && !Number.isNaN(at.getTime()) ? formatWhen(at, new Date()) : text
}

function asHeld(raw: unknown, project: string): Held {
  const row = raw as Record<string, unknown>
  const id = String(row.session_id ?? '')
  return {
    id,
    label: String(row.label ?? '').trim() || startedAt(row.started, new Date(), formatWhen) || sessionName(row.label, project, id),
    state: String(row.state ?? ''),
    said: typeof row.state_said === 'string' && row.state_said.length > 0 ? row.state_said : String(row.state ?? ''),
    lastActivity: activityAt(row.last_activity),
    notWhole: typeof row.not_whole === 'string' ? row.not_whole : '',
    live: row.live === true,
  }
}

function asProject(raw: unknown): Project {
  const row = raw as Record<string, unknown>
  const rows = Array.isArray(row.rows) ? row.rows : []
  const path = String(row.path ?? '')
  const id = typeof row.project_id === 'string' && row.project_id.length > 0 ? row.project_id : null
  return {
    id,
    key: id === null ? `path ${path}` : `id ${id}`,
    path,
    name: typeof row.name === 'string' && row.name.trim().length > 0 ? row.name : nameOf(path),
    exists: row.exists === true,
    sessions: Number(row.sessions ?? 0),
    live: Number(row.live ?? 0),
    rows: rows.map((held) => asHeld(held, path)),
    closed: row.closed === true,
    template: typeof row.template === 'string' && row.template in TEMPLATE_MARKS ? row.template : 'none',
    lastActivity: activityAt(row.last_activity),
    board: asBrief(row.board),
  }
}

export const MOVED_SAYS =
  'Moved or missing: its folder is not where Resolute last saw it. Making a new project of the folder at its new place would start that one fresh, with nothing of this one.'

export const HISTORY_SAYS =
  'Resolute holds no project for this folder now: it was removed, or its folder was moved or replaced. The sessions that ran here are kept as history only.'

export default function Projects({
  onOpenSession,
  onNewSession,
}: {
  onOpenSession: (id: string, ended?: boolean) => unknown
  onNewSession: (path: string) => Promise<void>
}) {
  const [projects, setProjects] = useState<Project[] | null>(null)
  const [failed, setFailed] = useState<string | null>(null)
  const [unreadable, setUnreadable] = useState<string[]>([])
  const [projectsFile, setProjectsFile] = useState<string | null>(null)
  const [refused, setRefused] = useState<Record<string, string>>({})
  const [open, setOpen] = useState<string | null>(null)
  const [creating, setCreating] = useState(false)
  const [madeBefore, setMadeBefore] = useState<string | null>(null)
  const [again, setAgain] = useState(0)
  const [deleting, setDeleting] = useState<Deleting | null>(null)
  const [moving, setMoving] = useState<Moving | null>(null)
  const [movedTo, setMovedTo] = useState<MovedTo | null>(null)
  const [moveHeld, setMoveHeld] = useState<string | null>(null)
  const [copies, setCopies] = useState<Copy[]>([])
  const [adopting, setAdopting] = useState<Adopting | null>(null)
  const [heldForYou, setHeldForYou] = useState<HeldForYou[]>([])
  const [accepting, setAccepting] = useState<Accepting | null>(null)
  const [removing, setRemoving] = useState<string | null>(null)
  const [removed, setRemoved] = useState<{ name: string; shareDeleted: boolean } | null>(null)

  const reached = useTimesReached()
  const revision = useTimesChanged('sessions')
  const onceStart = useSubmitOnce()
  const onceAct = useSubmitOnce()

  const refuse = (key: string, err: unknown) =>
    setRefused((held) => ({ ...held, [key]: err instanceof Error ? err.message : String(err) }))
  const clear = (key: string) =>
    setRefused((held) => {
      const next = { ...held }
      delete next[key]
      return next
    })
  const lifecycle = (type: 'project.close' | 'project.reopen', project: Project) =>
    onceAct(() => {
      clear(project.key)
      return reply({ type, ...projectNamed(project.id, project.path) }).then(
        () => setAgain((seen) => seen + 1),
        (err: unknown) => refuse(project.key, err),
      )
    })
  const removeNow = (project: Project) =>
    onceAct(() => {
      clear(project.key)
      setRemoved(null)
      return reply({ type: 'project.remove', ...projectNamed(project.id, project.path) }).then(
        (data) => {
          setRemoving(null)
          setRemoved({ name: project.name, shareDeleted: (data as { share_deleted?: unknown }).share_deleted === true })
          setAgain((seen) => seen + 1)
        },
        (err: unknown) => refuse(project.key, err),
      )
    })
  const askToDelete = (project: Project) =>
    onceAct(() => {
      clear(project.key)
      const named = projectNamed(project.id, project.path)
      return reply({ type: 'project.delete.plan', ...named }).then(
        (data) => {
          const plan = data as { files?: unknown; bytes?: unknown; name?: unknown; sessions_open?: unknown; plan?: unknown }
          setDeleting({
            key: project.key,
            named,
            typed: '',
            plan: {
              files: Number(plan.files ?? 0),
              bytes: Number(plan.bytes ?? 0),
              name: String(plan.name ?? ''),
              open: Array.isArray(plan.sessions_open) ? plan.sessions_open.length : 0,
              token: String(plan.plan ?? ''),
            },
          })
        },
        (err: unknown) => refuse(project.key, err),
      )
    })
  const moveNow = (held: Moving) =>
    onceAct(() => {
      setMoving({ ...held, refused: null })
      return reply({ type: 'project.move', ...held.named, to: held.to.trim(), password: held.password }).then(
        (data) => {
          const said = data as { project_id?: unknown; project_path?: unknown; from?: unknown; regrant?: unknown }
          const id = typeof said.project_id === 'string' && said.project_id.length > 0 ? said.project_id : null
          setMoving(null)
          setMovedTo({
            key: id === null ? held.key : `id ${id}`,
            to: String(said.project_path ?? held.to),
            from: String(said.from ?? held.named.project_path),
            regrant: Array.isArray(said.regrant) ? said.regrant.map(asRegrant) : null,
          })
          setAgain((seen) => seen + 1)
        },
        (err: unknown) => setMoving({ ...held, password: '', refused: err instanceof Error ? err.message : String(err) }),
      )
    })
  const adoptNow = (held: Adopting) =>
    onceAct(() => {
      setAdopting({ ...held, refused: null })
      return reply({ type: 'project.copy.new', path: held.path, name: held.name.trim() }).then(
        () => {
          setAdopting(null)
          setAgain((seen) => seen + 1)
        },
        (err: unknown) => setAdopting({ ...held, refused: err instanceof Error ? err.message : String(err) }),
      )
    })
  const acceptNow = (held: HeldForYou, typed: Accepting) =>
    onceAct(() => {
      setAccepting({ ...typed, refused: null })
      return reply({ type: 'project.accept', project_id: held.id, project_path: held.path, identity: typed.identity, password: typed.password }).then(
        () => {
          setAccepting(null)
          setAgain((seen) => seen + 1)
        },
        (err: unknown) => setAccepting({ ...typed, password: '', refused: err instanceof Error ? err.message : String(err) }),
      )
    })
  const deleteNow = (held: Deleting) =>
    onceAct(() => {
      clear(held.key)
      return reply({ type: 'project.delete', ...held.named, name: held.typed, plan: held.plan?.token ?? '' }).then(
        () => {
          setDeleting(null)
          setAgain((seen) => seen + 1)
        },
        (err: unknown) => refuse(held.key, err),
      )
    })


  useEffect(() => {
    let dropped = false
    reply({ type: 'projects' })
      .then((data) => {
        if (dropped) return
        const held = data as { projects?: unknown; unreadable?: unknown; projects_file?: unknown; set_aside_file?: unknown; history?: unknown; move_held?: unknown; copies?: unknown; needs_the_operator?: unknown }
        const rows = [...listIn(held, 'projects', 'projects'), ...(Array.isArray(held.history) ? held.history : [])]
        setProjects(rows.map(asProject))
        setCopies(Array.isArray(held.copies) ? held.copies.map(asCopy) : [])
        const stillHeld = Array.isArray(held.needs_the_operator) ? held.needs_the_operator.map(asHeldForYou) : []
        setHeldForYou(stillHeld)
        setAccepting((typed) => {
          const listed = typed === null ? undefined : stillHeld.find((entry) => entry.id === typed.id)
          if (typed === null || listed === undefined || listed.identity === null) return null
          if (listed.identity === typed.identity) return typed
          return { id: typed.id, identity: listed.identity, password: '', refused: 'The folder changed while you were accepting it, so nothing was sent. Read again what the page says it holds, and accept it only if you know this folder is the project.' }
        })
        setUnreadable(Array.isArray(held.unreadable) ? held.unreadable.map(String) : [])
        setMoveHeld(typeof held.move_held === 'string' && held.move_held.length > 0 ? held.move_held : null)
        const unread = [held.projects_file, held.set_aside_file].filter((said): said is string => typeof said === 'string' && said.length > 0)
        setProjectsFile(unread.length > 0 ? unread.join(' ') : null)
        setFailed(null)
      })
      .catch((err: unknown) => {
        if (dropped) return
        setProjects(null)
        setFailed(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached, revision, again])

  if (open !== null) {
    const opened = projects?.find((project) => project.key === open || project.path === open)
    const path = opened?.path ?? open
    return (
      <ProjectPage
        path={path}
        projectId={opened?.id ?? null}
        name={opened?.name ?? ''}
        sessions={opened?.rows ?? []}
        notice={[madeBefore === path ? 'Already a project; opened as is.' : null, refused[path] ?? null, opened === undefined ? null : refused[opened.key] ?? null].filter((said) => said !== null).join(' ') || null}
        onBack={() => {
          setOpen(null)
          setMadeBefore(null)
        }}
        onOpenSession={onOpenSession}
        onNewSession={onNewSession}
      />
    )
  }

  if (creating) {
    return (
      <div className="projects">
        <NewProject
          onCreated={(path, created, start) => {
            setCreating(false)
            setMadeBefore(created ? null : path)
            setOpen(path)
            if (start) void onNewSession(path).catch((err: unknown) => refuse(path, err))
          }}
          onCancel={() => setCreating(false)}
        />
      </div>
    )
  }

  const copiesShown =
    copies.length === 0 ? null : (
      <section className="projects__closed" aria-label="Copies of projects">
        <h3>Copies of projects</h3>
        {copies.map((copy) => (
          <div className="project project--copy" key={copy.path} role="group" aria-label={copy.path}>
            <span className="project__path">{copy.path}</span>
            <p className="project__gone">{copySays(copy)}</p>
            {adopting !== null && adopting.path === copy.path ? (
              <div className="project__move">
                <p>
                  {NEW_FROM_COPY_SAYS} {copy.keeps}
                </p>
                <label className="row__label">
                  The new project's name
                  <input
                    className="field"
                    aria-label="The new project's name"
                    spellCheck={false}
                    autoComplete="off"
                    value={adopting.name}
                    onChange={(event) => setAdopting({ ...adopting, name: event.target.value })}
                  />
                </label>
                {adopting.refused === null ? null : (
                  <p className="project__refused" role="alert">
                    {adopting.refused}
                  </p>
                )}
                <PageActionButton type="button" className="btn btn--primary" disabled={adopting.name.trim().length === 0} onClick={adoptNow(adopting)}>
                  Make it a new project
                </PageActionButton>
                <button type="button" className="btn" onClick={() => setAdopting(null)}>
                  Cancel
                </button>
              </div>
            ) : (
              <PageActionButton type="button" className="btn" onClick={() => setAdopting({ path: copy.path, name: '', refused: null })}>
                Make it a new project…
              </PageActionButton>
            )}
          </div>
        ))}
      </section>
    )

  const heldShown =
    heldForYou.length === 0 ? null : (
      <section className="projects__closed" aria-label="Projects held for you">
        <h3>Projects held for you</h3>
        {heldForYou.map((held) => (
          <div className="project project--copy" key={held.id} role="group" aria-label={held.path}>
            <span className="project__path">{held.path}</span>
            <p className="project__held" role="status">
              {held.said}
            </p>
            {held.identity === null ? null : accepting !== null && accepting.id === held.id ? (
              <div className="project__move">
                <p>{ACCEPT_SAYS}</p>
                <label className="row__label">
                  User password
                  <input
                    className="field"
                    type="password"
                    aria-label="User password"
                    autoComplete="new-password"
                    value={accepting.password}
                    onChange={(event) => setAccepting({ ...accepting, password: event.target.value })}
                  />
                </label>
                {accepting.refused === null ? null : (
                  <p className="project__refused" role="alert">
                    {accepting.refused}
                  </p>
                )}
                <PageActionButton type="button" className="btn btn--primary" needed="admin" disabled={accepting.password.length === 0} onClick={acceptNow(held, accepting)}>
                  Accept this folder
                </PageActionButton>
                <button type="button" className="btn" onClick={() => setAccepting(null)}>
                  Cancel
                </button>
              </div>
            ) : (
              <PageActionButton type="button" className="btn" needed="admin" onClick={() => setAccepting({ id: held.id, identity: held.identity ?? '', password: '', refused: null })}>
                Accept this folder…
              </PageActionButton>
            )}
          </div>
        ))}
      </section>
    )

  const removedSaid =
    removed === null ? null : (
      <p className="project__refused" role="status">
        {removed.name} was removed from Resolute; its folder is untouched.{' '}
        {removed.shareDeleted ? 'Its share was deleted; sharing again remakes it from the folder.' : 'It had no share, so none was deleted.'}
      </p>
    )

  const newProject = (
    <div className="projects__bar">
      <button type="button" className="btn btn--primary" onClick={() => setCreating(true)}>
        New project
      </button>
    </div>
  )

  if (failed !== null) return <p className="stub" role="alert">{failed}</p>
  if (projects === null) return <p className="stub">Loading projects.</p>
  const notCounted =
    unreadable.length === 0 ? null : (
      <p className="project__refused" role="status">
        {unreadable.length.toLocaleString()} session{unreadable.length === 1 ? '' : 's'} not read, not counted: {unreadable.join('; ')}
      </p>
    )
  const listUnread =
    projectsFile === null ? null : (
      <p className="project__refused" role="alert">
        {projectsFile}
      </p>
    )
  if (projects.length === 0 && (notCounted !== null || listUnread !== null)) {
    return <div className="projects">{newProject}{removedSaid}{listUnread}{notCounted}{heldShown}{copiesShown}</div>
  }
  if (projects.length === 0) {
    return (
      <div className="projects">
        {newProject}
        {removedSaid}
        <section className="projects__empty" aria-label="No projects yet">
          <p className="stub">
            No projects yet.
          </p>
          <p className="projects__invite">
            A project is a folder with a board: the goals you agree with the agent, the cards that get them done and the checks that say when each is finished. Make one from a new folder or one you already work in.
          </p>
          <button type="button" className="btn btn--primary" onClick={() => setCreating(true)}>
            Create your first project
          </button>
        </section>
        {heldShown}
        {copiesShown}
      </div>
    )
  }

  const shown = projects.filter((project) => project.id !== null && !project.closed)
  const closed = projects.filter((project) => project.id !== null && project.closed)
  const history = projects.filter((project) => project.id === null)
  const card = (project: Project) => (
    <section className={`project project--card project--${project.template}`} key={project.key} aria-label={project.name}>
      <header className="project__head">
        <span className="project__mark" aria-hidden>
          {TEMPLATE_MARKS[project.template].mark}
        </span>
        <div className="project__title">
          <h3 className="project__name">{project.name}</h3>
          <p className="project__path">{project.path}</p>
        </div>
        {project.exists && project.id !== null ? (
          <button type="button" className="btn" onClick={() => setOpen(project.key)}>
            Open
          </button>
        ) : null}
        {project.exists && project.id !== null ? (
          <PageActionButton
            type="button"
            className="btn"
            onClick={onceStart(() => {
              clear(project.key)
              return onNewSession(project.path).catch((err: unknown) => refuse(project.key, err))
            })}
          >
            New session here
          </PageActionButton>
        ) : null}
      </header>

      {project.board !== null ? <p className="project__board">{boardSaid(project.board)}</p> : null}
      <p className="project__count">
        {project.sessions.toLocaleString()} session
        {project.sessions === 1 ? '' : 's'}
        {notCounted === null ? '' : ' that could be read'}
        {project.live > 0 ? `, ${project.live} live` : ''}
      </p>
      <p className="project__now">{sessionsOpenSaid(project.rows)}</p>
      {project.lastActivity.length > 0 ? <p className="project__when">Last activity {project.lastActivity}</p> : null}

      {project.exists && project.id !== null ? null : (
        <p className="project__gone" role="status">
          {project.id === null ? HISTORY_SAYS : MOVED_SAYS}
        </p>
      )}

      {project.exists || project.id === null || moveHeld === null ? null : (
        <p className="project__held" role="status">
          {moveHeld}
        </p>
      )}

      {project.exists || project.id === null || moveHeld !== null || (moving !== null && moving.key === project.key) ? null : (
        <div className="project__lifecycle">
          <PageActionButton
            type="button"
            className="btn btn--primary"
            needed="admin"
            onClick={() => setMoving({ key: project.key, named: projectNamed(project.id, project.path), to: '', password: '', refused: null })}
          >
            Move…
          </PageActionButton>
        </div>
      )}

      {moving !== null && moving.key === project.key ? (
        <div className="project__move" role="group" aria-label={`Move ${project.name}`}>
          <p>{MOVE_SAYS}</p>
          <label className="row__label">
            The folder's new place
            <input
              className="field"
              aria-label="The folder's new place"
              placeholder="/home/you/work"
              spellCheck={false}
              autoComplete="off"
              value={moving.to}
              onChange={(event) => setMoving({ ...moving, to: event.target.value })}
            />
          </label>
          <label className="row__label">
            User password
            <input
              className="field"
              type="password"
              aria-label="User password"
              autoComplete="new-password"
              value={moving.password}
              onChange={(event) => setMoving({ ...moving, password: event.target.value })}
            />
          </label>
          {moving.refused === null ? null : (
            <p className="project__refused" role="alert">
              {moving.refused}
            </p>
          )}
          <PageActionButton
            type="button"
            className="btn btn--primary"
            needed="admin"
            disabled={moving.to.trim().length === 0 || moving.password.length === 0}
            onClick={moveNow(moving)}
          >
            Move the project
          </PageActionButton>
          <button type="button" className="btn" onClick={() => setMoving(null)}>
            Cancel
          </button>
        </div>
      ) : null}

      {movedTo !== null && movedTo.key === project.key ? (
        <div className="project__moved" role="status" aria-label={`${project.name} moved`}>
          <p>
            Moved from {movedTo.from} to {movedTo.to}.{' '}
            {movedTo.regrant === null
              ? 'Permissions given for the old place were not carried.'
              : movedTo.regrant.length === 0
              ? 'No permission was given for the old place, so there is nothing to grant again.'
              : `${plural(movedTo.regrant.length, 'permission')} given for the old place ${movedTo.regrant.length === 1 ? 'was' : 'were'} not carried. Grant again only the ones you still want:`}
          </p>
          {movedTo.regrant === null || movedTo.regrant.length === 0 ? null : (
            <ul className="project__regrant">
              {movedTo.regrant.map((held, index) => (
                <li key={index}>
                  <span>{held.source}</span>
                  {held.instruction.length > 0 ? <span className="hint"> {held.instruction}</span> : null}
                  {held.command.length === 0 ? null : <code title="One click selects the whole command">{held.command}</code>}
                </li>
              ))}
            </ul>
          )}
          <button type="button" className="btn" onClick={() => setMovedTo(null)}>
            Done
          </button>
        </div>
      ) : null}

      {refused[project.key] === undefined ? null : (
        <p className="project__refused" role="alert">
          {refused[project.key]}
        </p>
      )}

      <div className="project__list">
        {project.rows.map((held) => (
          <button
            key={held.id}
            type="button"
            className="projectRow"
            onClick={() => onOpenSession(held.id, !held.live && TERMINAL.has(held.state))}
          >
            <span className="projectRow__label">{held.label}</span>
            <span className="projectRow__state">{held.said}</span>
            <span className="projectRow__when">{held.lastActivity}</span>
            {held.notWhole.length > 0 ? (
              <span className="projectRow__state">{held.notWhole}</span>
            ) : null}
          </button>
        ))}
      </div>

      {project.id === null ? null : (
        <div className="project__lifecycle" aria-label={`Close, remove or delete ${project.name}`}>
          <PageActionButton type="button" className="btn" title={LIFECYCLE_SAYS.close} onClick={lifecycle('project.close', project)}>
            Close
          </PageActionButton>
          <PageActionButton type="button" className="btn" title={`${LIFECYCLE_SAYS.remove} ${LIFECYCLE_SAYS.share}`} onClick={() => setRemoving(project.key)}>
            Remove from Resolute…
          </PageActionButton>
          {project.exists ? (
            <PageActionButton type="button" className="btn btn--danger" title={LIFECYCLE_SAYS.delete} onClick={askToDelete(project)}>
              Delete the folder…
            </PageActionButton>
          ) : null}
        </div>
      )}
      {project.id === null ? null : (
        <p className="hint">
          {LIFECYCLE_SAYS.close} {LIFECYCLE_SAYS.remove}
        </p>
      )}

      {removing === project.key ? (
        <div className="project__move" role="group" aria-label={`Remove ${project.name}`}>
          <p>
            {LIFECYCLE_SAYS.remove} {LIFECYCLE_SAYS.share}
          </p>
          <PageActionButton type="button" className="btn btn--danger" onClick={removeNow(project)}>
            Remove it
          </PageActionButton>
          <button type="button" className="btn" onClick={() => setRemoving(null)}>
            Keep it
          </button>
        </div>
      ) : null}

      {deleting !== null && deleting.key === project.key && deleting.plan !== null ? (
        <div className="project__delete" role="group" aria-label={`Delete ${deleting.plan.name}`}>
          <p>
            {LIFECYCLE_SAYS.delete} That is {deleting.plan.files.toLocaleString()} file{deleting.plan.files === 1 ? '' : 's'}, {plural(deleting.plan.bytes, 'byte')}. It is refused while a session is open in the folder or in any folder inside it ({deleting.plan.open} open now). Resolute's own data is never touched.
          </p>
          <label className="row__label">
            Type the folder's name, <code>{deleting.plan.name}</code>, to delete it
            <input
              className="field"
              aria-label="The folder's name"
              spellCheck={false}
              autoComplete="off"
              value={deleting.typed}
              onChange={(event) => setDeleting({ ...deleting, typed: event.target.value })}
            />
          </label>
          <PageActionButton
            type="button"
            className="btn btn--danger"
            disabled={deleting.typed !== deleting.plan.name}
            needed="admin"
            onClick={deleteNow(deleting)}
          >
            Delete the folder
          </PageActionButton>
          <button type="button" className="btn" onClick={() => setDeleting(null)}>
            Keep it
          </button>
        </div>
      ) : null}
    </section>
  )

  return (
    <div className="projects">
      {newProject}
      {removedSaid}
      {listUnread}
      {notCounted}
      {heldShown}
      {shown.map(card)}
      {history.length > 0 ? (
        <section className="projects__history" aria-label="History">
          <h3>History</h3>
          {history.map(card)}
        </section>
      ) : null}
      {copiesShown}
      {closed.length > 0 ? (
        <section className="projects__closed" aria-label="Closed projects">
          <h3>Closed projects</h3>
          {closed.map((project) => (
            <div className="project project--closed" key={project.key}>
              <span className="project__path">{project.path}</span>
              <PageActionButton type="button" className="btn" onClick={lifecycle('project.reopen', project)}>
                Reopen
              </PageActionButton>
              {refused[project.key] === undefined ? null : (
                <p className="project__refused" role="alert">
                  {refused[project.key]}
                </p>
              )}
            </div>
          ))}
        </section>
      ) : null}
    </div>
  )
}
