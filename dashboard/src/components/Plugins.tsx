import { useEffect, useState } from 'react'
import type { ReactNode } from 'react'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { reply } from '../daemon'
import { listIn } from '../answered'
import { PageCard, PageEmpty, PageFrame, counted } from './PageFrame'

type Tool = { name: string; actionClass: string }

type Plugin = {
  name: string
  version: string
  description: string
  enabled: boolean
  loaded: boolean
  whyNot: string
  confinement: string
  permissions: string
  tools: Tool[]
}

function asPlugin(raw: unknown): Plugin {
  const row = raw as Record<string, unknown>
  const tools = Array.isArray(row.tools) ? row.tools : []
  return {
    name: String(row.name ?? ''),
    version: typeof row.version === 'string' ? row.version : '',
    description: typeof row.description === 'string' ? row.description : '',
    enabled: row.enabled === true,
    loaded: row.loaded === true,
    whyNot: typeof row.why_not === 'string' ? row.why_not : '',
    confinement: String(row.confinement ?? ''),
    permissions: typeof row.permissions === 'string' ? row.permissions : '',
    tools: tools.map((held) => {
      const one = held as Record<string, unknown>
      return {
        name: String(one.name ?? ''),
        actionClass: String(one.action_class ?? ''),
      }
    }),
  }
}

export default function Plugins() {
  const [plugins, setPlugins] = useState<Plugin[] | null>(null)
  const [failed, setFailed] = useState<string | null>(null)

  const reached = useTimesReached()
  const changed = useTimesChanged('plugins', 'settings')

  useEffect(() => {
    let dropped = false
    reply({ type: 'plugins' })
      .then((data) => {
        if (dropped) return
        const held = data as { plugins?: unknown }
        const rows = listIn(held, 'plugins', 'plugins')
        setPlugins(rows.map(asPlugin))
        setFailed(null)
      })
      .catch((err: unknown) => {
        if (dropped) return
        setPlugins(null)
        setFailed(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached, changed])

  const enabled = plugins === null ? null : plugins.filter((plugin) => plugin.enabled).length
  const frame = (content: ReactNode) => (
    <PageFrame
      label="Plugins at a glance"
      stripe={false}
      stat={counted(plugins === null ? null : plugins.length)}
      statSaid="installed"
      heading={enabled === null ? 'Plugins' : `${enabled.toLocaleString()} enabled`}
      line="Plugins add tools to every session; each runs confined, or with your full access when you installed it unconfined."
    >
      {content}
    </PageFrame>
  )

  if (failed !== null) return frame(<PageCard title="Installed"><p className="stub" role="alert">{failed}</p></PageCard>)
  if (plugins === null) return frame(<PageCard title="Installed"><p className="stub">Loading plugins.</p></PageCard>)
  if (plugins.length === 0) {
    return frame(
      <PageCard title="Installed">
        <PageEmpty>
          <p className="stub">
            No plugins yet. Ask the agent to build one, or start from <code>resolute plugins new &lt;name&gt;</code>, then install it with <code>resolute plugins install ./&lt;name&gt;</code>.
          </p>
        </PageEmpty>
      </PageCard>,
    )
  }

  return frame(
    <PageCard title="Installed" aside={`${plugins.length.toLocaleString()} plugin${plugins.length === 1 ? '' : 's'}`}>
    <div className="plugs">
      {plugins.map((plugin) => (
        <div
          key={plugin.name}
          className={plugin.enabled ? 'plugs__row' : 'plugs__row plugs__row--off'}
        >
          <div className="plugs__head">
            <span
              className={
                plugin.loaded
                  ? plugin.enabled
                    ? 'dot dot--ok'
                    : 'dot'
                  : 'dot dot--failed'
              }
              aria-hidden
            />
            <span className="plugs__name">{plugin.name}</span>
            {plugin.version ? (
              <span className="plugs__version">{plugin.version}</span>
            ) : null}
            <span className="plugs__confinement">{plugin.confinement}</span>
            {plugin.enabled ? null : <span className="plugs__state">disabled</span>}
          </div>

          {plugin.description ? (
            <p className="plugs__desc">{plugin.description}</p>
          ) : null}

          {plugin.loaded ? (
            <p className="plugs__perms">{plugin.permissions}</p>
          ) : (
            <p className="plugs__why">{plugin.whyNot}</p>
          )}

          {plugin.tools.length > 0 ? (
            <div className="plugs__tools">
              {plugin.tools.map((tool) => (
                <span key={tool.name} className="chip">
                  {tool.name}
                  <span className="plugs__class">{tool.actionClass}</span>
                </span>
              ))}
            </div>
          ) : null}
        </div>
      ))}
    </div>
    </PageCard>,
  )
}
