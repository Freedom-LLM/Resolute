import { modelIdProblem } from './modelId'
import { withCodeSpans } from './Markdown'
import { PageActionButton, PageActionForm, PageActionInput, PageActionScope } from './PageActions'
import { useCallback, useEffect, useId, useRef, useState } from 'react'
import { useTimesReached } from '../reachable'
import { useDraft } from './SettingsDraft'
import { CouldNotRead } from './CouldNotRead'
import { Reading } from './Reading'
import RestartNotice from './RestartNotice'
import { hasChanges, hasSecretChanges, readSettings, writeSettings, writeSecrets, type Held } from './SettingsFields'
import { reply } from '../daemon'
import { listIn } from '../answered'
import { useSubmitOnce } from '../submitOnce'
import AdminRequired from './AdminRequired'
import SettingsModels from './SettingsModels'

export type Provider = {
  key: string
  label: string
  baseUrl: string
  needsKey: boolean
  local: boolean
  own: boolean
}

export const OWN_PROVIDER_KEY = 'custom'

export const CONFIGURE_YOUR_OWN = 'Configure your own provider'

type Verify = 'idle' | 'processing' | 'accepted' | 'rejected'

const FIELD_STATE: Record<Verify, string> = {
  idle: 'field--idle',
  processing: 'field--processing',
  accepted: 'field--accepted',
  rejected: 'field--rejected',
}

const STATE_WORD: Record<Verify, string> = {
  idle: 'Not checked',
  processing: 'Checking',
  accepted: 'Reachable',
  rejected: 'Unreachable',
}

const STATE_DOT: Record<Verify, string> = {
  idle: 'dot',
  processing: 'dot dot--running',
  accepted: 'dot dot--ok',
  rejected: 'dot dot--failed',
}

type SavedProvider = { chosen?: unknown }

function ServedModels({ saved }: { saved: SavedProvider | null }) {
  const reached = useTimesReached()
  const [said, setSaid] = useState('')
  const [busy, setBusy] = useState(false)
  const [models, setModels] = useState<{ id?: unknown; name?: unknown }[]>([])
  const [catalogSaid, setCatalogSaid] = useState('')
  const once = useSubmitOnce()
  const [typed, setTyped] = useState('')
  const addId = useId()
  useEffect(() => {
    setModels([])
    setCatalogSaid('')
    if (saved === null) return
    let dropped = false
    reply({ type: 'model.catalog', provider: String(saved.chosen ?? '') })
      .then((data) => {
        if (!dropped) setModels(listIn(data, 'models', 'served models') as { id?: unknown; name?: unknown }[])
      })
      .catch((err: unknown) => {
        if (!dropped) setCatalogSaid((err instanceof Error ? err.message : String(err)) + '; now add a model on Models.')
      })
    return () => { dropped = true }
  }, [saved, reached])
  if (saved === null) return null
  const listed = models.filter((model) => typeof model.id === 'string' && model.id.length > 0)
  const add = (id: string) => {
    const problem = modelIdProblem(String(saved.chosen ?? ''), id)
    if (problem !== null) { setSaid(problem); return Promise.resolve() }
    setBusy(true)
    return reply({ type: 'model.add', provider: String(saved.chosen ?? ''), id })
      .then(() => setSaid(id + ' added. Choose it on Models or in the model picker.'))
      .catch((err: unknown) => setSaid(err instanceof Error ? err.message : String(err)))
      .finally(() => setBusy(false))
  }
  return <div>
    <p className="prov__note">{catalogSaid || 'Connection saved; now add a model on Models, or add a served model below.'}</p>
    <PageActionForm needed="admin" aria-label="Add model by id for saved provider" onSubmit={event => {
      event.preventDefault()
      once(() => add(typed))()
    }}>
      <label htmlFor={addId}>Model id for {String(saved.chosen ?? '')}</label>
      <PageActionInput id={addId} value={typed} disabled={busy} placeholder="Model id" onChange={event => setTyped(event.target.value)} />
      <PageActionButton type="submit" disabled={busy}>Add by id</PageActionButton>
    </PageActionForm>
    <ul className="provModels">{listed.slice(0, 50).map((model) => {
      const id = String(model.id)
      return <li className="provModels__row" key={id}>
        <span className="provModels__name">{String(model.name ?? id)}</span>
        <PageActionButton type="button" className="btn" disabled={busy} onClick={once(() => add(id))}>Add {id}</PageActionButton>
      </li>
    })}</ul>
    {listed.length > 50 ? <p className="prov__note">{listed.length - 50} more: add one by id on Models</p> : null}
    {said ? <p className="prov__note" role="status">{withCodeSpans(said)}</p> : null}
  </div>
}

