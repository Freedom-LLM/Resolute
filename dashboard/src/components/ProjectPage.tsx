import { PageActionButton, pageSettingLevel } from './PageActions'
import { useEffect, useRef, useState } from 'react'
import type { ReactNode } from 'react'
import { reply, watch } from '../daemon'
import { listIn } from '../answered'
import { scrollInItsBox } from '../scrollInItsBox'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { useSubmitOnce } from '../submitOnce'
import CardControls, { type LiveSession } from './CardControls'
import PermissionAsk, { shownWhole, type Ask } from './PermissionAsk'
import { decideTheAsk, usePageLevel } from './decideAsk'
import {
  COLUMNS,
  avatarClass,
  borderClass,
  cardsById,
  crew,
  dayOrNight,
  etaWords,
  holdingBack,
  holdsWords,
  coordinatorView,
  CLAMP_AT,
  LABEL_LIMIT,
  optionLabels,
  ignoredWords,
  unreadableWords,
  definitionUnread,
  recordsMissing,
  hours,
  plural,
  recordWords,
  shiftLine,
  shiftTitle,
  shortDate,
  slopeHeadline,
  stillRunning,
  whenShort,
  whoText,
  asBoard,
  type Board,
  type Card,
  type CardReport,
  type Goal,
  type Asked,
  type LogPage,
  type LogRecord,
  type ProjectSetting,
  type NeedsYou,
  type Shift,
  type ShiftReport,
  type Who,
} from './projectBoard'
import { projectNamed, type ProjectNamed } from '../projectNamed'

export type ProjectSession = { id: string; label: string; state: string; said?: string; lastActivity: string; live?: boolean }

type Lens = 'goal' | 'owner' | 'time'

type Tab = 'overview' | 'sessions' | 'decisions' | 'log' | 'advanced'

type Opened =
  | { kind: 'card'; report: CardReport }
  | { kind: 'shift'; report: ShiftReport }
  | { kind: 'next' }

function said(err: unknown): string {
  return err instanceof Error ? err.message : String(err)
}

function Avatar({ who }: { who: Who | null }) {
  if (who === null) return <span className="pp-who pp-who--none">nobody yet</span>
  if (who.kind === 'daemon') {
    return (
      <span className="pp-who pp-who--resolute">
        <span className="pp-av pp-av--resolute" aria-hidden>
          R
        </span>
        Resolute
      </span>
    )
  }
  const kind = who.kind === 'person' ? 'person' : who.kind === 'agent' ? 'agent' : who.kind
  return (
    <span className="pp-who">
      <span className={'pp-av ' + avatarClass(who.name)} aria-hidden>
        {who.name.slice(0, 1).toUpperCase()}
      </span>
      {who.name}
      <span className={'pp-kind pp-kind--' + kind}>{kind}</span>
    </span>
  )
}

function Bar({ percent, mini = false }: { percent: number | null; mini?: boolean }) {
  if (percent === null) return <span className="pp-sub">No percentage measured</span>
  return (
    <div className={mini ? 'pp-mini' : 'pp-prog'} role="presentation">
      <i style={{ width: `${Math.max(0, Math.min(100, percent))}%` }} />
    </div>
  )
}

function CardTile({ card, onOpen }: { card: Card; onOpen: (id: string) => void }) {
  const percent = card.total > 0 ? Math.floor((card.passed * 100) / card.total) : null
  return (
    <button type="button" className={'pp-glass pp-card' + borderClass(card.border)} onClick={() => onOpen(card.id)}>
      <span className="pp-card__t">{card.title}</span>
      <span className="pp-card__f">
        <Avatar who={card.owner} />
        <span>
          {card.passed}/{card.total}
        </span>
      </span>
      {card.column === 'doing' ? <Bar percent={percent} mini /> : null}
    </button>
  )
}

