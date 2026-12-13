import { PageActionButton, PageActionForm, PageActionInput, PageActionScope, PageActionSelect, usePageAction } from './PageActions'
import { useEffect, useId, useState } from 'react'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { reply } from '../daemon'
import { listIn } from '../answered'
import { useSubmitOnce } from '../submitOnce'
import { modelIdProblem } from './modelId'
import { withCodeSpans } from './Markdown'

type Configured = {
  id: string
  name: string
  backend: string
}

type Listed = {
  id: string
  name: string
}

export const FIRST_MODEL_STEPS = "To use a model: save a connection below, with a hosted provider's key or a local server's address, then add its model id here and choose it as the default model."

export default function SettingsModels({ provider: defaultProvider, label: defaultLabel, providers = [] }: { provider: string; label: string; providers?: { key: string; label: string }[] }) {
  const defaultId = useId()
  const addId = useId()
  const listId = useId()
  const reached = useTimesReached()
  const changed = useTimesChanged('settings', 'models')
  const admin = usePageAction('admin').allowed
  const onceDefault = useSubmitOnce()
  const onceAdd = useSubmitOnce()
  const [read, setRead] = useState<Configured[] | null>(null)
  const models = read ?? []
  const [chosen, setChosen] = useState('')
  const [problems, setProblems] = useState<string[]>([])
  const [readSaid, setReadSaid] = useState('')
  const [defaultSaid, setDefaultSaid] = useState('')
  const [listed, setListed] = useState<Listed[] | null>(null)
  const [listedSaid, setListedSaid] = useState('')
  const [typed, setTyped] = useState('')
  const [addSaid, setAddSaid] = useState('')
  const [addedSaid, setAddedSaid] = useState('')
  const [added, setAdded] = useState(0)
  const [selectedProvider, setSelectedProvider] = useState('')
  const providerId = useId()
  const configured = providers.length > 0 ? providers : defaultProvider.length > 0 ? [{ key: defaultProvider, label: defaultLabel }] : []
  const provider = configured.some(one => one.key === selectedProvider) ? selectedProvider
    : configured.some(one => one.key === defaultProvider) ? defaultProvider : configured[0]?.key ?? ''
  const label = configured.find(one => one.key === provider)?.label ?? provider

  useEffect(() => {
    let dropped = false
    reply({ type: 'models' })
      .then((data) => {
        if (dropped) return
        const held = data as { chosen?: unknown; problems?: unknown }
        setRead(
          listIn(data, 'models', 'models').map((raw) => {
            const row = raw as Record<string, unknown>
            return { id: String(row.id ?? ''), name: String(row.name ?? ''), backend: String(row.backend ?? '') }
          }),
        )
        setChosen(String(held.chosen ?? ''))
        setProblems(Array.isArray(held.problems) ? held.problems.map(String) : [])
        setReadSaid('')
      })
      .catch((err: unknown) => {
        if (!dropped) setReadSaid(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached, changed, added])

  useEffect(() => {
    setListed(null)
    setListedSaid('')
    if (provider.length === 0 || !admin) return
    let dropped = false
    reply({ type: 'model.catalog', provider })
      .then((data) => {
        if (dropped) return
        setListed(
          listIn(data, 'models', label + ' models').map((raw) => {
            const row = raw as Record<string, unknown>
            return { id: String(row.id ?? ''), name: String(row.name ?? '') }
          }).filter((row) => row.id.length > 0),
        )
      })
      .catch((err: unknown) => {
        if (!dropped) setListedSaid(label + ' list not read: ' + (err instanceof Error ? err.message : String(err)))
      })
    return () => {
      dropped = true
    }
  }, [provider, label, admin, reached])

  function chooseDefault(id: string): Promise<void> {
    setDefaultSaid('')
    return reply({ type: 'setting.set', key: 'starting_model', value: id })
      .then(() => {
        setChosen(id)
        setAdded((seen) => seen + 1)
      })
      .catch((err: unknown) => setDefaultSaid(err instanceof Error ? err.message : String(err)))
  }

  function add(): Promise<void> | void {
    const problem = modelIdProblem(provider, typed)
    if (problem !== null) {
      setAddSaid(problem)
      return
    }
    const id = typed
    setAddSaid('')
    setAddedSaid('')
    return reply({ type: 'model.add', provider, id })
      .then((data) => {
        setTyped('')
        setAddedSaid(String((data as { said?: unknown } | null)?.said ?? ''))
        setAdded((seen) => seen + 1)
      })
      .catch((err: unknown) => setAddSaid(err instanceof Error ? err.message : String(err)))
  }

  const offered = listed !== null && listed.length > 0

  return (
    <PageActionScope needed="admin"><div className="prov prov--on" aria-label="Models">
      <div className="prov__head">
        <span className="prov__name">Models</span>
        {provider.length > 0 ? <span className="prov__state">{label}</span> : null}
      </div>
      <div className="prov__body">
        {read !== null && models.length === 0 ? <p className="prov__note">{FIRST_MODEL_STEPS}</p> : null}
        {readSaid.length > 0 ? (
          <p className="prov__note" role="alert">
            {readSaid}
          </p>
        ) : null}
        {problems.length > 0 ? (
          <p className="prov__note" role="alert">
            {problems.length.toLocaleString()} model{problems.length === 1 ? '' : 's'} not read: {problems.join('; ')}
          </p>
        ) : null}

        <div className="prov__line">
          <label className="verify__label" htmlFor={defaultId}>
            Default model
          </label>
          <PageActionSelect
            id={defaultId}
            className="field field--wide"
            disabled={read === null || models.length === 0}
            value={models.some((model) => model.id === chosen) ? chosen : ''}
            onChange={(event) => {
              const id = event.target.value
              if (id.length > 0 && id !== chosen) onceDefault(() => chooseDefault(id))()
            }}
          >
            {models.some((model) => model.id === chosen) ? null : (
              <option value="">{read === null ? 'Loading' : 'None'}</option>
            )}
            {models.map((model) => (
              <option key={model.id} value={model.id}>
                {model.name.length > 0 ? model.name : model.id}
              </option>
            ))}
          </PageActionSelect>
        </div>
        {defaultSaid.length > 0 ? (
          <p className="prov__note" role="alert">
            {defaultSaid}
          </p>
        ) : null}

        <div className="prov__line">
          <span className="verify__label">Configured</span>
          {read === null ? null : models.length === 0 ? (
            <p className="prov__note">None</p>
          ) : (
            <ul className="provModels">
              {models.map((model) => (
                <li key={model.id} className="provModels__row">
                  <span className="provModels__name">{model.name.length > 0 ? model.name : model.id}</span>
                  <span className="prov__state">{model.id === chosen ? 'default · ' + model.backend : model.backend}</span>
                </li>
              ))}
            </ul>
          )}
        </div>

        {configured.length > 0 ? <div className="prov__line">
          <label htmlFor={providerId}>Provider for adding models</label>
          <PageActionSelect id={providerId} aria-label="Provider for adding models" value={provider} onChange={event => {
            setSelectedProvider(event.target.value)
            setTyped('')
            setAddSaid('')
            setAddedSaid('')
          }}>
            {configured.map(one => <option key={one.key} value={one.key}>{one.label}</option>)}
          </PageActionSelect>
        </div> : <p className="prov__note">Save a connection in Providers, then add its model here.</p>}
        {provider.length > 0 ? (
          <PageActionForm
            needed="admin"
            className="prov__line"
            aria-label="Add model"
            onSubmit={(event) => {
              event.preventDefault()
              onceAdd(add)()
            }}
          >
            <label className="verify__label" htmlFor={addId}>
              Add model
            </label>
            <div className="prov__verify">
              <PageActionInput
                id={addId}
                type="text"
                className="field field--wide"
                autoComplete="off"
                spellCheck={false}
                placeholder="Model id"
                aria-invalid={addSaid.length > 0}
                list={offered ? listId : undefined}
                value={typed}
                onChange={(event) => {
                  setTyped(event.target.value)
                  setAddSaid('')
                }}
              />
              {offered ? (
                <datalist id={listId}>
                  {listed.map((row) => (
                    <option key={row.id} value={row.id}>
                      {row.name.length > 0 ? row.name : row.id}
                    </option>
                  ))}
                </datalist>
              ) : null}
              <PageActionButton type="submit" className="btn btn--save">
                Add
              </PageActionButton>
            </div>
            <p className="prov__note" role="status">
              {listedSaid.length > 0
                ? listedSaid
                : !admin
                  ? ''
                  : listed === null
                    ? 'Loading ' + label + ' models'
                    : listed.length.toLocaleString() + ' listed by ' + label}
            </p>
            {addSaid.length > 0 ? (
              <p className="prov__note" role="alert">
                {withCodeSpans(addSaid)}
              </p>
            ) : null}
            {addedSaid.length > 0 ? (
              <p className="prov__note prov__note--lines" role="status">
                {addedSaid}
              </p>
            ) : null}
          </PageActionForm>
        ) : null}
      </div>
    </div></PageActionScope>
  )
}
