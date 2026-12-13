import { useTimesReached } from '../reachable'
import { PageActionButton, usePageAction } from './PageActions'
import { useCallback, useEffect, useRef, useState } from 'react'
import type { ReactNode } from 'react'
import {
  PanelIcon,
  SearchIcon,
  PlusIcon,
  ChronicleIcon,
  PluginsIcon,
  SkillsIcon,
  CanaryIcon,
  ProjectsIcon,
  GearIcon,
  ChevronIcon,
  ThemeIcon,
  CloseIcon,
  PinIcon,
} from './Icons'
import { StarRing } from './StarRing'
import { formatWhen } from './schedule'
import ConnectionStatus from './ConnectionStatus'
import type { Activity, Connection } from './ConnectionStatus'
import SessionMenu from './SessionMenu'
import type { Session } from './SessionMenu'
import { reply, watch } from '../daemon'
import type { ServerMessage } from '../daemon'
import { listIn } from '../answered'
import { dayOf, directoryOf, firstWordsSaid, isSessionFolder, sessionName, startedAt } from '../sessionName'
import { TERMINAL, isTerminal } from '../attachment'
import { plural } from '../plural'

function highlight(text: string, query: string): ReactNode {
  if (query.length === 0) return text

  const haystack = text.toLowerCase()
  const needle = query.toLowerCase()
  const parts: ReactNode[] = []
  let at = 0
  let found = haystack.indexOf(needle, at)

  while (found !== -1) {
    if (found > at) parts.push(text.slice(at, found))
    parts.push(
      <mark key={found} className="hit">
        {text.slice(found, found + needle.length)}
      </mark>,
    )
    at = found + needle.length
    found = haystack.indexOf(needle, at)
  }

  if (at < text.length) parts.push(text.slice(at))
  return parts
}

function excerpt(text: string, query: string): string {
  const at = text.toLowerCase().indexOf(query.toLowerCase())
  if (at === -1) return text
  const start = Math.max(0, at - 24)
  const head = start === 0 ? '' : '\u2026'
  return head + text.slice(start)
}

export const SESSIONS_AT_ONCE = 200

const PHONE_WIDTH = '(max-width: 640px)'

function toTheSecond(date: Date, said: string): string {
  const seconds = String(date.getUTCSeconds()).padStart(2, '0')
  return said.replace(/(\d{1,2}:\d{2})( [AP]M)/, '$1:' + seconds + '$2')
}