function NeedsYouItem({
  item,
  cards,
  named,
  onOpenCard,
  onOpenSession,
  onRefused,
}: {
  item: NeedsYou
  cards: Map<string, Card>
  named: ProjectNamed
  onOpenCard: (id: string) => void
  onOpenSession: (id: string) => unknown
  onRefused: (why: string | null) => void
}) {
  const once = useSubmitOnce()
  const [typed, setTyped] = useState('')
  const [whole, setWhole] = useState(false)
  const [accepting, setAccepting] = useState(false)
  const [askRefused, setAskRefused] = useState<string | null>(null)
  const pageLevel = usePageLevel()
  const grantsForTheSession = pageLevel === 'admin'
  const card = item.card ? cards.get(item.card) : undefined
  const goal = item.goal ? cards.get(item.goal) : undefined
  const where = card ? `card "${card.title}"` : goal ? `goal "${goal.title}"` : 'the project'
  const act = (work: () => Promise<unknown>) =>
    once(() => {
      onRefused(null)
      return work().then(
        (data) => onRefused(ignoredWords(data)),
        (err: unknown) => onRefused(said(err)),
      )
    })
  const answer = (text: string) =>
    reply({ type: 'project.note', ...named, text, card: item.card, answers: item.seq ?? null })

  const longItem =
    Array.from(item.text).length > CLAMP_AT || (item.options ?? []).some((option) => Array.from(option).length > LABEL_LIMIT)
  let lead: ReactNode
  let actions: ReactNode
  if (item.kind === 'decision') {
    const options = item.options ?? []
    const labels = optionLabels(options)
    lead = <><b>Decision:</b> {item.text}</>
    actions = options.map((option, index) => (
      <PageActionButton key={index} type="button" className="pp-btn pp-btn--blue pp-btn--option" title={option} onClick={act(() => answer(option))}>
        {labels[index]}
      </PageActionButton>
    ))
  } else if (item.kind === 'question') {
    lead = <><b>Question:</b> {item.text}</>
    actions = (
      <>
        <input
          className="pp-in pp-in--answer"
          aria-label={`Answer: ${item.text}`}
          placeholder="Your answer"
          value={typed}
          onChange={(event) => setTyped(event.target.value)}
        />
        <PageActionButton type="button" className="pp-btn pp-btn--blue" disabled={typed.trim().length === 0} onClick={act(() => answer(typed))}>
          Answer
        </PageActionButton>
      </>
    )
  } else if (item.kind === 'permission') {
    const ask: Ask = {
      callId: item.call_id ?? '',
      tool: item.tool ?? '',
      grantScope: item.grant_scope ?? '',
      folderScope: item.folder_scope ?? '',
      whole: item.whole ?? '',
      facts: item.facts ?? [],
      details: item.details ?? [],
      kind: item.prompt_kind ?? '',
      heading: item.heading ?? '',
      confirm: item.confirm !== false,
      needsUserPassword: item.needs_user_password === true,
    }
    lead = (
      <PermissionAsk
        ask={ask}
        refused={askRefused}
        onAnswer={(answer, typedHere) => {
          setAskRefused(null)
          return Promise.resolve(onOpenSession(item.session_id ?? ''))
            .then(() => decideTheAsk(item.session_id ?? '', item.call_id ?? '', answer, typedHere, ask.kind))
            .catch((err: unknown) => setAskRefused(said(err)))
        }}
        grantsForTheSession={grantsForTheSession}
        pageLevel={pageLevel}
      />
    )
    actions = (
      <button type="button" className="pp-btn" onClick={() => onOpenSession(item.session_id ?? '')}>
        Open the session
      </button>
    )
  } else if (item.kind === 'session_question') {
    lead = <><b>Session question:</b> {item.text}</>
    actions = (
      <button type="button" className="pp-btn pp-btn--blue" onClick={() => onOpenSession(item.session_id ?? '')}>
        Answer in the session
      </button>
    )
  } else {
    const open = card ? card.checks.map((check, index) => ({ check, index })).filter(({ check }) => check.person && !check.passed) : []
    lead = (
      <>
        <b>Review:</b> "{item.text}"
        {card ? ` is ready, ${card.passed} of ${plural(card.total, 'check')} pass.` : ''}
        {accepting
          ? open.map(({ check, index }) => (
              <span className="pp-accepting" key={index}>
                Accepting passes this check: <q>{check.text}</q>
                <PageActionButton
                  type="button"
                  className="pp-btn pp-btn--blue"
                  aria-label={`Pass: ${check.text}`}
                  onClick={act(() => reply({ type: 'project.check', ...named, card: item.card, index }))}
                >
                  Pass this check
                </PageActionButton>
              </span>
            ))
          : null}
      </>
    )
    actions = (
      <>
        <button type="button" className="pp-btn" onClick={() => item.card && onOpenCard(item.card)}>
          See the card
        </button>
        {accepting ? (
          <button type="button" className="pp-btn" onClick={() => setAccepting(false)}>
            Cancel
          </button>
        ) : (
          <button type="button" className="pp-btn pp-btn--blue" disabled={open.length === 0} onClick={() => setAccepting(true)}>
            Accept
          </button>
        )}
      </>
    )
  }

  return (
    <div className={'pp-glass pp-item' + borderClass(item.border)}>
      <p className={'pp-item__text' + (!whole && longItem ? ' pp-clamp' : '')}>{lead}</p>
      {longItem ? (
        <button type="button" className="pp-link pp-more-toggle" aria-expanded={whole} onClick={() => setWhole((open) => !open)}>
          {whole ? 'Show less' : 'Show all'}
        </button>
      ) : null}
      {whole && (item.options ?? []).some((option) => Array.from(option).length > LABEL_LIMIT) ? (
        <ol className="pp-options-whole">
          {(item.options ?? []).map((option, index) => (
            <li key={index}>{option}</li>
          ))}
        </ol>
      ) : null}
      <div className="pp-acts">{actions}</div>
      <p className="pp-from">
        {whoText(item.from)} · {where} · {holdsWords(item)}
      </p>
    </div>
  )
}