function ProviderRow({
  provider,
  chosen,
}: {
  provider: Provider
  chosen: boolean
}) {
  const nameId = useId()
  const baseId = useId()
  const keyId = useId()
  const { markDirty, register, working } = useDraft()

  const [base, setBase] = useState('')
  const onceSave = useSubmitOnce()
  const onceCheck = useSubmitOnce()
  const [secret, setSecret] = useState('')
  const [state, setState] = useState<Verify>('idle')
  const [storing, setStoring] = useState(false)
  const [said, setSaid] = useState('')
  const [loaded, setLoaded] = useState(false)
  const [couldNotRead, setCouldNotRead] = useState('')
  const [saved, setSaved] = useState<SavedProvider | null>(null)
  const asRead = useRef<Held>({})
  const secrets = useRef<Held>({})
  const baseKey = `providers.${provider.key}.base_url`
  const secretKey = `providers.${provider.key}.api_key`
  const reached = useTimesReached()

  useEffect(() => {
    let dropped = false
    readSettings([baseKey]).then((held) => {
      if (dropped) return
      asRead.current = held
      setBase(held[baseKey] ?? '')
      setLoaded(true)
      setCouldNotRead('')
    }).catch((err: unknown) => {
      if (!dropped) setCouldNotRead(err instanceof Error ? err.message : String(err))
    })
    return () => { dropped = true }
  }, [baseKey, reached])

  const busy = state === 'processing' || storing
  const shade = state === 'idle' && secret.length === 0 ? '' : FIELD_STATE[state]

  function ask(what: 'provider.reach' | 'provider.save') {
    void (what === 'provider.save' ? working(() => send(what)) : send(what)).catch(() => undefined)
  }

  function send(what: 'provider.reach' | 'provider.save') {
    if (!loaded || couldNotRead) return Promise.resolve()
    const reaching = what === 'provider.reach'
    if (reaching) {
      setState('processing')
    } else {
      setStoring(true)
    }
    setSaid('')
    return reply({
      type: what,
      provider: provider.key,
      base_url: base,
      api_key: secret,
    })
      .then((data) => {
        const held = data as {
          endpoint?: unknown
          models?: unknown
          key_stored?: unknown
          secrets_file?: unknown
        }
        if (reaching) {
          setState('accepted')
          setSaid(
            String(held.models ?? 0) + ' model(s) offered' +
              (typeof held.endpoint === 'string' && held.endpoint.length > 0 ? ' at ' + held.endpoint : ''),
          )
          return
        }
        setStoring(false)
        setSaved(data as SavedProvider)
        const storedBase = String(held.endpoint ?? base)
        asRead.current[baseKey] = storedBase
        setBase(storedBase)
        secrets.current[secretKey] = secret
        markDirty()
        setSaid(
          held.key_stored === true
            ? provider.label + ' connection saved. Key saved to ' + String(held.secrets_file ?? '') + '.'
            : provider.label + ' connection saved.',
        )
      })
      .catch((err: unknown) => {
        if (reaching) {
          setState('rejected')
        } else {
          setStoring(false)
        }
        setSaid(err instanceof Error ? err.message : String(err))
        throw err
      })
  }

  const save = useCallback(async () => {
    if (!loaded || couldNotRead) return
    await writeSettings({ [baseKey]: base }, asRead.current)
    await writeSecrets({ [secretKey]: secret }, secrets.current)
    markDirty()
  }, [loaded, couldNotRead, baseKey, secretKey, base, secret, markDirty])

  const pending = useCallback(() =>
    hasChanges({ [baseKey]: base }, asRead.current) ||
    hasSecretChanges({ [secretKey]: secret }, secrets.current),
    [baseKey, secretKey, base, secret])

  useEffect(() => {
    if (!loaded || couldNotRead) return
    return register(save, pending)
  }, [register, save, pending, loaded, couldNotRead])

  return (
    <PageActionScope needed="admin"><div className={chosen ? 'prov prov--on' : 'prov'}>
      <div className="prov__head">
        <span className="prov__name" id={nameId}>
          {provider.label}
        </span>
        {provider.own ? <span className="prov__state">yours</span> : null}
        <span className={STATE_DOT[state]} aria-hidden />
        <span className="prov__state">{STATE_WORD[state]}</span>
        {chosen ? <span className="prov__state">in use</span> : null}
      </div>

      <div className="prov__body">
        <CouldNotRead why={couldNotRead} />
        {!loaded && couldNotRead.length === 0 ? <Reading what="this provider's endpoint" /> : null}
        <div className="prov__line">
          <label className="verify__label" htmlFor={baseId}>
            Endpoint
          </label>
          <PageActionInput
            id={baseId}
            type="text"
            className="field field--wide"
            spellCheck={false}
            autoComplete="off"
            placeholder={provider.baseUrl}
            readOnly={!loaded || !!couldNotRead || busy}
            value={base}
            onChange={(event) => {
              setBase(event.target.value)
              setState('idle')
              markDirty()
            }}
          />
        </div>
        <RestartNotice setting={baseKey} />

        <div className="prov__line">
          {provider.needsKey ? (
            <label className="verify__label" htmlFor={keyId}>
              API key
            </label>
          ) : (
            <span className="prov__note">No key needed</span>
          )}
          <div className="prov__verify">
            {provider.needsKey ? (
              <PageActionInput
                id={keyId}
                type="password"
                className={`field field--wide ${shade}`.trimEnd()}
                spellCheck={false}
                autoComplete="new-password"
                placeholder="Paste key here"
                value={secret}
                readOnly={!loaded || !!couldNotRead || busy}
                onChange={(event) => {
                  setSecret(event.target.value)
                  setState('idle')
                  markDirty()
                }}
              />
            ) : null}
            <PageActionButton
              needed="write"
              type="button"
              className="btn"
              disabled={!loaded || !!couldNotRead || busy}
              onClick={onceCheck(() => ask('provider.reach'))}
            >
              Check
            </PageActionButton>
            <PageActionButton
              type="button"
              className="btn btn--save"
              disabled={!loaded || !!couldNotRead || busy}
              onClick={onceSave(() => ask('provider.save'))}
            >
              Save connection
            </PageActionButton>
          </div>
        </div>

        {said.length > 0 ? <p className="prov__note">{said}</p> : null}
        <ServedModels saved={saved} />
      </div>
    </div></PageActionScope>
  )
}