export default function Rail({
  theme,
  onToggleTheme,
  themeUnkept,
  themeUnread,
  onRailInteract,
  onOpenSettings,
  onNewSession,
  connection,
  connectionWhy,
  activity = 'idle',
  session,
  onAttach,
  attachFailed,
  onOpenChronicle,
  onViewLog,
  onRemoved,
  chronicleOpen,
  onOpenPlugins,
  pluginsOpen,
  onOpenSkills,
  skillsOpen,
  onOpenCanaries,
  canariesOpen,
  onOpenProjects,
  projectsOpen,
  waiting = [],
}: {
  theme: 'light' | 'dark'
  onToggleTheme: () => void
  themeUnkept: string
  themeUnread: string
  onRailInteract: () => void
  onOpenSettings: () => void
  onNewSession: () => void
  connection: Connection
  connectionWhy: string | null
  activity?: Activity
  session: string | null
  onAttach: (id: string, ended?: boolean) => void
  attachFailed: string | null
  onOpenChronicle: () => void
  onViewLog: (id: string) => void
  onRemoved: (id: string) => void
  chronicleOpen: boolean
  onOpenPlugins: () => void
  pluginsOpen: boolean
  onOpenSkills: () => void
  skillsOpen: boolean
  onOpenCanaries: () => void
  canariesOpen: boolean
  onOpenProjects: () => void
  projectsOpen: boolean
  waiting?: string[]
}) {
  const [sessionsOpen, setSessionsOpen] = useState(true)
  const startOnce = () => {
    if (onAPhone()) setDocked(true)
    onNewSession()
  }
  const onAPhone = () => typeof window.matchMedia === 'function' && window.matchMedia(PHONE_WIDTH).matches
  const [docked, setDocked] = useState(onAPhone)
  const mayStartAgain = usePageAction('write').allowed
  const chose = (then: () => void) => () => {
    if (onAPhone()) setDocked(true)
    then()
  }
  const [searching, setSearching] = useState(false)
  const [query, setQuery] = useState('')
  const [sessions, setSessions] = useState<Session[] | null>(null)
  const [marksUnread, setMarksUnread] = useState('')
  const [unreadable, setUnreadable] = useState<string[]>([])
  const [notWhole, setNotWhole] = useState<Record<string, string>>({})
  const [menuSaid, setMenuSaid] = useState('')
  const [history, setHistory] = useState<Record<string, string>>({})
  const [listFailed, setListFailed] = useState<string | null>(null)

  const listing = useRef(0)

  const listInFlight = useRef(false)
  const listAgain = useRef(false)
  const relist = useCallback(async () => {
    if (listInFlight.current) {
      listAgain.current = true
      return
    }
    const once = async () => {
      const mine = listing.current + 1
      listing.current = mine
      let data: { sessions?: unknown; marks_unread?: unknown; unreadable?: unknown }
      try {
        data = (await reply({ type: 'list', all: true })) as {
          sessions?: unknown
          marks_unread?: unknown
          unreadable?: unknown
        }
      } catch (err: unknown) {
        if (mine === listing.current) setListFailed(err instanceof Error ? err.message : String(err))
        return
      }
      if (mine !== listing.current) return
      setListFailed(null)
      setMarksUnread(typeof data.marks_unread === 'string' ? data.marks_unread : '')
      setUnreadable(Array.isArray(data.unreadable) ? data.unreadable.map(String) : [])
      let rows: unknown[]
      try {
        rows = listIn(data, 'sessions', 'sessions')
      } catch (err: unknown) {
        setListFailed(err instanceof Error ? err.message : String(err))
        return
      }
      const named: Session[] = rows.map((raw) => {
        const row = raw as Record<string, unknown>
        const id = String(row.session_id ?? '')
        const project = String(row.project ?? '')
        const own = String(row.label ?? '').trim()
        const said = firstWordsSaid(row)
        const started = startedAt(row.started, new Date(), formatWhen)
        const place = directoryOf(project)
        const shownPlace = own.length > 0 || said.length > 0 || started.length > 0 ? place : ''
        return {
          id,
          label: own.length > 0 ? own : said.length > 0 ? said : started.length > 0 ? started : sessionName(row.label, project, id),
          directory: [isSessionFolder(shownPlace) ? '' : shownPlace, dayOf(row.started, place)].filter((part) => part.length > 0).join(' · '),
          named: own,
          running: row.live === true,
          state: String(row.state ?? ''),
          said: typeof row.state_said === 'string' && row.state_said.length > 0 ? row.state_said : String(row.state ?? ''),
          pinned: row.pinned === true,
          project,
          waitsOnYou: row.live === true && row.waiting_on_question === true,
        }
      })
      const startedOf = new Map(rows.map((raw) => [String((raw as Record<string, unknown>).session_id ?? ''), (raw as Record<string, unknown>).started]))
      const alike = new Map<string, number>()
      named.forEach((one) => alike.set(one.directory + '\n' + one.label, (alike.get(one.directory + '\n' + one.label) ?? 0) + 1))
      named.forEach((one) => {
        if ((alike.get(one.directory + '\n' + one.label) ?? 0) < 2) return
        const exact = startedAt(startedOf.get(one.id), new Date(), (date, now) => toTheSecond(date, formatWhen(date, now)))
        if (exact.length === 0) return
        if (one.named) one.directory = (one.directory ? one.directory + ', ' : '') + exact
        else one.label = exact
      })
      const still = new Map<string, Session[]>()
      named.forEach((one) => {
        const key = one.directory + '\n' + one.label
        still.set(key, [...(still.get(key) ?? []), one])
      })
      still.forEach((same) => {
        if (same.length < 2) return
        same
          .slice()
          .sort((a, b) => String(startedOf.get(a.id) ?? '').localeCompare(String(startedOf.get(b.id) ?? '')) || a.id.localeCompare(b.id))
          .forEach((one, at) => {
            const plain = one.named ? one.label : startedAt(startedOf.get(one.id), new Date(), formatWhen) || one.label
            one.label = plain + ' (' + (at + 1) + ')'
          })
      })
      named.sort((a, b) => Number(b.pinned) - Number(a.pinned))
      setNotWhole(
        Object.fromEntries(
          rows
            .map((raw) => raw as Record<string, unknown>)
            .filter((row) => typeof row.not_whole === 'string')
            .map((row) => [String(row.session_id ?? ''), String(row.not_whole)]),
        ),
      )
      setSessions(named)
      setHistory(
        Object.fromEntries(named.map((session) => [session.id, session.project])),
      )
    }
    listInFlight.current = true
    try {
      do {
        listAgain.current = false
        await once()
      } while (listAgain.current)
    } finally {
      listInFlight.current = false
    }
  }, [])

  const reached = useTimesReached()
  const [announced, setAnnounced] = useState(0)

  useEffect(() => {
    return watch((message: ServerMessage) => {
      if (message.type === 'sessions.changed' || isTerminal(message)) {
        setAnnounced((seen) => seen + 1)
      }
    })
  }, [])

  useEffect(() => {
    if (connection !== 'connected') return
    void relist()
  }, [announced, connection, relist, session, reached, activity])

  const searchRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    if (searching) searchRef.current?.focus()
  }, [searching])

  function closeSearch() {
    setSearching(false)
    setQuery('')
  }

  const term = query.trim()
  const [shown, setShown] = useState(SESSIONS_AT_ONCE)
  useEffect(() => {
    setShown(SESSIONS_AT_ONCE)
  }, [term])
  const results = (sessions ?? []).filter((row) => {
    if (term.length === 0) return true
    const body = `${row.label} ${history[row.id] ?? ''}`.toLowerCase()
    return body.includes(term.toLowerCase())
  })

  return (
    <aside
      className={docked ? 'rail rail--docked' : 'rail'}
      onClickCapture={onRailInteract}
    >
      <div className="rail__top">
        <div className="rail__brand">
          <StarRing className="rail__stars" />
          <span className="rail__mark">RESOLUTE</span>
        </div>
        <div className="rail__topActions">
          <button
            type="button"
            className="iconBtn"
            aria-label={docked ? 'Expand sidebar' : 'Collapse sidebar'}
            aria-expanded={!docked}
            onClick={() => setDocked((v) => !v)}
          >
            <PanelIcon />
          </button>
        </div>
      </div>

      <PageActionButton type="button" className="newBtn" onClick={startOnce}>
        <PlusIcon />
        <span>New session</span>
      </PageActionButton>


      <nav className="rail__nav" aria-label="Primary">
        <button
          type="button"
          className={chronicleOpen ? 'navItem navItem--on' : 'navItem'}
          aria-current={chronicleOpen ? 'page' : undefined}
          onClick={chose(onOpenChronicle)}
        >
          <ChronicleIcon className="navItem__icon" />
          <span>Chronicle</span>
        </button>
        <button
          type="button"
          className={projectsOpen ? 'navItem navItem--on' : 'navItem'}
          aria-current={projectsOpen ? 'page' : undefined}
          onClick={chose(onOpenProjects)}
        >
          <ProjectsIcon className="navItem__icon" />
          <span>Projects</span>
        </button>
        <button
          type="button"
          className={pluginsOpen ? 'navItem navItem--on' : 'navItem'}
          aria-current={pluginsOpen ? 'page' : undefined}
          onClick={chose(onOpenPlugins)}
        >
          <PluginsIcon className="navItem__icon" />
          <span>Plugins</span>
        </button>
        <button
          type="button"
          className={skillsOpen ? 'navItem navItem--on' : 'navItem'}
          aria-current={skillsOpen ? 'page' : undefined}
          onClick={chose(onOpenSkills)}
        >
          <SkillsIcon className="navItem__icon" />
          <span>Skills</span>
        </button>
        <button
          type="button"
          className={canariesOpen ? 'navItem navItem--on' : 'navItem'}
          aria-current={canariesOpen ? 'page' : undefined}
          onClick={chose(onOpenCanaries)}
        >
          <CanaryIcon className="navItem__icon" />
          <span>Canaries</span>
        </button>
      </nav>

      <div className="rail__sectionRow">
        <button
          type="button"
          className="rail__section"
          aria-expanded={sessionsOpen}
          aria-controls="rail-session-list"
          onClick={() => setSessionsOpen((v) => !v)}
        >
          <span className="rail__sectionLabel">Sessions</span>
          <ChevronIcon
            className={sessionsOpen ? 'rail__caret' : 'rail__caret rail__caret--closed'}
          />
        </button>
        <button
          type="button"
          className="iconBtn iconBtn--sm rail__search"
          aria-label="Search sessions"
          aria-expanded={searching}
          onClick={() => {
            setSessionsOpen(true)
            setSearching((v) => !v)
            if (searching) setQuery('')
          }}
        >
          <SearchIcon />
        </button>
      </div>

      {searching ? (
        <div className="railSearch">
          <SearchIcon className="railSearch__icon" />
          <label htmlFor="session-search" className="srOnly">
            Search sessions
          </label>
          <input
            id="session-search"
            ref={searchRef}
            className="railSearch__input"
            type="text"
            placeholder="Words or phrases"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Escape') {
                event.preventDefault()
                closeSearch()
              }
            }}
          />
          <button
            type="button"
            className="iconBtn iconBtn--sm"
            aria-label="Close search"
            onClick={closeSearch}
          >
            <CloseIcon />
          </button>
        </div>
      ) : null}

      {marksUnread.length > 0 && sessionsOpen ? (
        <p className="hint">
          Pins and names not read. Pin and rename are refused until the file is moved aside:{' '}
          {marksUnread}
        </p>
      ) : null}

      {unreadable.length > 0 && sessionsOpen ? (
        <p className="hint">
          {unreadable.length.toLocaleString()} session{unreadable.length === 1 ? '' : 's'} not read: {unreadable.join('; ')}
        </p>
      ) : null}

      {menuSaid.length > 0 && sessionsOpen ? (
        <p className="hint" role="status">
          {menuSaid}
        </p>
      ) : null}

      <div className="rail__list" id="rail-session-list" hidden={!sessionsOpen}>
        {(results.findIndex((row) => row.id === session) >= shown
          ? [...results.slice(0, shown), ...results.filter((row) => row.id === session)]
          : results.slice(0, shown)
        ).map((row) => {
          const body = history[row.id] ?? ''
          const inBody =
            term.length > 0 && body.toLowerCase().includes(term.toLowerCase())

          return (
            <div key={row.id} className="sessionRow">
              <PageActionButton needed="read"
                type="button"
                className={
                  row.id === session ? 'sessionItem sessionItem--on' : 'sessionItem'
                }
                aria-current={row.id === session ? 'true' : undefined}
                onClick={chose(() => onAttach(row.id, !row.running && (TERMINAL.has(row.state) || !mayStartAgain)))}
              >
                <span className="sessionItem__text">
                  <span className="sessionItem__label">
                    {row.pinned ? (
                      <PinIcon className="sessionItem__pin" />
                    ) : null}
                    {highlight(row.label, term)}
                  </span>
                  {row.directory ? <span className="sessionItem__dir">{row.directory}</span> : null}
                  {inBody ? (
                    <span className="sessionItem__hit">
                      {highlight(excerpt(body, term), term)}
                    </span>
                  ) : null}
                </span>
              </PageActionButton>
              {row.running && (row.waitsOnYou || waiting.includes(row.id)) ? (
                <span className="sessionRow__state sessionRow__state--waits">waits on you</span>
              ) : !row.running && row.state ? (
                <span className="sessionRow__state">{row.said ?? row.state}</span>
              ) : null}
              {notWhole[row.id] === undefined ? null : (
                <span className="sessionRow__state" title={notWhole[row.id]}>
                  log not whole
                </span>
              )}
              <SessionMenu
                session={row}
                onViewLog={onViewLog}
                onRemoved={onRemoved}
                onChanged={(told) => {
                  setMenuSaid(told ?? '')
                  void relist().catch(() => undefined)
                }}
              />
            </div>
          )
        })}

        {results.length > shown ? (
          <p className="rail__empty" role="status">
            {shown.toLocaleString()} of {plural(results.length, 'session')}.{' '}
            <button type="button" className="btn" onClick={() => setShown((held) => held + SESSIONS_AT_ONCE)}>
              show {Math.min(SESSIONS_AT_ONCE, results.length - shown).toLocaleString()} more
            </button>
          </p>
        ) : null}

        {attachFailed !== null ? (
          <p className="rail__empty">{attachFailed}</p>
        ) : listFailed !== null ? (
          <p className="rail__empty">{listFailed}</p>
        ) : results.length === 0 ? (
          <p className="rail__empty">
            {sessions === null
              ? 'Loading sessions.'
              : sessions.length === 0
                ? unreadable.length > 0
                  ? 'No readable sessions.'
                  : 'No sessions yet.'
                : 'No sessions match that.'}
          </p>
        ) : null}
      </div>

      <div className="rail__spacer" />

      <div className="rail__foot">
        <button
          type="button"
          className="iconBtn iconBtn--sm"
          aria-label="Settings"
          onClick={chose(onOpenSettings)}
        >
          <GearIcon />
        </button>
        <ConnectionStatus state={connection} activity={activity} why={connectionWhy} />
        <PageActionButton
          type="button"
          className="iconBtn iconBtn--sm"
          aria-label={theme === 'dark' ? 'Switch to light mode' : 'Switch to dark mode'}
          onClick={onToggleTheme}
        >
          <ThemeIcon />
        </PageActionButton>
      </div>
      {themeUnkept.length > 0 ? (
        <p className="hint rail__refused" role="status">
          The theme was not changed: {themeUnkept}
        </p>
      ) : themeUnread.length > 0 ? (
        <p className="hint rail__refused" role="status">
          The saved theme could not be read: {themeUnread}
        </p>
      ) : null}
    </aside>
  )
}