function Report({
  opened,
  board,
  named,
  live,
  cards,
  now,
  onOpenCard,
  onOpenSession,
  onClose,
}: {
  opened: Opened
  board: Board
  named: ProjectNamed
  live: LiveSession[]
  cards: Map<string, Card>
  now: number
  onOpenCard: (id: string) => void
  onOpenSession: (id: string) => unknown
  onClose: () => void
}) {
  const shown = useRef<HTMLElement>(null)
  const [showFiles, setShowFiles] = useState(false)
  useEffect(() => {
    setShowFiles(false)
    scrollInItsBox(shown.current, 'nearest', 'smooth')
  }, [opened])
  const log = (records: LogRecord[]) => (
    <div className="pp-log">
      <b>Log</b>
      {records.length === 0 ? <div className="pp-empty">nothing recorded</div> : null}
      {records.map((record) => (
        <div key={record.seq}>
          {whenShort(record.ts, now)} {whoText(record.by)} · {recordWords(record, cards)}
        </div>
      ))}
    </div>
  )
  let body: ReactNode
  if (opened.kind === 'card') {
    const { card, goal, records, asks, sessions, files } = opened.report
    const parent = goal ? cards.get(goal) : undefined
    const percent = card.total > 0 ? Math.floor((card.passed * 100) / card.total) : null
    body = (
      <>
        <div>
          <h3>{card.title}</h3>
          <p className="pp-from">
            {parent ? `Goal "${parent.title}" · ` : ''}
            owner {card.owner ? whoText(card.owner) : 'nobody yet'} · since {shortDate(card.added_at)}
            {card.total > 0 ? ` · ${card.passed} of ${plural(card.total, 'check')} pass (${percent}%)` : ''}
          </p>
          {card.detail.length > 0 ? <p className="pp-detail__text">{card.detail}</p> : null}
          <CardControls
            key={`${card.id} ${card.updated_at} ${records.reduce((newest, record) => Math.max(newest, record.seq), -1)}`}
            card={card}
            named={named}
            isGoal={card.parent === null}
            cardsUnder={board.goals.find((one) => one.id === card.id)?.cards.filter((one) => one.column !== 'dropped').length ?? 0}
            live={live}
            onDone={() => onOpenCard(card.id)}
          />
          {asks.length > 0 ? (
            <ul className="pp-checks">
              {asks.map((ask) => (
                <li key={ask.seq} className="pp-no">
                  Open question from {whoText(ask.by)}, {whenShort(ask.at, now)}: {ask.text}
                  {ask.options.length > 0 ? ` (${ask.options.join(' / ')})` : ''}
                </li>
              ))}
            </ul>
          ) : null}
        </div>
        <div>
          {log(records)}
          <div className="pp-detail__acts">
            {card.session_id ? (
              <button type="button" className="pp-btn" onClick={() => onOpenSession(card.session_id ?? '')}>
                {card.owner ? `Open the session of ${whoText(card.owner)}` : 'Open its session'}
              </button>
            ) : null}
            <button type="button" className="pp-btn" aria-expanded={showFiles} disabled={files.length === 0} onClick={() => setShowFiles((open) => !open)}>
              Files changed ({files.length}{opened.report.files_truncated ? ' shown' : ''})
            </button>
            {sessions
              .filter((id) => id !== card.session_id)
              .map((id) => (
                <button key={id} type="button" className="pp-btn" onClick={() => onOpenSession(id)}>
                  Earlier session {id}
                </button>
              ))}
          </div>
          {opened.report.files_truncated ? <p className="pp-sub">Showing {plural(files.length, 'file')} changed; additional files are omitted.</p> : null}
          {showFiles ? (
            <ul className="pp-files" aria-label="Files changed">
              {files.map((file) => (
                <li key={file}>
                  <code>{shownWhole(file).shown}</code>
                </li>
              ))}
            </ul>
          ) : null}
        </div>
      </>
    )
  } else if (opened.kind === 'shift') {
    const { shift, records, cards: moved } = opened.report
    body = (
      <>
        <div>
          <h3>
            {dayOrNight(shift.start)}, {shortDate(shift.start)}
          </h3>
          <p className="pp-from">
            {crew(shift)} · {hours(shift)} h · {plural(shift.records, 'record')} · {shiftLine(shift, cards)}
          </p>
          {shift.handoff ? <p className="pp-detail__text">{shift.handoff}</p> : null}
          <ul className="pp-checks">
            {moved.map((card) => (
              <li key={card.id} className={card.column === 'done' ? 'pp-ok' : 'pp-no'}>
                <button type="button" className="pp-link" onClick={() => onOpenCard(card.id)}>
                  {card.column === 'done' ? '✔' : '○'} {card.title} · {card.passed}/{card.total}
                </button>
              </li>
            ))}
          </ul>
        </div>
        {log(records)}
      </>
    )
  } else {
    const next = board.briefing.next.map((id) => cards.get(id)).filter((card): card is Card => card !== undefined)
    body = (
      <>
        <div>
          <h3>Next</h3>
          <ul className="pp-checks">
            {next.map((card) => (
              <li key={card.id} className="pp-no">
                <button type="button" className="pp-link" onClick={() => onOpenCard(card.id)}>
                  ○ {card.title} · {card.owner ? whoText(card.owner) : 'nobody yet'}
                </button>
              </li>
            ))}
          </ul>
        </div>
        <div className="pp-log">
          <b>Handoff</b>
          <div>{board.briefing.handoff ?? 'No handoff written yet.'}</div>
          {board.briefing.handoff === null ? <div className="pp-sub">A session leaves one when it stops working the board.</div> : null}
        </div>
      </>
    )
  }
  return (
    <section className="pp-glass pp-detail" aria-label="Report" ref={shown}>
      {body}
      <button type="button" className="pp-detail__close pp-btn" onClick={onClose}>
        Close
      </button>
    </section>
  )
}

export const A_CARD_NEEDS_A_CHECK = 'A card needs at least one check: it is done when its checks pass. Type one per line to add it.'

function namedAs(name: string, path: string): string {
  if (name.trim().length > 0) return name
  const parts = path.split('/').filter((part) => part.length > 0)
  return parts.length > 0 ? parts[parts.length - 1] : path
}

