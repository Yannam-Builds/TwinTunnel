import { useMemo, useState } from 'react'
import type { Link, Sample } from '../lib/api'
import { rate } from '../lib/api'

const SAMPLES = 120
const WIDTH = SAMPLES - 1
const HEIGHT = 100

// The top line is combined download speed. Each band is one network's contribution.
function plot(history: Sample[], links: Link[]) {
  const offset = Math.max(0, SAMPLES - history.length)
  const totals = history.map(s => links.reduce((sum, link) => sum + (s.down[link.id] ?? 0), 0))
  const max = Math.max(64 * 1024, Math.max(0, ...totals) * 1.15)
  const height = (value: number) => HEIGHT * (1 - value / max)
  const bottom = new Array<number>(history.length).fill(0)
  return links.map(({ id, color }) => {
    const lower = bottom.map((value, i) => `${i + offset},${height(value).toFixed(2)}`)
    const upper = history.map((sample, i) => {
      bottom[i] += sample.down[id] ?? 0
      return `${i + offset},${height(bottom[i]).toFixed(2)}`
    })
    // A single sample still needs a visible mark at the right edge.
    const singleMark = upper.length === 1 ? `${WIDTH - 0.6},${height(bottom[0]).toFixed(2)} ` : ''
    const line = singleMark + upper.join(' ')
    return { id, color, line, area: [...upper, ...lower.reverse()].join(' ') }
  })
}

export function SpeedChart({ history, links }: { history: Sample[]; links: Link[] }) {
  const bands = useMemo(() => plot(history, links), [history, links])
  const [index, setIndex] = useState<number | null>(null)
  const start = Math.max(0, SAMPLES - history.length)
  const sample = index === null ? undefined : history[index - start]
  const selected = index !== null && sample !== undefined && links.length > 0

  return (
    <div
      className="relative h-40 rounded-md"
      role="group"
      aria-label="Download history. Use the arrow keys to inspect samples."
      tabIndex={history.length && links.length ? 0 : undefined}
      onFocus={event => { if (event.currentTarget.matches(':focus-visible')) setIndex(WIDTH) }}
      onBlur={() => setIndex(null)}
      onKeyDown={event => {
        if (event.key === 'Escape') { setIndex(null); return }
        if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return
        event.preventDefault()
        setIndex(i => event.key === 'Home' ? start : event.key === 'End' ? WIDTH
          : Math.max(start, Math.min(WIDTH, (i ?? WIDTH) + (event.key === 'ArrowLeft' ? -1 : 1))))
      }}
      onPointerMove={event => {
        const { left, width } = event.currentTarget.getBoundingClientRect()
        const point = Math.round((event.clientX - left) * WIDTH / width)
        setIndex(point < start || point > WIDTH ? null : point)
      }}
      onPointerLeave={() => setIndex(null)}
    >
      <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} preserveAspectRatio="none" aria-hidden="true" className="block h-full w-full">
        <path d={`M0 25H${WIDTH}M0 50H${WIDTH}M0 75H${WIDTH}M0 99.5H${WIDTH}`} fill="none" stroke="var(--color-line)" vectorEffect="non-scaling-stroke" />
        {bands.map(band => (
          <g key={band.id}>
            <polygon points={band.area} fill={band.color} opacity={0.14} />
            <polyline points={band.line} fill="none" stroke={band.color} strokeWidth={1.4} vectorEffect="non-scaling-stroke" />
          </g>
        ))}
        {selected && <line x1={index} x2={index} y2={HEIGHT} stroke="var(--color-line-strong)" vectorEffect="non-scaling-stroke" />}
      </svg>
      <div
        aria-live="polite"
        className={selected ? `pointer-events-none absolute top-2 z-10 max-w-[calc(100%-1rem)] rounded-lg bg-surface-2 px-3 py-2 text-xs shadow-xl ring-1 ring-line-strong ${index > WIDTH / 2 ? 'left-2' : 'right-2'}` : 'sr-only'}
      >
        {selected && links.map(link => {
          const value = rate(sample.down[link.id] ?? 0)
          return (
            <div key={link.id} className="flex items-center gap-2 py-0.5">
              <span className="size-2 shrink-0 rounded-sm" style={{ background: link.color }} />
              <span className="truncate text-muted">{link.name}</span>
              <span className="num ml-auto whitespace-nowrap pl-3">{value.v} {value.u}</span>
            </div>
          )
        })}
      </div>
    </div>
  )
}
