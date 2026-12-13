import { useEffect, useState } from 'react'
import type { ReactNode } from 'react'
import { useTimesReached } from '../reachable'
import { useTimesChanged } from '../changes'
import { reply } from '../daemon'
import { listIn } from '../answered'
import { PageCard, PageEmpty, PageFrame, counted } from './PageFrame'
import { plural } from '../plural'

type Skill = {
  name: string
  version: string
  description: string
  whenToUse: string
  tier: string
  shipped: boolean
  lives: string
  usedBy: string[]
  notes: string[]
}

type Listed = {
  skills: Skill[]
  notLoaded: string[]
  directory: string
}

function words(raw: unknown): string[] {
  return Array.isArray(raw) ? raw.filter((one): one is string => typeof one === 'string') : []
}

function asSkill(raw: unknown): Skill {
  const row = raw as Record<string, unknown>
  return {
    name: String(row.name ?? ''),
    version: typeof row.version === 'string' ? row.version : '',
    description: typeof row.description === 'string' ? row.description : '',
    whenToUse: typeof row.when_to_use === 'string' ? row.when_to_use : '',
    tier: typeof row.tier === 'string' ? row.tier : '',
    shipped: row.shipped === true,
    lives: typeof row.lives === 'string' ? row.lives : '',
    usedBy: words(row.used_by),
    notes: words(row.notes),
  }
}

function usedBy(skill: Skill): string {
  if (skill.usedBy.length === 0) return 'Nobody can use it.'
  return `Used by ${skill.usedBy.join(' and ')}.`
}

function SkillRow({ skill }: { skill: Skill }) {
  return (
    <div className="plugs__row">
      <div className="plugs__head">
        <span className="dot dot--ok" aria-hidden />
        <span className="plugs__name">{skill.name}</span>
        {skill.version ? <span className="plugs__version">{skill.version}</span> : null}
        {skill.tier ? <span className="plugs__confinement">{skill.tier}</span> : null}
      </div>

      {skill.description ? <p className="plugs__desc">{skill.description}</p> : null}

      {skill.whenToUse ? <p className="plugs__perms">{skill.whenToUse}</p> : null}

      <p className="plugs__perms">{skill.shipped ? 'Shipped with Resolute.' : `Lives in ${skill.lives}.`} {usedBy(skill)}</p>

      {skill.notes.map((note, at) => (
        <p key={at + ':' + note} className="plugs__perms">{note}</p>
      ))}
    </div>
  )
}

export default function Skills() {
  const [listed, setListed] = useState<Listed | null>(null)
  const [failed, setFailed] = useState<string | null>(null)

  const reached = useTimesReached()
  const changed = useTimesChanged('skills', 'settings')

  useEffect(() => {
    let dropped = false
    reply({ type: 'skills' })
      .then((data) => {
        if (dropped) return
        const held = data as Record<string, unknown>
        setListed({
          skills: listIn(held, 'skills', 'skills').map(asSkill),
          notLoaded: words(listIn(held, 'not_loaded', 'list of skills that need attention')),
          directory: typeof held.directory === 'string' ? held.directory : '',
        })
        setFailed(null)
      })
      .catch((err: unknown) => {
        if (dropped) return
        setListed(null)
        setFailed(err instanceof Error ? err.message : String(err))
      })
    return () => {
      dropped = true
    }
  }, [reached, changed])

  const yours = listed === null ? null : listed.skills.filter((skill) => !skill.shipped)
  const shipped = listed === null ? [] : listed.skills.filter((skill) => skill.shipped)
  const frame = (content: ReactNode) => (
    <PageFrame
      label="Skills at a glance"
      stripe={false}
      stat={counted(yours === null ? null : yours.length)}
      statSaid="yours"
      heading={listed === null ? 'Skills' : `${listed.skills.length.toLocaleString()} ready`}
      line={<>A skill is a set of instructions the agent follows for one kind of task. You can ask for one by name, and the agent can use one when your task fits it. Skills a project carries in its <code>.resolute/skills</code> folder are not listed here; <code>resolute skills list</code> run inside the project shows them.</>}
    >
      {content}
    </PageFrame>
  )

  if (failed !== null) return frame(<PageCard title="Installed"><p className="stub" role="alert">{failed}</p></PageCard>)
  if (listed === null || yours === null) return frame(<PageCard title="Installed"><p className="stub">Loading skills.</p></PageCard>)

  return frame(
    <PageCard title="Installed" aside={`${plural(yours.length, 'skill')} of your own, ${shipped.length.toLocaleString()} shipped`}>
      <div className="plugs">
        {yours.length === 0 ? (
          <PageEmpty>
            <p className="stub">
              No skills of your own yet. Ask the agent to make one for a task you repeat, or start from <code>resolute skills new &lt;name&gt;</code>. A skill folder you put in <code>{listed.directory}</code> shows up here.
            </p>
          </PageEmpty>
        ) : (
          yours.map((skill) => <SkillRow key={skill.name} skill={skill} />)
        )}
        {listed.notLoaded.map((why, at) => (
          <div key={at + ':' + why} className="plugs__row plugs__row--off">
            <div className="plugs__head">
              <span className="dot dot--failed" aria-hidden />
              <span className="plugs__state">needs attention</span>
            </div>
            <p className="plugs__why">{why}</p>
          </div>
        ))}
        {shipped.length > 0 ? <h4 className="fields__heading">Shipped with Resolute</h4> : null}
        {shipped.map((skill) => (
          <SkillRow key={skill.name} skill={skill} />
        ))}
      </div>
    </PageCard>,
  )
}
