import { PageLevelScope } from './components/PageActions'
import { useCallback, useEffect, useRef, useState } from 'react'
import Rail from './components/Rail'
import Canvas, { keepAFile, newInputId } from './components/Canvas'
import Overlay from './components/Overlay'
import SettingsPanel from './components/SettingsPanel'
import Library from './components/Library'
import Confirm, { leavingWithoutSaving } from './components/Confirm'
import Notes from './components/Notes'
import Automations from './components/Automations'
import Schedule from './components/Schedule'
import ChroniclePage, { NoSessionChosen } from './components/ChroniclePage'
import { chronicleRouteOf, type ChronicleRoute } from './chronicleRoute'
import Plugins from './components/Plugins'
import Skills from './components/Skills'
import Canaries, { CanaryAlertsWaiting } from './components/Canaries'
import { useSubmitOnce } from './submitOnce'
import Projects from './components/Projects'
import type { Activity, Connection } from './components/ConnectionStatus'
import { FONTS, SIZES } from './components/SettingsConfigurations'
import { forgetRestarts, heardDaemonRestart, inEffect, readSettings, restartDidNotHappen, restartExpected, restartMovesTo, restartPlanned, writeSettings } from './components/SettingsFields'
import PairThisDevice from './components/PairThisDevice'
import SignInHelp from './components/SignInHelp'
import UserPassword from './components/UserPassword'
import { withCodeSpans } from './components/Markdown'
import { showColor } from './colors'
import { DaemonError, aRestartIsUnderWay, authorize, call, currentToken, deliver, farewell, ok, onPasswordAsked, passwordToGive, reloadOnALaterLaunchLink, renew, reply, signInAgainAfterARestart, signInStanding, store, stream, watch } from './daemon'
import type { PasswordToGive } from './daemon'
import { reachedTheDaemon, useTimesReached } from './reachable'
import { useTimesChanged } from './changes'
import { carryToTheNewSession, newSessionStarted } from './unsent'
import type { ServerMessage } from './daemon'
import { ANSWERS } from './components/PermissionAsk'
import type { Ask } from './components/PermissionAsk'
import ReminderAsk, { asReminder } from './components/ReminderAsk'
import NewNetworkAlert from './components/NewNetworkAlert'
import UpdateAlert from './components/UpdateAlert'
import BackupNoticeBanner from './components/BackupNoticeBanner'
import DaemonNoticeBanner, { HeldOutBanner } from './components/DaemonNoticeBanner'
import DaemonDidNotRead from './components/DaemonDidNotRead'
import ElsewhereAsks from './components/ElsewhereAsks'
import { askOf, askedElsewhere, asksWaiting, toolCallOf, withoutResolved } from './askFrames'
import type { Answer, Reminder } from './components/ReminderAsk'
import { ENDED, drivable as canDrive, hearsItsQuestions, isTerminal, noteFrame, whyNot } from './attachment'
import type { Attachment } from './attachment'
import { takeHeld } from './personKey'

const OPENING_A_SESSION = 'Connecting to this session.'

function alreadyHeld(kept: string[]): string {
  return kept.length === 0 ? '' : ` It already holds ${kept.join(', ')}; name those paths in a message rather than attaching them again.`
}

function startedWithoutItsMessage(why: string, kept: string[], task: string): string {
  const message = task.length === 0 ? '' : ` The message was: ${task}`
  return `This session started without its first message: ${why}${alreadyHeld(kept)}${message}`
}

type Theme = 'light' | 'dark'
type OverlayId =
  | 'settings'
  | 'library'
  | 'notes'
  | 'automations'
  | 'schedule'
  | 'chronicle'
  | 'plugins'
  | 'skills'
  | 'canaries'
  | 'projects'

const THE_WAY_BACK = 'resolute dashboard'

const OPEN_A_PAGE_THE_DAEMON_WILL_TAKE =
  'Run `resolute dashboard` to open a page the daemon will take.'

const FIRST_WAIT_MS = 500
const LONGEST_WAIT_MS = 30000

function waitFor(attempt: number): number {
  const doubled = FIRST_WAIT_MS * 2 ** Math.min(attempt, 6)
  return Math.min(doubled, LONGEST_WAIT_MS)
}

const TRYING_AGAIN = 'Trying again.'

const RESTART_WAIT_MS = 500

const RESTART_TRIES = 120

const RESTART_SILENCE_MS = RESTART_WAIT_MS * RESTART_TRIES

const RESTARTING_WHY = 'The daemon is restarting after a saved setting. This page reconnects by itself; it may ask for your user password.'

