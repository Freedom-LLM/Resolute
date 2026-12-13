import { useEffect, useRef, useState } from 'react'
import { StarRing } from './StarRing'
import { elapsedSaid } from '../measure'

const WORDS = [
  'Deliberating',
  'Cogitating',
  'Contemplating',
  'Adjudicating',
  'Synthesizing',
  'Distilling',
  'Consolidating',
  'Reconciling',
  'Collating',
  'Marshaling',
  'Aggregating',
  'Canvassing',
  'Reconnoitering',
  'Triangulating',
  'Extrapolating',
  'Interpolating',
  'Inferring',
  'Deducing',
  'Postulating',
  'Hypothesizing',
  'Formulating',
  'Devising',
  'Architecting',
  'Charting',
  'Orchestrating',
  'Composing',
  'Appraising',
  'Calibrating',
  'Corroborating',
  'Substantiating',
  'Discerning',
  'Scrutinizing',
  'Interrogating',
  'Auditing',
  'Dissecting',
  'Refining',
  'Honing',
  'Tempering',
  'Winnowing',
  'Sifting',
  'Prospecting',
  'Surveying',
  'Integrating',
  'Assimilating',
]

const WORD_MIN = 3400
const WORD_MAX = 7800

const SPARK_LIFE = 620
const SPARK_ODDS = 0.6325
const STARS = 13
const STAR_STEP = 360 / STARS

const SPARK_COLORS = [
  '236, 246, 255',
  '236, 246, 255',
  '236, 246, 255',
  '226, 74, 74',
  '226, 74, 74',
  '92, 150, 235',
  '92, 150, 235',
]

type Spark = { id: number; sx: string; sy: string; dx: string; dy: string; c: string }

function makeSpark(id: number, star: number): Spark {
  const deg = star * STAR_STEP - 90
  const rad = (deg * Math.PI) / 180
  const fling = ((deg + 34 + Math.random() * 26) * Math.PI) / 180
  const reach = 10 + Math.random() * 12
  return {
    id,
    sx: (50 + 40 * Math.cos(rad)).toFixed(1) + '%',
    sy: (50 + 40 * Math.sin(rad)).toFixed(1) + '%',
    dx: (Math.cos(fling) * reach).toFixed(1) + 'px',
    dy: (Math.sin(fling) * reach).toFixed(1) + 'px',
    c: SPARK_COLORS[Math.floor(Math.random() * SPARK_COLORS.length)],
  }
}

export default function Thinking({ since, seen = true }: { since: number; seen?: boolean }) {
  const [word, setWord] = useState(() => Math.floor(Math.random() * WORDS.length))
  const secondsSince = () => Math.max(0, Math.round((Date.now() - since) / 1000))
  const [seconds, setSeconds] = useState(secondsSince)
  const [sparks, setSparks] = useState<Spark[]>([])
  const markRef = useRef<HTMLSpanElement>(null)

  useEffect(() => {
    setSeconds(secondsSince())
    const tick = window.setInterval(() => {
      setSeconds(secondsSince())
    }, 1000)
    return () => window.clearInterval(tick)
  }, [since])

  useEffect(() => {
    let turn = 0

    function queue() {
      turn = window.setTimeout(() => {
        setWord((n) => (n + 1) % WORDS.length)
        queue()
      }, WORD_MIN + Math.random() * (WORD_MAX - WORD_MIN))
    }

    queue()
    return () => window.clearTimeout(turn)
  }, [])

  useEffect(() => {
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return

    const node = markRef.current
    const declared = node
      ? parseFloat(getComputedStyle(node).getPropertyValue('--sweep-ms'))
      : 2200
    const period = declared > 0 ? declared : 2200
    const start = performance.now()

    let seq = 0
    let lastStar = -1
    const timers: number[] = []

    const tick = window.setInterval(() => {
      const angle = (((performance.now() - start) % period) / period) * 360
      const star = Math.floor(angle / STAR_STEP) % STARS
      if (star === lastStar) return
      lastStar = star
      if (Math.random() > SPARK_ODDS) return

      seq += 1
      const spark = makeSpark(seq, star)
      setSparks((current) => [...current, spark])
      const drop = window.setTimeout(() => {
        setSparks((current) => current.filter((s) => s.id !== spark.id))
      }, SPARK_LIFE)
      timers.push(drop)
    }, 30)

    return () => {
      window.clearInterval(tick)
      timers.forEach((t) => window.clearTimeout(t))
    }
  }, [])

  return (
    <div className="think" role="status" aria-live="polite">
      <span className="think__mark" aria-hidden ref={markRef}>
        <StarRing className="think__base" />
        <span className="think__sweep" />
        <span className="think__halo">
          <span className="think__head" />
        </span>

        {sparks.map((spark) => (
          <span
            key={spark.id}
            className="spark"
            style={
              {
                left: spark.sx,
                top: spark.sy,
                '--dx': spark.dx,
                '--dy': spark.dy,
                '--c': spark.c,
              } as React.CSSProperties
            }
          />
        ))}
      </span>

      <span className="think__word">{WORDS[word]}</span>
      <span className="think__time">
        {elapsedSaid(seconds)}{seen ? '' : ' since this page attached'}
      </span>
    </div>
  )
}