function YourOwnProvider({ onAdded }: { onAdded: () => void }) {
  const nameId = useId()
  const baseId = useId()
  const keyId = useId()
  const [open, setOpen] = useState(false)
  const [name, setName] = useState('')
  const [base, setBase] = useState('')
  const [secret, setSecret] = useState('')
  const [busy, setBusy] = useState(false)
  const [said, setSaid] = useState('')
  const [saved, setSaved] = useState<SavedProvider | null>(null)
  const once = useSubmitOnce()

  function add() {
    setBusy(true)
    setSaid('')
    return reply({ type: 'provider.save', provider: name, base_url: base, api_key: secret, create: true })
      .then((data) => {
        setBusy(false)
        setSaid(name.trim() + ' connection saved.')
        setSaved(data as SavedProvider)
        setName('')
        setBase('')
        setSecret('')
        onAdded()
      })
      .catch((err: unknown) => {
        setBusy(false)
        setSaid(err instanceof Error ? err.message : String(err))
      })
  }

  if (!open) {
    return (
      <PageActionScope needed="admin"><div className="prov">
        <button type="button" className="btn btn--link" onClick={() => setOpen(true)}>
          {CONFIGURE_YOUR_OWN}
        </button>
        {said.length > 0 ? <p className="prov__note">{said}</p> : null}
        <ServedModels saved={saved} />
      </div></PageActionScope>
    )
  }

  return (
    <PageActionScope needed="admin"><div className="prov prov--on">
      <div className="prov__head">
        <span className="prov__name">Your own provider</span>
      </div>
      <div className="prov__body">
        <p className="prov__note">OpenAI-compatible API</p>
        <div className="prov__line">
          <label className="verify__label" htmlFor={nameId}>
            Name
          </label>
          <PageActionInput
            id={nameId}
            type="text"
            className="field field--wide"
            spellCheck={false}
            autoComplete="off"
            value={name}
            readOnly={busy}
            onChange={(event) => setName(event.target.value)}
          />
        </div>
        <div className="prov__line">
          <label className="verify__label" htmlFor={baseId}>
            Endpoint
          </label>
          <PageActionInput
            id={baseId}
            type="text"
            className="field field--wide"
            spellCheck={false}
            autoComplete="off"
            placeholder="Base URL"
            value={base}
            readOnly={busy}
            onChange={(event) => setBase(event.target.value)}
          />
        </div>
        <div className="prov__line">
          <label className="verify__label" htmlFor={keyId}>
            API key
          </label>
          <div className="prov__verify">
            <PageActionInput
              id={keyId}
              type="password"
              className="field field--wide"
              spellCheck={false}
              autoComplete="new-password"
              placeholder="Optional"
              value={secret}
              readOnly={busy}
              onChange={(event) => setSecret(event.target.value)}
            />
            <PageActionButton
              type="button"
              className="btn btn--save"
              disabled={busy || name.trim().length === 0 || base.trim().length === 0}
              onClick={once(() => add())}
            >
              Save connection
            </PageActionButton>
            <button type="button" className="btn" disabled={busy} onClick={() => setOpen(false)}>
              Cancel
            </button>
          </div>
        </div>
        {said.length > 0 ? <p className="prov__note">{said}</p> : null}
        <ServedModels saved={saved} />
      </div>
    </div></PageActionScope>
  )
}