const MOVE_WAIT_MS = RESTART_WAIT_MS * 4

const MOVING_WHY = 'The saved setting moves the dashboard, so this page stops asking at this address and opens the new one, where this browser signs in again:'

export function asSentences(...parts: (string | null)[]): string {
  return parts
    .map((part) => (part ?? '').trim())
    .filter((part) => part.length > 0)
    .map((part) => (/[.!?]$/.test(part) ? part : `${part}.`))
    .join(' ')
}

function PageApp() {
  const [connection, setConnection] = useState<Connection>('connecting')
  const [connectionWhy, setConnectionWhy] = useState<string | null>(null)
  const [refused, setRefused] = useState<string | null>(null)
  useEffect(() => reloadOnALaterLaunchLink(), [])
  const [session, setSession] = useState<string | null>(null)
  const [attachFailed, setAttachFailed] = useState<string | null>(null)
  const asked = useRef<string | null>(null)
  const generation = useRef(0)
  const [attached, setAttached] = useState(false)
  const [attachments, setAttachments] = useState<Record<string, Attachment>>({})
  const [reattached, setReattached] = useState(0)
  const attachmentsRef = useRef<Record<string, Attachment>>({})
  attachmentsRef.current = attachments
  const attachedWith = useRef<string | null>(null)
  const attaching = useRef(false)
  const [model, setModel] = useState('')
  const [overlay, setOverlay] = useState<OverlayId | null>(null)
  const [sessionKey, setSessionKey] = useState(0)
  const [injection, setInjection] = useState<{ text: string; seq: number } | null>(null)
  const [asks, setAsks] = useState<Record<string, Ask>>({})
  const [settledElsewhere, setSettledElsewhere] = useState<Record<string, string>>({})
  const [admissionNotices, setAdmissionNotices] = useState<Record<string, string>>({})
  const [queuedBehind, setQueuedBehind] = useState<Record<string, number>>({})
  const answeringHere = useRef(new Set<string>())
  const asksRef = useRef<Record<string, Ask>>({})
  asksRef.current = asks
  const [reminders, setReminders] = useState<Reminder[]>([])
  const [reminderRefused, setReminderRefused] = useState<string | null>(null)
  const [chronicleFor, setChronicleFor] = useState<string | null>(null)
  const [settingsDirty, setSettingsDirty] = useState(false)
  const markSettingsDirty = useCallback(() => setSettingsDirty(true), [])
  const [notesDirty, setNotesDirty] = useState(false)
  const [settingsRev, setSettingsRev] = useState(0)
  const [notesRev, setNotesRev] = useState(0)
  const [confirm, setConfirm] = useState<{ next: OverlayId | null } | null>(null)

  function goTo(next: OverlayId | null) {
    if (next === overlay) {
      setConfirm(null)
      return
    }
    const blocked =
      (overlay === 'settings' && settingsDirty) || (overlay === 'notes' && notesDirty)
    if (blocked) {
      setConfirm({ next })
      return
    }
    setOverlay(next)
  }

  function discardAndGo(next: OverlayId | null) {
    setSettingsDirty(false)
    setNotesDirty(false)
    setSettingsRev((n) => n + 1)
    setNotesRev((n) => n + 1)
    setConfirm(null)
    setOverlay(next)
  }
  const [theme, setTheme] = useState<Theme>(() =>
    window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark',
  )
  const themeInUse = useRef<Record<string, string>>({})
  const [themeUnkept, setThemeUnkept] = useState('')
  const [themeUnread, setThemeUnread] = useState('')

  const reached = useTimesReached()

  useEffect(() => {
    document.documentElement.dataset.theme = theme
  }, [theme])

  useEffect(() => {
    if (reached === 0 || passwordToGive() !== null) return
    let dropped = false
    readSettings(['display.theme', 'display.chat_font', 'display.chat_size', 'display.color'])
      .then((held) => {
        if (dropped) return
        const kept = held['display.theme'] ?? ''
        if (kept === 'dark' || kept === 'light') setTheme(kept)
        setThemeUnread('')
        themeInUse.current = inEffect(held, { 'display.theme': kept === '' ? theme : kept })
        showColor(held['display.color'] ?? '')
        const chosenFont = held['display.chat_font'] ?? ''
        if (chosenFont.length > 0) {
          const known = FONTS.find((option) => option.label === chosenFont)
          document.documentElement.style.setProperty(
            '--chat-font',
            known ? known.stack : chosenFont,
          )
        }
        const size = SIZES.find((option) => option.label === held['display.chat_size'])
        if (size) {
          document.documentElement.style.setProperty('--chat-size', `${size.px}px`)
        }
      })
      .catch((err: unknown) =>
        setThemeUnread(err instanceof Error ? err.message : String(err)),
      )
    return () => {
      dropped = true
    }
  }, [reached])

  const onceTheme = useSubmitOnce()
  const toggleTheme = onceTheme(() => {
    const next: Theme = theme === 'dark' ? 'light' : 'dark'
    return writeSettings({ 'display.theme': next }, themeInUse.current)
      .then(() => {
        setThemeUnkept('')
        setTheme(next)
      })
      .catch((err: unknown) =>
        setThemeUnkept(err instanceof Error ? err.message : String(err)),
      )
  })

  useEffect(() => {
    let close: (() => void) | null = null
    let dropped = false
    let hidden = false
    let refusedRuns = 0
    let waiting: number | null = null
    let restarting = false
    let restartTries = 0
    let signedInAfresh = false
    let restartSilence: number | null = null

    const stopWaitingForTheDrop = () => {
      if (restartSilence !== null) window.clearTimeout(restartSilence)
      restartSilence = null
    }

    const hear = (message: ServerMessage) => {
      if (message.type === 'daemon.restart') {
        heardDaemonRestart(message)
        if (message.state !== 'restarting' && restarting && restartTries === 0 && !dropped && !hidden) {
          restarting = false
          stopWaitingForTheDrop()
          setConnection('connected')
          setConnectionWhy(null)
        }
        if (message.state === 'restarting' && !dropped && !hidden) {
          restarting = true
          setConnection('restarting')
          setConnectionWhy(RESTARTING_WHY)
          stopWaitingForTheDrop()
          restartSilence = window.setTimeout(() => {
            restartSilence = null
            if (dropped || hidden || !restarting || restartTries > 0) return
            restarting = false
            restartDidNotHappen()
            setConnection('connected')
            setConnectionWhy(null)
          }, RESTART_SILENCE_MS)
        }
      }
      deliver(message)
    }

    const giveUp = (why: string | null) => {
      setConnection('error')
      setConnectionWhy(why)
      const said = why ?? ''
      setRefused(
        said.includes(THE_WAY_BACK) ? said : asSentences(said, OPEN_A_PAGE_THE_DAEMON_WILL_TAKE),
      )
    }

    const again = (why: string | null, openedWith: string | null) => {
      const movesTo = restarting || restartExpected() ? restartMovesTo(window.location) : null
      if (movesTo !== null) {
        restarting = true
        setConnection('restarting')
        setConnectionWhy(`${MOVING_WHY} ${movesTo}`)
        waiting = window.setTimeout(() => window.location.assign(movesTo), MOVE_WAIT_MS)
        return
      }
      if ((restarting || restartExpected()) && restartTries < RESTART_TRIES) {
        restarting = true
        aRestartIsUnderWay()
        restartTries += 1
        setConnection('restarting')
        setConnectionWhy(RESTARTING_WHY)
        waiting = window.setTimeout(() => open(true, openedWith), RESTART_WAIT_MS)
        return
      }
      restarting = false
      refusedRuns += 1
      setConnection('error')
      setConnectionWhy(asSentences(why, TRYING_AGAIN))
      waiting = window.setTimeout(() => open(true, openedWith), waitFor(refusedRuns))
    }

    const open = (afresh: boolean, openedWith: string | null = null) => {
      if (dropped || hidden) return
      waiting = null
      const mine = ++generation.current
      let held: string | null = null
      ;(afresh ? renew(openedWith) : authorize())
        .then(() => {
          if (dropped || hidden || mine !== generation.current) return
          const passwordAsked = passwordToGive()
          if (passwordAsked !== null) {
            setLocked(passwordAsked)
            return
          }
          held = currentToken()
          close = stream({
            onOpen: () => {
              if (dropped || hidden || mine !== generation.current) return
              const reattaching = asked.current !== null && !attaching.current && attachedWith.current !== held
              if (asked.current !== null && !attaching.current && !reattaching) setAttached(true)
              refusedRuns = 0
              if (restarting || restartTries > 0 || signedInAfresh) forgetRestarts()
              restarting = false
              restartTries = 0
              signedInAfresh = false
              setConnection('connected')
              setConnectionWhy(null)
              reachedTheDaemon()
              const fed = () => {
                if (!dropped && mine === generation.current) setReattached((seen) => seen + 1)
              }
              if (reattaching && asked.current !== null) attach(asked.current).then(fed, fed)
              else fed()
            },
            onMessage: hear,
            onGone: (why, gone) => {
              if (dropped || hidden || mine !== generation.current) return
              stopWaitingForTheDrop()
              generation.current += 1
              setAttached(false)
              close = null
              if (gone === 'retry') again(why, held)
              else giveUp(why)
            },
          })
        })
        .catch((err: unknown) => {
          if (dropped || hidden || mine !== generation.current) return
          const why = err instanceof Error ? err.message : String(err)
          if (err instanceof DaemonError && !err.again && restartPlanned() && !signedInAfresh) {
            signedInAfresh = true
            restarting = true
            signInAgainAfterARestart()
            waiting = window.setTimeout(() => open(false), RESTART_WAIT_MS)
            return
          }
          if (err instanceof DaemonError && !err.again) giveUp(why)
          else again(why, held)
        })
    }

    const letGoOfTheSlot = (event?: PageTransitionEvent) => {
      hidden = true
      generation.current += 1
      if (waiting !== null) window.clearTimeout(waiting)
      waiting = null
      close?.()
      close = null
      if (!event?.persisted) void farewell()
    }

    const returnToThePage = (event: PageTransitionEvent) => {
      if (!event.persisted || dropped || !hidden) return
      hidden = false
      setConnection('connecting')
      setConnectionWhy(null)
      setAttached(false)
      open(true)
    }

    openUnlocked.current = (said) => {
      setPersonKey(said ?? takeHeld())
      setLocked(null)
      open(false)
    }
    const stopAskingThePassword = onPasswordAsked(() => {
      if (dropped || hidden) return
      generation.current += 1
      close?.()
      close = null
      setAttached(false)
      setLocked(passwordToGive())
    })

    open(false)
    window.addEventListener('pagehide', letGoOfTheSlot)
    window.addEventListener('pageshow', returnToThePage)

    return () => {
      dropped = true
      stopWaitingForTheDrop()
      generation.current += 1
      if (waiting !== null) window.clearTimeout(waiting)
      window.removeEventListener('pagehide', letGoOfTheSlot)
      window.removeEventListener('pageshow', returnToThePage)
      stopAskingThePassword()
      letGoOfTheSlot()
    }
  }, [])

  useEffect(() => {
    return watch((message: ServerMessage) => {
      if (message.type === 'reminder') {
        const held = asReminder(message)
        setReminders((current) =>
          current.some(
            (one) => one.eventId === held.eventId && one.occurrence === held.occurrence,
          )
            ? current
            : [...current, held],
        )
        return
      }
      const id = String(message.session_id ?? '')
      if (id.length === 0) return

      if (message.type === 'attached' || isTerminal(message)) {
        setAttachments((current) => noteFrame(current, message))
      }
      if (message.type === 'attached') {
        setAsks((current) => {
          if (!(id in current)) return current
          const next = { ...current }
          delete next[id]
          return next
        })
      }
      if (isTerminal(message)) {
        setAsks((current) => {
          if (!(id in current)) return current
          const next = { ...current }
          delete next[id]
          return next
        })
        if (message.type === 'closed') askWhatStillWaits()
        setSettledElsewhere((current) => {
          if (!(id in current)) return current
          const next = { ...current }
          delete next[id]
          return next
        })
        if (message.type !== 'closed') return
      }
      if (message.type === 'event') {
        const event = (message.event ?? {}) as { type?: unknown; payload?: { call_id?: unknown; turn_start?: unknown } }
        if (event.type === 'user_msg' && event.payload?.turn_start === true) {
          setSettledElsewhere((current) => {
            if (!(id in current)) return current
            const next = { ...current }
            delete next[id]
            return next
          })
        }
        if (event.type !== 'tool_result') return
        const over = String(event.payload?.call_id ?? '')
        setAsks((current) => {
          const asked = current[id]
          if (asked === undefined || toolCallOf(asked) !== over) return current
          const next = { ...current }
          delete next[id]
          return next
        })
        return
      }
      if (message.type === 'perm.request') {
        if (!hearsItsQuestions(attachmentsRef.current[id])) return
        const held: Ask = askOf(message)
        setAsks((current) => ({ ...current, [id]: held }))
        setSettledElsewhere((current) => {
          if (!(id in current)) return current
          const next = { ...current }
          delete next[id]
          return next
        })
        return
      }
      if (message.type === 'closed') {
        setAsks((current) => {
          const next = { ...current }
          delete next[id]
          return next
        })
        return
      }
      if (message.type === 'perm.resolved') {
        const answered = String(message.call_id ?? '')
        const answer = String(message.answer ?? '')
        const mine = answeringHere.current.has(answered)
        const shown = asksRef.current[id]
        if (!mine && shown?.callId === answered) {
          const word = ANSWERS.find((one) => one.id === answer)?.label ?? answer
          const source = typeof message.settled_by === 'string' && message.settled_by !== 'unknown settlement source' ? message.settled_by.trim() : ''
          const settlement = source.length > 0 ? `settled by ${source}` : 'settled; source not reported'
          setSettledElsewhere((held) => ({
            ...held,
            [id]: `${shown.tool}: ${settlement}${word.length > 0 ? ` (${word})` : ''}.`,
          }))
        }
        setAsks((current) => withoutResolved(current, id, answered))
      }
    })
  }, [])

  const scheduleChanged = useTimesChanged('schedule')
  const [noticesAsked, setNoticesAsked] = useState(0)
  const [remindersUnread, setRemindersUnread] = useState<string | null>(null)
  const [waitingUnread, setWaitingUnread] = useState<string | null>(null)

  function askWhatStillWaits() {
    reply({ type: 'waiting' })
      .then((answer) => {
        setWaitingUnread(null)
        setAsks((current) => ({ ...asksWaiting(answer), ...current }))
      })
      .catch((unread: unknown) => setWaitingUnread(unread instanceof Error ? unread.message : String(unread)))
  }
  const [activity, setActivity] = useState<Activity>('idle')
  const [locked, setLocked] = useState<PasswordToGive | null>(null)
  const openUnlocked = useRef<(personKey: string | null) => void>(() => {})
  const [personKey, setPersonKey] = useState<string | null>(null)

  const [chronicleRoute, setChronicleRoute] = useState<ChronicleRoute | null>(() =>
    typeof window !== 'undefined' && window.location ? chronicleRouteOf(window.location.hash) : null,
  )
  const [untold, setUntold] = useState<Record<string, string>>({})

  useEffect(() => {
    const heard = () => {
      const route = chronicleRouteOf(window.location.hash)
      setChronicleRoute(route)
      if (route !== null) setOverlay((open) => (open === 'chronicle' ? null : open))
    }
    window.addEventListener('hashchange', heard)
    return () => window.removeEventListener('hashchange', heard)
  }, [])

  function closeTheChronicle() {
    window.history.replaceState(null, '', window.location.pathname + window.location.search)
    setChronicleRoute(null)
  }

  useEffect(() => {
    if (reached === 0 || passwordToGive() !== null) return
    let dropped = false
    reply({ type: 'waiting' })
      .then((answer) => {
        if (dropped) return
        setWaitingUnread(null)
        setAsks((current) => ({ ...asksWaiting(answer), ...current }))
      })
      .catch((unread: unknown) => {
        if (!dropped) setWaitingUnread(unread instanceof Error ? unread.message : String(unread))
      })
    return () => {
      dropped = true
    }
  }, [reached])
  const refusedFor = useRef<string | null>(null)

  useEffect(() => {
    if (reached === 0 || passwordToGive() !== null) return
    let dropped = false
    store('schedule', 'notices')
      .then((data) => {
        const rows = (data as { reminders?: unknown }).reminders
        if (dropped || !Array.isArray(rows)) return
        setRemindersUnread(null)
        const open = rows.map(asReminder)
        setReminders(open)
        if (!open.some((one) => one.eventId + ':' + one.occurrence === refusedFor.current)) {
          refusedFor.current = null
          setReminderRefused(null)
        }
      })
      .catch((err: unknown) => {
        if (dropped) return
        setRemindersUnread(
          asSentences('Reminders could not be read: ' + (err instanceof Error ? err.message : String(err))),
        )
      })
    return () => {
      dropped = true
    }
  }, [reached, scheduleChanged, noticesAsked])

  function answerReminder(held: Reminder, action: Answer) {
    setReminderRefused(null)
    return store('schedule', action, {
      event_id: held.eventId,
      occurrence: held.occurrence,
    })
      .then(() => {
        setReminders((current) =>
          current.filter(
            (one) => one.eventId !== held.eventId || one.occurrence !== held.occurrence,
          ),
        )
      })
      .catch((err: unknown) => {
        refusedFor.current = held.eventId + ':' + held.occurrence
        setReminderRefused(err instanceof Error ? err.message : String(err))
        setNoticesAsked((asked) => asked + 1)
      })
  }

  function openEnded(id: string) {
    const leaving = session !== null && session !== id && attachmentsRef.current[session]?.closed === null ? session : null
    asked.current = id
    attaching.current = false
    setAttached(false)
    if (leaving !== null) void ok({ type: 'detach', session_id: leaving }).catch(() => undefined)
    setSession(id)
    setAttachFailed(ENDED)
  }

  function attach(id: string) {
    const held = attachmentsRef.current[id]
    if (asked.current === id && attaching.current) {
      return Promise.resolve()
    }
    if (attached && asked.current === id && session === id && held !== undefined && held.closed === null) {
      return Promise.resolve()
    }
    const leaving = session !== null && session !== id && attachmentsRef.current[session]?.closed === null ? session : null
    asked.current = id
    const mine = generation.current
    attaching.current = true
    setAttached(false)
    setAttachFailed(OPENING_A_SESSION)
    const released = leaving === null ? Promise.resolve() : ok({ type: 'detach', session_id: leaving }).catch(() => undefined)
    const opened = released.then(() => ok({ type: 'session.attach', session_id: id, view: 'events' }))
    opened
      .then(() => {
        attaching.current = false
        if (asked.current !== id) return
        attachedWith.current = currentToken()
        setSession(id)
        setAttached(true)
        setAttachFailed(null)
      })
      .catch((err: unknown) => {
        attaching.current = false
        if (asked.current !== id || mine !== generation.current) return
        setSession(id)
        setAttached(false)
        setAttachFailed(err instanceof Error ? err.message : String(err))
      })
    return opened
  }

  function blankChat() {
    const leaving = session !== null && attachmentsRef.current[session]?.closed === null ? session : null
    const opening = attaching.current && asked.current !== null && asked.current !== leaving ? asked.current : null
    asked.current = null
    attaching.current = false
    for (const id of [leaving, opening]) if (id !== null) void ok({ type: 'detach', session_id: id }).catch(() => undefined)
    setSession(null)
    setAttached(false)
    setAttachFailed(null)
  }

  function startWith(task: string, files: File[] = []): Promise<string | null> {
    if (attaching.current) return Promise.resolve(OPENING_A_SESSION)
    if (files.length > 0) return startWithTheFiles(task, files)
    return start('', task).then(
      () => null,
      (err: unknown) => (err instanceof Error ? err.message : String(err)),
    )
  }

  function startWithTheFiles(task: string, files: File[]): Promise<string | null> {
    return start('')
      .then(({ id, opened }) => withTheFiles(id, opened, task, files))
      .then(
        () => null,
        (err: unknown) => (err instanceof Error ? err.message : String(err)),
      )
  }

  function withTheFiles(id: string, opened: Promise<void>, task: string, files: File[]): Promise<void> {
    const kept: string[] = []
    const stillShown = () => {
      if (asked.current !== id) throw new Error(`another session was opened before the message reached ${id}.`)
    }
    return opened
      .then(() =>
        files.reduce<Promise<void>>(
          (before, file) =>
            before.then(() => {
              stillShown()
              return keepAFile(id, file).then((path) => {
                if (path.length === 0) throw new Error(`${file.name} was kept, but the daemon did not say where.`)
                kept.push(path)
              })
            }),
          Promise.resolve(),
        ),
      )
      .then(() => {
        stillShown()
        return sendTheFirst(id, [task, ...kept].filter((part) => part.length > 0).join(' '))
      })
      .catch((err: unknown) => {
        const why = err instanceof Error ? err.message : String(err)
        setUntold((current) => ({ ...current, [id]: startedWithoutItsMessage(why, kept, task) }))
      })
  }

  function sendTheFirst(id: string, text: string): Promise<void> {
    return call({ type: 'input', session_id: id, text, input_id: newInputId() }).then((answered) => {
      const refused = answered.find((one) => one.type === 'error')
      if (refused) throw new Error(String(refused.message ?? ''))
    })
  }

  function start(directory: string, task = ''): Promise<{ id: string; opened: Promise<void> }> {
    setAttachFailed(null)
    return reply({
      type: 'session.start',
      project_path: directory,
      model,
      detach: true,
      ...(task.length > 0 ? { task } : {}),
    }).then((data) => {
      const held = data as { session_id?: unknown; queued_behind?: unknown; admission_notice?: unknown }
      const id = String(held.session_id ?? '')
      if (id.length === 0) throw new Error(NO_SESSION_NAMED)
      if (typeof held.queued_behind === 'number') {
        const ahead = held.queued_behind
        setQueuedBehind((current) => ({ ...current, [id]: ahead }))
      }
      if (typeof held.admission_notice === 'string') setAdmissionNotices((current) => ({ ...current, [id]: held.admission_notice as string }))
      newSessionStarted(id)
      return { id, opened: attach(id) }
    })
  }

  const attachment = session === null ? null : (attachments[session] ?? null)
  const drivable = session !== null && canDrive(attached, attachment)
  const notDrivable = attachFailed ?? whyNot(attached, attachment)

  if (locked !== null) {
    return (
      <div className="app app--refused">
        <main className="refused">
          <h1 className="refused__head">Resolute</h1>
          <UserPassword standing={locked} onUnlocked={(said) => openUnlocked.current(said)} />
        </main>
      </div>
    )
  }

  if (refused !== null) {
    const standing = signInStanding()
    return (
      <div className="app app--refused">
        <main className="refused">
          <h1 className="refused__head">Resolute</h1>
          <SignInHelp standing={standing} origin={window.location.origin} />
          <PairThisDevice />
          {standing === 'no-link' ? null : <p className="refused__body">{withCodeSpans(refused)}</p>}
        </main>
      </div>
    )
  }

  if (reached === 0 || passwordToGive() !== null) {
    return (
      <div className="app app--refused">
        <main className="refused" role="status">Connecting to Resolute.</main>
      </div>
    )
  }

  return (
    <PageLevelScope>
    <div className="app">
      <Rail
        theme={theme}
        onToggleTheme={toggleTheme}
        themeUnkept={themeUnkept}
        themeUnread={themeUnread}
        onRailInteract={() => goTo(null)}
        onOpenSettings={() => goTo('settings')}
        onNewSession={() => {
          carryToTheNewSession()
          setSessionKey((n) => n + 1)
          blankChat()
        }}
        connection={connection}
        connectionWhy={connectionWhy}
        activity={session === null ? 'idle' : activity}
        session={session}
        onAttach={(id, ended) => (ended ? openEnded(id) : attach(id))}
        attachFailed={attachFailed}
        onOpenChronicle={() => {
          if (chronicleRoute !== null) closeTheChronicle()
          setChronicleFor(session)
          goTo('chronicle')
        }}
        onViewLog={(id) => {
          if (chronicleRoute !== null) closeTheChronicle()
          setChronicleFor(id)
          goTo('chronicle')
        }}
        onRemoved={(id) => {
          if (id === session) {
            asked.current = null
            attaching.current = false
            setSession(null)
            setAttached(false)
            setAttachFailed(null)
          }
          if (id === chronicleFor) setChronicleFor(null)
        }}
        chronicleOpen={overlay === 'chronicle' || chronicleRoute !== null}
        onOpenPlugins={() => goTo('plugins')}
        pluginsOpen={overlay === 'plugins'}
        onOpenSkills={() => goTo('skills')}
        skillsOpen={overlay === 'skills'}
        onOpenCanaries={() => goTo('canaries')}
        canariesOpen={overlay === 'canaries'}
        onOpenProjects={() => goTo('projects')}
        projectsOpen={overlay === 'projects'}
        waiting={Object.keys(asks)}
      />

      <div className="stage">
        <ElsewhereAsks
          asking={askedElsewhere(asks, session)}
          onScreen={session}
          unread={waitingUnread}
          onAnswering={(callId, sending) => {
            if (sending) answeringHere.current.add(callId)
            else answeringHere.current.delete(callId)
          }}
          onOpenSession={attach}
        />
        <Canvas
          key={sessionKey}
          connection={connection}
          session={session}
          drivable={drivable}
          refused={notDrivable}
          attachedState={attachment?.state ?? null}
          reattached={reattached}
          model={model}
          onChooseModel={setModel}
          onStartWith={startWith}
          injection={injection}
          ask={session === null ? null : (asks[session] ?? null)}
          childrenAsking={askedElsewhere(asks, session)}
          onOpenSession={attach}
          settledElsewhere={session === null ? null : (settledElsewhere[session] ?? null)}
          admissionNotice={session === null ? null : (admissionNotices[session] ?? null)}
          untold={session === null ? null : (untold[session] ?? null)}
          queuedBehind={session === null ? null : (queuedBehind[session] ?? null)}
          onAnswering={(callId, sending) => {
            if (sending) answeringHere.current.add(callId)
            else answeringHere.current.delete(callId)
          }}
          onAnswered={(id, callId) => setAsks((current) => withoutResolved(current, id, callId))}
          onOpenOverlay={(id) => goTo(id)}
          onActivity={setActivity}
        />

        {overlay === 'settings' ? (
          <Overlay title="Settings" onClose={() => goTo(null)}>
            <SettingsPanel
              key={settingsRev}
              onDirty={markSettingsDirty}
              onSave={() => setSettingsDirty(false)}
              onCancel={() => {
                setSettingsDirty(false)
                setSettingsRev((n) => n + 1)
              }}
            />
          </Overlay>
        ) : null}

        {overlay === 'library' ? (
          <Overlay title="Prompt Library" onClose={() => goTo(null)}>
            <Library
              onUse={(text) => {
                setInjection((prev) => ({ text, seq: (prev?.seq ?? 0) + 1 }))
                setOverlay(null)
              }}
            />
          </Overlay>
        ) : null}

        {overlay === 'notes' ? (
          <Overlay title="Notes" onClose={() => goTo(null)}>
            <Notes
              key={notesRev}
              onDirty={setNotesDirty}
              onCloseOverlay={() => goTo(null)}
            />
          </Overlay>
        ) : null}

        {overlay === 'automations' ? (
          <Overlay title="Automations" onClose={() => goTo(null)}>
            <Automations
              onOpenSession={(id, ended) => {
                goTo(null)
                return ended ? openEnded(id) : attach(id)
              }}
            />
          </Overlay>
        ) : null}

        {overlay === 'schedule' ? (
          <Overlay title="Schedule" onClose={() => goTo(null)}>
            <Schedule />
          </Overlay>
        ) : null}

        {chronicleRoute !== null ? (
          <ChroniclePage key={chronicleRoute.session + '/' + String(chronicleRoute.seq)} session={chronicleRoute.session} seq={chronicleRoute.seq} onClose={closeTheChronicle} />
        ) : null}

        {overlay === 'chronicle' && chronicleFor !== null ? (
          <ChroniclePage key={chronicleFor} session={chronicleFor} seq={null} onClose={() => goTo(null)} />
        ) : overlay === 'chronicle' ? (
          <NoSessionChosen onClose={() => goTo(null)} />
        ) : null}

        {overlay === 'canaries' ? (
          <Overlay title="Canaries" onClose={() => goTo(null)}>
            <Canaries watching={attached ? session : null} onWatch={attach} />
          </Overlay>
        ) : null}

        {overlay === 'plugins' ? (
          <Overlay title="Plugins" onClose={() => goTo(null)}>
            <Plugins />
          </Overlay>
        ) : null}

        {overlay === 'skills' ? (
          <Overlay title="Skills" onClose={() => goTo(null)}>
            <Skills />
          </Overlay>
        ) : null}

        {overlay === 'projects' ? (
          <Overlay title="Projects" onClose={() => goTo(null)}>
            <Projects
              onOpenSession={(id, ended) => {
                goTo(null)
                return ended ? openEnded(id) : attach(id)
              }}
              onNewSession={(path) => {
                carryToTheNewSession()
                setSessionKey((n) => n + 1)
                return start(path).then(() => goTo(null))
              }}
            />
          </Overlay>
        ) : null}

        <DaemonDidNotRead />

        <NewNetworkAlert />

        <CanaryAlertsWaiting open={overlay === 'canaries'} onOpen={() => goTo('canaries')} />

        <UpdateAlert />
        <div className="daemonNotices">
          {personKey !== null ? (
            <div className="newNetwork__row personKeySaid" role="status">
              <p className="prov__note">{personKey}</p>
              <button type="button" className="btn" onClick={() => setPersonKey(null)}>
                Dismiss
              </button>
            </div>
          ) : null}
          <BackupNoticeBanner />
          <DaemonNoticeBanner />
          <HeldOutBanner />
        </div>

        {remindersUnread !== null ? (
          <p className="hint remindersUnread" role="alert">
            {remindersUnread}
          </p>
        ) : null}

        {reminders.length > 0 ? (
          <ReminderAsk
            reminder={reminders[0]}
            waiting={reminders.length - 1}
            refused={reminderRefused}
            onConfirm={() => answerReminder(reminders[0], 'confirm')}
            onIgnore={() => answerReminder(reminders[0], 'ignore')}
            onSnooze={() => answerReminder(reminders[0], 'snooze')}
          />
        ) : null}

        {confirm ? (
          <Confirm
            body={leavingWithoutSaving(overlay === 'notes' ? 'this note' : 'Settings')}
            onConfirm={() => discardAndGo(confirm.next)}
            onKeep={() => setConfirm(null)}
          />
        ) : null}
      </div>
    </div>
    </PageLevelScope>
  )
}

export const NO_SESSION_NAMED = 'The daemon answered without naming a session it started, so no session was opened. Start one again, and if this repeats the daemon log says why.'

export default function App() {
  return <PageApp />
}
