import { PageActionButton } from './PageActions'
import type { PageLevel } from './pageLevel'
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react'
import { useTimesChangedElsewhere } from '../changes'
import SettingsBackups from './SettingsBackups'
import SettingsUpdates from './SettingsUpdates'
import SettingsGeneral from './SettingsGeneral'
import SettingsLimits from './SettingsLimits'
import SettingsDevices from './SettingsDevices'
import SmartHomeDevices from './SmartHomeDevices'
import SettingsUserPassword from './SettingsUserPassword'
import SettingsIdentity from './SettingsIdentity'
import SettingsAgents from './SettingsAgents'
import SettingsMcp from './SettingsMcp'
import SettingsProviders from './SettingsProviders'
import SettingsConfigurations from './SettingsConfigurations'
import { SettingsDraft } from './SettingsDraft'
import type { Draft } from './SettingsDraft'
import { useSubmitOnce } from '../submitOnce'
import { PageCard, PageFrame } from './PageFrame'
import { onRestartWaits, restartNow } from './SettingsFields'

const SAVABLE = new Set(['General', 'Providers', 'Configurations'])

const SECTION_SAYS: Record<string, string> = {
  General: 'How this installation looks, who you are to it, and the limits every session keeps.',
  Devices: 'The browsers, phones and smart-home devices that reach this installation, and the user password.',
  Backups: 'Where this installation is backed up, how often, and the last backup that worked.',
  MCP: 'Tool servers this installation connects to, and the door other programs use to reach it.',
  Providers: 'Where models come from: each provider, its address and its key.',
  Configurations: 'The settings files in force, layer by layer.',
  Updates: 'The version running and whether a newer one is waiting.',
  Agents: 'Your agent, which owns this install, and which agents read your shared memory.',
}

const GROUPS: { label: string; items: string[] }[] = [
  {
    label: 'Settings',
    items: ['General', 'Devices', 'Agents', 'Backups', 'MCP', 'Providers', 'Configurations', 'Updates'],
  },
]

let sectionShown = 'General'

export const UNSAVED_BEFORE_A_RESTART = 'Save them now: edits not saved are lost when the daemon restarts.'

function UnsavedBeforeARestart() {
  const restart = useSyncExternalStore(onRestartWaits, restartNow)
  const coming = restart !== null && (restart.state === 'scheduled' || (restart.state === 'waiting' && restart.failed !== true))
  return coming ? (
    <span className="settings__state settings__state--restart" role="status">
      {UNSAVED_BEFORE_A_RESTART}
    </span>
  ) : null
}