export default function SettingsProviders() {
  const reached = useTimesReached()
  const [read, setProviders] = useState<Provider[] | null>(null)
  const providers = read ?? []
  const [chosen, setChosen] = useState('')
  const [failed, setFailed] = useState<string | null>(null)

  const reload = useCallback(async () => {
    const data = (await reply({ type: 'providers' })) as {
      providers?: unknown
      chosen?: unknown
    }
    const rows = listIn(data, 'providers', 'providers')
    setProviders(
      rows.map((raw) => {
        const row = raw as Record<string, unknown>
        return {
          key: String(row.key ?? ''),
          label: String(row.label ?? ''),
          baseUrl: String(row.base_url ?? ''),
          needsKey: row.needs_key === true,
          local: row.local === true,
          own: row.own === true,
        }
      }),
    )
    setChosen(String(data.chosen ?? ''))
  }, [])

  useEffect(() => {
    let dropped = false
    reload()
      .then(() => {
        if (!dropped) setFailed(null)
      })
      .catch((err: unknown) => {
        if (dropped) return
        setFailed(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reload, reached])

  const listed = providers.filter((provider) => provider.key !== OWN_PROVIDER_KEY)
  const local = listed.filter((provider) => provider.local)
  const hosted = listed.filter((provider) => !provider.local)

  return (
    <PageActionScope needed="admin"><section className="fields">
      <AdminRequired command="resolute setup model" />

      {failed !== null ? (
        <p className="prov__note">{failed}</p>
      ) : read === null ? (
        <Reading what="the providers" />
      ) : null}

      <SettingsModels provider={chosen} label={providers.find((provider) => provider.key === chosen)?.label ?? chosen} providers={providers.filter(provider => provider.baseUrl.length > 0)} />

      <h4 className="fields__heading fields__heading--major">On this machine</h4>

      <div className="provs">
        {local.map((provider) => (
          <ProviderRow
            key={provider.key}
            provider={provider}
            chosen={provider.key === chosen}
          />
        ))}
      </div>

      <h4 className="fields__heading fields__heading--major">Hosted</h4>

      <div className="provs">
        {hosted.map((provider) => (
          <ProviderRow
            key={provider.key}
            provider={provider}
            chosen={provider.key === chosen}
          />
        ))}
        <YourOwnProvider
          onAdded={() => {
            void reload().catch((err: unknown) => {
              setFailed(err instanceof Error ? err.message : String(err))
            })
          }}
        />
      </div>
    </section></PageActionScope>
  )
}