export default function ProjectPage({
  path,
  projectId = null,
  name = '',
  sessions,
  notice = null,
  onBack,
  onOpenSession,
  onNewSession,
}: {
  path: string
  projectId?: string | null
  name?: string
  sessions: ProjectSession[]
  notice?: string | null
  onBack: () => void
  onOpenSession: (id: string) => unknown
  onNewSession: (path: string) => Promise<void>
}) {
  const named = projectNamed(projectId, path)
  const [board, setBoard] = useState<Board | null>(null)
  const [failed, setFailed] = useState<string | null>(null)
  const [changed, setChanged] = useState(0)
  const [lens, setLens] = useState<Lens>('goal')
  const [tab, setTab] = useState<Tab>('overview')
  const [opened, setOpened] = useState<Opened | null>(null)
  const [typed, setTyped] = useState('')
  const [adding, setAdding] = useState(false)
  const [addingGoal, setAddingGoal] = useState(false)
  const [goalTitle, setGoalTitle] = useState('')
  const [cardTitle, setCardTitle] = useState('')
  const [goalFor, setGoalFor] = useState('')
  const [checksTyped, setChecksTyped] = useState('')
  const [refused, setRefused] = useState<string | null>(null)
  const [asked, setAsked] = useState<Asked | null>(null)
  const [settings, setSettings] = useState<ProjectSetting[] | null>(null)
  const [settingsFailed, setSettingsFailed] = useState<string | null>(null)
  const [drafts, setDrafts] = useState<Record<string, string>>({})
  const [settingRefused, setSettingRefused] = useState<Record<string, string>>({})
  const [settingSaved, setSettingSaved] = useState<string | null>(null)
  const [log, setLog] = useState<LogPage | null>(null)
  const [logFailed, setLogFailed] = useState<string | null>(null)
  const reached = useTimesReached()
  const sessionsMoved = useTimesChanged('sessions')
  const once = useSubmitOnce()

  useEffect(
    () =>
      watch((message) => {
        if (message.type === 'project.changed' && message.project_path === path) setChanged((seen) => seen + 1)
      }),
    [path],
  )

  useEffect(() => {
    let dropped = false
    reply({ type: 'project.board', ...named })
      .then((data) => {
        if (dropped) return
        setBoard(asBoard(data))
        setFailed(null)
      })
      .catch((err: unknown) => {
        if (!dropped) setFailed(said(err))
      })
    return () => {
      dropped = true
    }
  }, [path, reached, changed, sessionsMoved])

  const openCardId = opened?.kind === 'card' ? opened.report.card.id : null
  useEffect(() => {
    if (openCardId === null) return
    let dropped = false
    reply({ type: 'project.report', ...named, card: openCardId })
      .then((data) => {
        if (dropped) return
        setOpened((now) =>
          now?.kind === 'card' && now.report.card.id === openCardId ? { kind: 'card', report: data as CardReport } : now,
        )
      })
      .catch((err: unknown) => {
        if (!dropped) setRefused(said(err))
      })
    return () => {
      dropped = true
    }
  }, [openCardId, path, reached, changed, sessionsMoved])

  useEffect(() => {
    if (tab !== 'log') return
    let dropped = false
    reply({ type: 'project.log', ...named })
      .then((data) => {
        if (dropped) return
        setLog(data as LogPage)
        setLogFailed(null)
      })
      .catch((err: unknown) => {
        if (!dropped) setLogFailed(said(err))
      })
    return () => {
      dropped = true
    }
  }, [tab, path, reached, changed])

  useEffect(() => {
    if (tab !== 'advanced') return
    let dropped = false
    reply({ type: 'project.settings', ...named })
      .then((data) => {
        if (dropped) return
        const rows = listIn(data, 'settings', 'settings of this project') as ProjectSetting[]
        setSettings(rows)
        setDrafts(Object.fromEntries(rows.map((row) => [row.key, row.value ?? ''])))
        setSettingsFailed(null)
      })
      .catch((err: unknown) => {
        if (!dropped) setSettingsFailed(said(err))
      })
    return () => {
      dropped = true
    }
  }, [tab, path, reached, changed])

  const saveSetting = (key: string) =>
    once(() => {
      setSettingSaved(null)
      setSettingRefused((held) => {
        const next = { ...held }
        delete next[key]
        return next
      })
      return reply({ type: 'project.setting.set', ...named, key, value: drafts[key] ?? '' }).then(
        (data) => {
          const ignored = ignoredWords(data)
          if (ignored !== null) setSettingRefused((held) => ({ ...held, [key]: ignored }))
          else setSettingSaved(key)
          setChanged((seen) => seen + 1)
        },
        (err: unknown) => setSettingRefused((held) => ({ ...held, [key]: said(err) })),
      )
    })

  const goTab = (next: Tab) => {
    setTab(next)
    setOpened(null)
  }

  const older = () => {
    const last = log ? log.records[log.records.length - 1] : undefined
    if (!log || !last) return Promise.resolve()
    return reply({ type: 'project.log', ...named, before: last.seq })
      .then((data) => {
        const page = data as LogPage
        setLog((held) => {
          if (!held) return page
          const seen = new Set(held.records.map((record) => record.seq))
          return { records: [...held.records, ...page.records.filter((record) => !seen.has(record.seq))], more: page.more, unreadable: page.unreadable }
        })
        setLogFailed(null)
      })
      .catch((err: unknown) => setLogFailed(said(err)))
  }

  const act = (work: () => Promise<unknown>, after?: () => void) =>
    once(() => {
      setRefused(null)
      return work().then(
        (data) => {
          setRefused(ignoredWords(data))
          after?.()
        },
        (err: unknown) => setRefused(said(err)),
      )
    })

  const openCard = (card: string) =>
    reply({ type: 'project.report', ...named, card })
      .then((data) => setOpened({ kind: 'card', report: data as CardReport }))
      .catch((err: unknown) => setRefused(said(err)))

  const openShift = (shift: number) =>
    reply({ type: 'project.report', ...named, shift })
      .then((data) => setOpened({ kind: 'shift', report: data as ShiftReport }))
      .catch((err: unknown) => setRefused(said(err)))

  if (board === null) {
    return (
      <div className="pp">
        <div className="pp-wrap">
          <button type="button" className="pp-btn" onClick={onBack}>
            All projects
          </button>
          <header className="pp-glass pp-head">
            <div className="pp-seal" aria-hidden>
              <span>{namedAs(name, path).slice(0, 1).toUpperCase()}</span>
            </div>
            <div>
              <h1>{namedAs(name, path)}</h1>
              <div className="pp-where">{path}</div>
            </div>
          </header>
          {failed !== null ? (
            <p className="pp-refused" role="alert">
              {failed}
            </p>
          ) : (
            <p className="pp-empty">Loading board.</p>
          )}
        </div>
      </div>
    )
  }

  const now = Date.now()
  const cards = cardsById(board)
  const coordinatorsUnread = typeof board.project.coordinator_file === 'string' && board.project.coordinator_file.length > 0 ? board.project.coordinator_file : null
  const coordinator: ReturnType<typeof coordinatorView> =
    coordinatorsUnread !== null ? { tone: 'failed', pill: 'Coordinator not known', after: '' } : coordinatorView(board.project.coordinator)
  const liveSessions: LiveSession[] = sessions.filter((one) => one.live === true).map((one) => ({ id: one.id, label: one.label }))
  const current = board.shifts.length > 0 && stillRunning(board.shifts[0], now) ? board.shifts[0] : null
  const lastAt = board.briefing.last ? board.shifts.findIndex((shift) => shift.start === board.briefing.last?.start) : -1
  const toReview = board.rulings.filter((ruling) => !ruling.reviewed)
  const tallest = Math.max(1, ...board.bars.map((bar) => bar.passed))
  const holding = holdingBack(board.needs_you)
  const titles = (ids: string[]) =>
    ids.slice(0, 3).map((id) => <li key={id}>{cards.get(id)?.title ?? id}</li>)
  const more = (ids: string[]) => (ids.length > 3 ? <li className="pp-more">and {ids.length - 3} more</li> : null)
  const live = board.goals.filter((goal) => goal.column !== 'dropped')
  const shiftWords = (shift: Shift | null) =>
    shift === null
      ? 'No shift on record yet.'
      : `${dayOrNight(shift.start)}, ${hours(shift)} h, ${crew(shift)}. ${plural(shift.checks_passed, 'check')} passed; ${plural(shift.cards_done.length, 'card')} done.`

  const addCard = () => {
    const checks = checksTyped.split('\n').map((line) => line.trim()).filter((line) => line.length > 0)
    return reply({ type: 'project.add', ...named, title: cardTitle.trim(), parent: goalFor, checks })
  }

  const goalRow = (goal: Goal) => (
    <div className="pp-row" key={goal.id}>
      <button type="button" className={'pp-glass pp-goal' + borderClass(goal.border)} onClick={() => void openCard(goal.id)}>
        <b>{goal.title}</b>
        <span className="pp-goal__meta">
          {plural(goal.cards.filter((card) => card.column !== 'dropped').length, 'card')}
          {goal.owner ? ` · lead ${whoText(goal.owner)}` : ''}
        </span>
        <Bar percent={goal.progress.percent} />
        <span className="pp-goal__eta">{etaWords(goal)}</span>
      </button>
      {COLUMNS.map((column) => {
        const here = goal.cards.filter((card) => card.column === column.id)
        return (
          <div className="pp-cell" key={column.id}>
            {here.length === 0 ? <div className="pp-empty">nothing</div> : null}
            {here.map((card) => (
              <CardTile key={card.id} card={card} onOpen={(id) => void openCard(id)} />
            ))}
          </div>
        )
      })}
    </div>
  )

  const owners = (
    <div className="pp-glass pp-list" aria-label="By owner">
      {board.owners.length === 0 ? <div className="pp-empty pp-owner">No card has an owner yet.</div> : null}
      {board.owners.map((row) => (
        <div className="pp-owner" key={row.owner.kind + row.owner.name}>
          <b>
            <Avatar who={row.owner} />
          </b>
          <div className="pp-chips">
            {row.doing.map((id) => {
              const card = cards.get(id)
              return (
                <button key={id} type="button" className="pp-chip" onClick={() => void openCard(id)}>
                  {card ? `${card.title} ${card.passed}/${card.total}` : id}
                </button>
              )
            })}
            {row.waiting.length > 0 ? <span className="pp-chip">{row.waiting.length} waiting</span> : null}
            {row.idle_minutes !== null ? (
              <span className="pp-idle">
                idle {row.idle_minutes} min · {plural(row.queued.length, 'card')} queued for {whoText(row.owner)}
              </span>
            ) : row.queued.length > 0 ? (
              <span className="pp-chip">+ {row.queued.length} queued</span>
            ) : null}
          </div>
        </div>
      ))}
    </div>
  )

  const times = (
    <div className="pp-glass pp-list" aria-label="By time">
      {board.shifts.length === 0 ? <div className="pp-empty pp-shift">No shift on record yet.</div> : null}
      {board.shifts.map((shift, index) => (
        <button type="button" className="pp-shift" key={shift.start} onClick={() => void openShift(index)}>
          <b>{shiftTitle(shift, now)}</b>
          <span>{shiftLine(shift, cards)}</span>
        </button>
      ))}
    </div>
  )

  return (
    <div className="pp">
      <div className="pp-orbs" aria-hidden>
        <i />
        <i />
        <i />
        <i />
        <i />
      </div>
      <div className="pp-stripe" />
      <div className="pp-wrap">
        <button type="button" className="pp-back" onClick={onBack}>
          ‹ All projects
        </button>

        <header className="pp-glass pp-head">
          <div className="pp-seal" aria-hidden>
            <span>{board.project.name.slice(0, 1).toUpperCase()}</span>
          </div>
          <div>
            <h1>{board.project.name}</h1>
            <div className="pp-where">
              {board.project.path}
              {board.project.lead ? ` · lead: ${whoText(board.project.lead)}` : ''}
            </div>
          </div>
          <div className="pp-live">
            <span className="pp-pill">
              {board.project.live_sessions > 0 || (board.project.sessions?.open ?? 0) > 0 ? <span className="pp-dot" /> : null}
              {current ? `${dayOrNight(current.start)} · ` : ''}
              {board.project.sessions ? board.project.sessions.said : `${plural(board.project.live_sessions, 'session')} working`}
            </span>
            <span className={'pp-pill pp-pill--' + coordinator.tone} role={coordinator.tone === 'failed' ? 'alert' : undefined}>
              {coordinator.tone === 'working' || coordinator.tone === 'waiting' ? <span className="pp-dot" /> : null}
              {coordinator.pill}
            </span>
            {board.project.coordinator !== null ? (
              <button type="button" className="pp-btn" onClick={() => onOpenSession(board.project.coordinator?.session_id ?? '')}>
                Open the coordinator
              </button>
            ) : null}
          </div>
        </header>

        <div className="pp-bar">
          <div className="pp-tabs" role="tablist">
            <button type="button" role="tab" aria-selected={tab === 'overview'} className={'pp-tab' + (tab === 'overview' ? ' pp-on' : '')} onClick={() => goTab('overview')}>
              Overview
            </button>
            <button type="button" role="tab" aria-selected={tab === 'sessions'} className={'pp-tab' + (tab === 'sessions' ? ' pp-on' : '')} onClick={() => goTab('sessions')}>
              Sessions ({sessions.length})
            </button>
            <button type="button" role="tab" aria-selected={tab === 'decisions'} className={'pp-tab' + (tab === 'decisions' ? ' pp-on' : '')} onClick={() => goTab('decisions')}>
              Decisions ({toReview.length} to review)
            </button>
            <button type="button" role="tab" aria-selected={tab === 'log'} className={'pp-tab' + (tab === 'log' ? ' pp-on' : '')} onClick={() => goTab('log')}>
              Log
            </button>
            <button type="button" role="tab" aria-selected={tab === 'advanced'} className={'pp-tab' + (tab === 'advanced' ? ' pp-on' : '')} onClick={() => goTab('advanced')}>
              Advanced
            </button>
          </div>
          <div className="pp-ask">
            <input
              className="pp-in"
              aria-label="Say what you want done"
              placeholder="Say what you want done, and the coordinator takes it..."
              value={typed}
              onChange={(event) => setTyped(event.target.value)}
            />
            {coordinatorsUnread === null ? (
              <PageActionButton
                type="button"
                className="pp-btn pp-btn--blue"
                disabled={typed.trim().length === 0}
                onClick={once(() => {
                  setRefused(null)
                  setAsked(null)
                  return reply({ type: 'project.ask', ...named, text: typed.trim() }).then(
                    (data) => {
                      const held = data as { session_id?: unknown; started?: unknown }
                      setRefused(ignoredWords(data))
                      setAsked({ session_id: String(held.session_id ?? ''), started: held.started === true })
                      setTyped('')
                    },
                    (err: unknown) => setRefused(said(err)),
                  )
                })}
              >
                Ask
              </PageActionButton>
            ) : null}
            <button type="button" className="pp-btn" aria-expanded={adding} onClick={() => setAdding((open) => !open)}>
              + Card
            </button>
            <button type="button" className="pp-btn" aria-expanded={addingGoal} onClick={() => setAddingGoal((open) => !open)}>
              + Goal
            </button>
            <PageActionButton type="button" className="pp-btn pp-btn--red" onClick={act(() => onNewSession(path))}>
              New session
            </PageActionButton>
          </div>
        </div>

        {coordinator.tone === 'none' ? (
          <p className="pp-sub pp-explain">
            The coordinator keeps this board and takes what you ask here. The next session started in this folder takes the role, Ask starts one, and the Sessions tab can make an open session the coordinator.
          </p>
        ) : null}
        {coordinatorsUnread !== null ? (
          <p className="pp-refused" role="alert">
            The record of this project&apos;s coordinators cannot be read, so Ask is not offered until it is repaired: {coordinatorsUnread}
          </p>
        ) : null}

        {addingGoal ? (
          <div className="pp-glass pp-adding" aria-label="New goal">
            <label>
              Goal title
              <input className="pp-in" aria-label="Goal title" value={goalTitle} onChange={(event) => setGoalTitle(event.target.value)} />
            </label>
            <PageActionButton
              type="button"
              className="pp-btn pp-btn--blue"
              disabled={goalTitle.trim().length === 0}
              onClick={act(() => reply({ type: 'project.add', ...named, title: goalTitle.trim() }), () => {
                setGoalTitle('')
                setAddingGoal(false)
              })}
            >
              Add the goal
            </PageActionButton>
          </div>
        ) : null}

        {adding && live.length === 0 ? (
          <div className="pp-glass pp-adding" aria-label="New card">
            <p className="pp-sub">A card belongs to a goal: add a goal first.</p>
            <button
              type="button"
              className="pp-btn pp-btn--blue"
              onClick={() => {
                setAdding(false)
                setAddingGoal(true)
              }}
            >
              Add a goal
            </button>
          </div>
        ) : null}

        {adding && live.length > 0 ? (
          <div className="pp-glass pp-adding" aria-label="New card">
            <label>
              Card title
              <input className="pp-in" aria-label="Card title" value={cardTitle} onChange={(event) => setCardTitle(event.target.value)} />
            </label>
            <label>
              Goal
              <select className="pp-in" value={goalFor} onChange={(event) => setGoalFor(event.target.value)}>
                <option value="">Choose the goal it belongs to</option>
                {live.map((goal) => (
                  <option key={goal.id} value={goal.id}>
                    {goal.title}
                  </option>
                ))}
              </select>
            </label>
            <label>
              Checks (one per line)
              <textarea className="pp-in" rows={3} value={checksTyped} onChange={(event) => setChecksTyped(event.target.value)} />
            </label>
            <PageActionButton
              type="button"
              className="pp-btn pp-btn--blue"
              disabled={cardTitle.trim().length === 0 || goalFor.length === 0 || checksTyped.trim().length === 0}
              onClick={act(addCard, () => {
                setCardTitle('')
                setChecksTyped('')
                setAdding(false)
              })}
            >
              Add the card
            </PageActionButton>
            {checksTyped.trim().length === 0 ? <p className="pp-sub" role="status">{A_CARD_NEEDS_A_CHECK}</p> : null}
          </div>
        ) : null}

        {asked !== null ? (
          <p className="pp-refused pp-sent" role="status">
            Sent to the coordinator.{asked.started ? ' It was started for this.' : ''}
            {coordinator.after.length > 0 && board.project.coordinator?.session_id === asked.session_id ? ` ${coordinator.after}` : ''}{' '}
            {asked.session_id.length > 0 ? (
              <button type="button" className="pp-btn" onClick={() => onOpenSession(asked.session_id)}>
                Open the coordinator
              </button>
            ) : null}
          </p>
        ) : null}
        {definitionUnread(board) !== null ? (
          <p className="pp-refused" role="alert">
            Project definition not read: {definitionUnread(board)}
          </p>
        ) : null}
        {notice !== null ? (
          <p className="pp-refused pp-notice" role="status">
            {notice}
          </p>
        ) : null}
        {refused !== null ? (
          <p className="pp-refused" role="alert">
            {refused}
          </p>
        ) : null}
        {failed !== null ? (
          <p className="pp-refused" role="alert">
            Board not refreshed, may be out of date: {failed}
          </p>
        ) : null}
        {board.unreadable.length > 0 ? (
          <p className="pp-refused" role="status">
            {unreadableWords(board.unreadable)}
          </p>
        ) : null}
        {recordsMissing(board) !== null ? (
          <p className="pp-refused" role="alert">
            Records {recordsMissing(board)} are missing from this board's log, so it is partial and takes no new record. The operator restores the log from a backup that reaches the last of them, or accepts the loss at the daemon host's own terminal with <code>resolute project reset-seq {board.project.path}</code>.
          </p>
        ) : null}

        {tab === 'sessions' ? (
          <div className="pp-glass pp-list">
            {sessions.length === 0 ? <div className="pp-empty pp-shift">No sessions yet.</div> : null}
            {sessions.map((held) => (
              <div className="pp-session" key={held.id}>
                <button type="button" className="pp-shift" onClick={() => onOpenSession(held.id)}>
                  <b>{held.label}</b>
                  <span>
                    {held.said ?? held.state} · {held.lastActivity}
                  </span>
                </button>
                {held.live === true && board.project.coordinator?.session_id !== held.id ? (
                  <PageActionButton
                    type="button"
                    className="pp-btn"
                    aria-label={`Make ${held.label} the coordinator`}
                    onClick={act(() => reply({ type: 'project.coordinator', ...named, session_id: held.id }))}
                  >
                    Make it the coordinator
                  </PageActionButton>
                ) : null}
              </div>
            ))}
          </div>
        ) : null}

        {tab === 'decisions' ? (
          <div className="pp-glass pp-list">
            {board.rulings.length === 0 ? <div className="pp-empty pp-shift">No rulings yet.</div> : null}
            {board.rulings.map((ruling) => (
              <div className="pp-owner pp-ruling" key={ruling.seq}>
                <span className="pp-from">
                  {whenShort(ruling.at, now)} · {whoText(ruling.by)}
                  {ruling.card ? ` · card "${cards.get(ruling.card)?.title ?? ruling.card}"` : ''}
                </span>
                <div className="pp-chips">
                  <span>{ruling.text}</span>
                  {ruling.reviewed ? (
                    <span className="pp-chip">reviewed</span>
                  ) : (
                    <PageActionButton
                      type="button"
                      className="pp-btn pp-btn--blue"
                      onClick={act(() =>
                        reply({ type: 'project.note', ...named, text: 'Reviewed and kept.', card: ruling.card, answers: ruling.seq }),
                      )}
                    >
                      Keep it
                    </PageActionButton>
                  )}
                </div>
              </div>
            ))}
          </div>
        ) : null}

        {tab === 'log' ? (
          <>
            {logFailed !== null ? (
              <p className="pp-refused" role="alert">
                Log not read: {logFailed}
              </p>
            ) : null}
            {log === null && logFailed === null ? <p className="pp-empty">Loading log.</p> : null}
            {log !== null && log.unreadable > 0 ? (
              <p className="pp-refused" role="status">
                {plural(log.unreadable, 'line')} of the project log could not be read and {log.unreadable === 1 ? 'is' : 'are'} not listed.
              </p>
            ) : null}
            {log !== null ? (
              <div className="pp-glass pp-list" aria-label="Project log">
                {log.records.length === 0 ? <div className="pp-empty pp-shift">No records yet.</div> : null}
                {log.records.map((record) => {
                  const card = record.card ? cards.get(record.card) : undefined
                  return (
                    <div className="pp-owner pp-logrow" key={record.seq}>
                      <span className="pp-from">
                        {whenShort(record.ts, now)} · <Avatar who={record.by} />
                      </span>
                      <div className="pp-chips">
                        <span>{recordWords(record, cards)}</span>
                        {record.card ? (
                          <button type="button" className="pp-chip" onClick={() => void openCard(record.card ?? '')}>
                            {card ? card.title : record.card}
                          </button>
                        ) : null}
                      </div>
                    </div>
                  )
                })}
              </div>
            ) : null}
            {log !== null && log.more ? (
              <button type="button" className="pp-btn pp-older" onClick={once(older)}>
                Older records
              </button>
            ) : null}
            {opened !== null ? (
              <Report
                opened={opened}
                board={board}
                named={named}
                live={liveSessions}
                cards={cards}
                now={now}
                onOpenCard={(id) => void openCard(id)}
                onOpenSession={onOpenSession}
                onClose={() => setOpened(null)}
              />
            ) : null}
          </>
        ) : null}

        {tab === 'advanced' ? (
          <>
            {settingsFailed !== null ? (
              <p className="pp-refused" role="alert">
                Settings not read: {settingsFailed}
              </p>
            ) : null}
            {settings === null && settingsFailed === null ? <p className="pp-empty">Loading settings.</p> : null}
            {settings !== null ? (
              <div className="pp-glass pp-list" aria-label="Project settings">
                {settings.length === 0 ? <div className="pp-empty pp-shift">No project settings.</div> : null}
                {settings.map((row) => (
                  <div className="pp-owner pp-setting" key={row.key} aria-label={row.key}>
                    <code>{row.key}</code>
                    <div className="pp-chips">
                      <input
                        className="pp-in pp-in--small"
                        aria-label={`Value of ${row.key}`}
                        placeholder="yours"
                        value={drafts[row.key] ?? ''}
                        onChange={(event) => setDrafts((held) => ({ ...held, [row.key]: event.target.value }))}
                      />
                      <span className="pp-from">{row.value === null ? 'Unset here: yours applies.' : 'Set for this project.'}</span>
                      <PageActionButton
                        type="button"
                        className="pp-btn pp-btn--blue"
                        disabled={(drafts[row.key] ?? '') === (row.value ?? '')}
                        needed={pageSettingLevel(row.key)} onClick={saveSetting(row.key)}
                      >
                        Save
                      </PageActionButton>
                      {row.value !== null ? (
                        <button
                          type="button"
                          className="pp-btn"
                          onClick={() => {
                            setDrafts((held) => ({ ...held, [row.key]: '' }))
                          }}
                        >
                          Clear
                        </button>
                      ) : null}
                      {settingSaved === row.key ? <span className="pp-from" role="status">Saved.</span> : null}
                      {settingRefused[row.key] !== undefined ? (
                        <p className="pp-refused pp-refused--beside" role="alert">
                          {settingRefused[row.key]}
                        </p>
                      ) : null}
                    </div>
                  </div>
                ))}
              </div>
            ) : null}
          </>
        ) : null}

        {tab === 'overview' ? (
          <>
            <section className="pp-glass pp-slope">
              <div
                className="pp-ring"
                style={{ background: `conic-gradient(from 0deg, var(--pp-claret) 0, var(--pp-claret-hi) ${board.progress.percent ?? 0}%, rgba(255,255,255,.07) ${board.progress.percent ?? 0}%)` }}
              >
                <div>
                  <span>
                    <b className={board.progress.percent === null ? 'pp-ring__words' : undefined}>{board.progress.percent === null ? board.progress.partial ? 'Unknown' : 'No checks defined' : `${board.progress.percent}%`}</b>
                    <small>
                      {board.progress.percent === null ? 'percentage unavailable' : <>of all checks<br />passing</>}
                    </small>
                  </span>
                </div>
              </div>
              <div>
                <h3>{slopeHeadline(board.goals)}</h3>
                <p>
                  {board.progress.total === 0 ? (
                    'No card has a check yet.'
                  ) : (
                    <>
                      {board.progress.passed.toLocaleString()} of {plural(board.progress.total, 'check')} pass.
                    </>
                  )}{' '}
                  {board.progress.partial ? 'Counts cover readable records only; progress and finish are unknown.' : board.progress.total === 0 ? null : board.progress.passed >= board.progress.total ? (
                    'Every check passes.'
                  ) : board.pace.shifts_left === null ? (
                    'No finish estimate yet.'
                  ) : (
                    <>
                      Estimated finish: about{' '}
                      <b>{plural(Math.max(1, Math.ceil(board.pace.shifts_left)), 'shift')}</b>.
                    </>
                  )}
                  {holding ? ` ${holding}` : ''}
                </p>
                <div className="pp-spark">
                  {board.bars.map((bar, index) => (
                    <i
                      key={bar.start}
                      className={index === board.bars.length - 1 && current && current.start === bar.start ? 'pp-now' : undefined}
                      style={{ height: `${Math.max(4, Math.round((bar.passed / tallest) * 52))}px` }}
                      title={`${plural(bar.passed, 'check')} passing at the end of the shift that started ${shortDate(bar.start)}`}
                    />
                  ))}
                </div>
                <div className="pp-sparkl">
                  {board.bars.map((bar, index) => (
                    <span key={bar.start}>
                      {index === board.bars.length - 1 && current && current.start === bar.start ? 'now' : shortDate(bar.start)}
                    </span>
                  ))}
                </div>
              </div>
            </section>

            <h2>
              What needs you <small>{board.needs_you.length} · border = what it holds up</small>
            </h2>
            <div className="pp-inbox">
              {board.needs_you.length === 0 ? <div className="pp-empty">Nothing is waiting on you.</div> : null}
              {board.needs_you.map((item) => (
                <NeedsYouItem
                  key={`${item.kind} ${item.seq ?? ''} ${item.call_id ?? ''} ${item.card ?? ''} ${item.since}`}
                  item={item}
                  cards={cards}
                  named={named}
                  onOpenCard={(id) => void openCard(id)}
                  onOpenSession={onOpenSession}
                  onRefused={setRefused}
                />
              ))}
            </div>

            <h2>
              Briefing
            </h2>
            <div className="pp-three">
              <button type="button" className="pp-glass pp-brief" disabled={lastAt < 0} onClick={() => void openShift(lastAt)}>
                <span className="pp-brief__h">
                  Last time <span className="pp-brief__a">Full report ›</span>
                </span>
                <p>{shiftWords(board.briefing.last)}</p>
                {board.briefing.last === null ? <p className="pp-sub">Filled once a goal, card or note is recorded: each stretch of board work is a shift.</p> : null}
              </button>
              <button type="button" className="pp-glass pp-brief" disabled={lastAt < 0} onClick={() => void openShift(lastAt)}>
                <span className="pp-brief__h">
                  Done <span className="pp-brief__a">Full report ›</span>
                </span>
                {board.briefing.done.length === 0 ? <p>No card finished last time.</p> : null}
                {board.briefing.done.length === 0 ? <p className="pp-sub">A card lands here in the shift its last check passes.</p> : null}
                <ul>
                  {titles(board.briefing.done)}
                  {more(board.briefing.done)}
                </ul>
              </button>
              <button type="button" className="pp-glass pp-brief" onClick={() => setOpened({ kind: 'next' })}>
                <span className="pp-brief__h">
                  Next <span className="pp-brief__a">Full report ›</span>
                </span>
                {board.briefing.next.length === 0 ? <p>Nothing is queued next.</p> : null}
                {board.briefing.next.length === 0 ? <p className="pp-sub">Cards on the board that nobody has started are listed here.</p> : null}
                <ul>
                  {titles(board.briefing.next)}
                  {more(board.briefing.next)}
                </ul>
              </button>
            </div>

            <h2>
              What's moving <small>by {lens}</small>
              <span className="pp-lens" role="tablist">
                {(['goal', 'owner', 'time'] as Lens[]).map((one) => (
                  <button
                    key={one}
                    type="button"
                    role="tab"
                    aria-selected={lens === one}
                    className={'pp-tab' + (lens === one ? ' pp-on' : '')}
                    onClick={() => setLens(one)}
                  >
                    By {one}
                  </button>
                ))}
              </span>
            </h2>

            {lens === 'goal' ? (
              <div className="pp-board">
                <div className="pp-row pp-row--head">
                  <span />
                  {COLUMNS.map((column) => (
                    <span className="pp-colh" key={column.id}>
                      {column.label}
                    </span>
                  ))}
                </div>
                {live.length === 0 ? (
                  <div className="pp-empty pp-first">
                    No goals yet. A project starts with the goals you agree with the agent; cards and their checks come under them.
                    <button type="button" className="pp-btn pp-btn--blue" onClick={() => setAddingGoal(true)}>
                      Add the first goal
                    </button>
                  </div>
                ) : null}
                {live.map(goalRow)}
              </div>
            ) : null}
            {lens === 'owner' ? owners : null}
            {lens === 'time' ? times : null}

            {lens === 'goal' ? (
              <>
                <h2>
                  By owner and time
                </h2>
                <div className="pp-split">
                  {owners}
                  {times}
                </div>
              </>
            ) : null}

            {opened !== null ? (
              <Report
                opened={opened}
                board={board}
                named={named}
                live={liveSessions}
                cards={cards}
                now={now}
                onOpenCard={(id) => void openCard(id)}
                onOpenSession={onOpenSession}
                onClose={() => setOpened(null)}
              />
            ) : null}

            <p className="pp-foot">
              Border: red = blocking now · yellow = blocking soon · green = not blocking
            </p>
          </>
        ) : null}
      </div>
    </div>
  )
}