export default function SettingsPanel({
  onDirty,
  onSave,
  onCancel,
}: {
  onDirty: () => void
  onSave: () => void
  onCancel: () => void
}) {
  const [active, setActive] = useState(sectionShown)
  const show = (section: string) => {
    sectionShown = section
    setActive(section)
  }
  const onceCommit = useSubmitOnce()
  const [failed, setFailed] = useState<string | null>(null)
  const [saving, setSaving] = useState(false)
  const [activeWrites, setActiveWrites] = useState(0)
  const [saved, setSaved] = useState(false)
  const [revision, setRevision] = useState(0)
  const savers = useRef(new Map<() => Promise<void>, { pending: () => boolean; needed: () => PageLevel }>())
  const markDirty = useCallback(() => setRevision((value) => value + 1), [])
  const pending = [...savers.current.values()].some((entry) => entry.pending())
  const needed: PageLevel = [...savers.current.values()].some(entry => entry.pending() && entry.needed() === 'admin') ? 'admin' : 'write'

  useEffect(() => {
    if (pending || saving || activeWrites > 0) onDirty()
    else onSave()
  }, [pending, saving, activeWrites, revision, onDirty, onSave])

  const changed = useTimesChangedElsewhere('settings')
  const [readAgain, setReadAgain] = useState(0)
  const [stale, setStale] = useState(false)
  const busy = useRef({ pending, writing: false })
  busy.current = { pending, writing: saving || activeWrites > 0 }

  useEffect(() => {
    if (changed === 0 || busy.current.writing) return
    if (busy.current.pending) {
      setStale(true)
      return
    }
    setStale(false)
    setReadAgain((seen) => seen + 1)
  }, [changed])

  const register = useCallback((save: () => Promise<void>, pending: () => boolean, needed: () => PageLevel = () => 'admin') => {
    savers.current.set(save, { pending, needed })
    markDirty()
    return () => {
      savers.current.delete(save)
      markDirty()
    }
  }, [markDirty])

  const working = useCallback(async (action: () => Promise<void>) => {
    setActiveWrites((value) => value + 1)
    setFailed(null)
    setSaved(false)
    try {
      await action()
      setSaved(true)
    } catch (error) {
      setFailed(error instanceof Error ? error.message : String(error))
      throw error
    } finally {
      setActiveWrites((value) => value - 1)
      markDirty()
    }
  }, [markDirty])
  const draft: Draft = useMemo(() => ({ markDirty, register, working }), [markDirty, register, working])

  function commit() {
    setSaving(true)
    setFailed(null)
    setSaved(false)
    return Promise.allSettled([...savers.current].filter(([, entry]) => entry.pending()).map(([save]) => save()))
      .then((answers) => {
        const refused = answers
          .filter((answer) => answer.status === 'rejected')
          .map((answer) => {
            const why = (answer as PromiseRejectedResult).reason
            return why instanceof Error ? why.message : String(why)
          })
        if (refused.length === 0) {
          setStale(false)
          setSaved(answers.length > 0)
          markDirty()
          return
        }
        setFailed(refused.join(' '))
      })
      .finally(() => { setSaving(false); markDirty() })
  }

  return (
    <SettingsDraft.Provider value={draft}>
    <div className="settings">
      <nav className="settings__nav" aria-label="Settings sections">
        {GROUPS.map((group) => (
          <div key={group.label} className="settings__group">
            {GROUPS.length > 1 ? <h3 className="settings__groupLabel">{group.label}</h3> : null}
            {group.items.map((item) => (
              <button
                key={item}
                type="button"
                className={item === active ? 'settings__item settings__item--on' : 'settings__item'}
                aria-current={item === active ? 'true' : undefined}
                onClick={() => show(item)}
              >
                {item}
              </button>
            ))}
          </div>
        ))}
      </nav>

      <div className="settings__main">
      <PageFrame
        label="Settings at a glance"
        stripe={false}
        heading={active}
        line={SECTION_SAYS[active]}
      />
      <PageCard title={active}>
      <div className="settings__panel">
        <div className={active === 'General' ? 'settings__tab' : 'settings__tab--off'}>
          <SettingsGeneral key={readAgain} />
          <SettingsIdentity key={`identity-${readAgain}`} />
          <SettingsLimits key={`limits-${readAgain}`} />
        </div>
        <div className={active === 'Backups' ? 'settings__tab' : 'settings__tab--off'}><SettingsBackups key={readAgain} /></div>
        <div className={active === 'Providers' ? 'settings__tab' : 'settings__tab--off'}>
          <SettingsProviders key={readAgain} />
        </div>
        <div
          className={active === 'Configurations' ? 'settings__tab' : 'settings__tab--off'}
        >
          <SettingsConfigurations key={readAgain} />
        </div>

        {active === 'Updates' ? <SettingsUpdates /> : null}
        {active === 'Devices' ? <SmartHomeDevices /> : null}
        {active === 'Devices' ? <SettingsDevices /> : null}
        {active === 'Devices' ? <SettingsUserPassword /> : null}
        {active === 'MCP' ? <SettingsMcp /> : null}
        {active === 'Agents' ? <SettingsAgents /> : null}
      </div>
      </PageCard>

      {SAVABLE.has(active) ? (
      <div className="settings__foot">
        <div className="settings__actions">
          <PageActionButton needed={needed}
            type="button"
            className="btn btn--save"
            disabled={!pending || saving || activeWrites > 0}
            onClick={onceCommit(commit)}
          >
            Save
          </PageActionButton>
          <button
            type="button"
            className="btn btn--cancel"
            disabled={!pending || saving || activeWrites > 0}
            onClick={onCancel}
          >
            Cancel
          </button>
        </div>
        {stale ? (
          <p className="hint" role="status">
            Changed elsewhere while editing. Cancel reloads. Save stops at conflicts; Save again overwrites.
          </p>
        ) : null}
        <span className="settings__state" role="status">
          {saving || activeWrites > 0 ? 'Saving changes…' : failed ?? (pending ? 'Unsaved changes' : saved ? 'Changes saved' : 'No changes')}
        </span>
        {pending && !saving && activeWrites === 0 ? <UnsavedBeforeARestart /> : null}
      </div>
      ) : null}
      </div>
    </div>
    </SettingsDraft.Provider>
  )
}
