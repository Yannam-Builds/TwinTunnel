import { Area, AreaChart, ResponsiveContainer, Tooltip, XAxis, YAxis } from 'recharts'
import type { Link, Sample } from '../lib/api'
import { rate } from '../lib/api'

// Download speed per network over the last two minutes, stacked: the top edge is the combined
// speed, each band one network's share.
export function SpeedChart({ history, links, height = 176 }: { history: Sample[]; links: Link[]; height?: number }) {
  const pad = Math.max(0, 120 - history.length)
  const data = [
    ...Array.from({ length: pad }, (_, i) => ({ t: i - pad }) as Record<string, number>),
    ...history.map((s, i) => {
      const row: Record<string, number> = { t: i }
      for (const l of links) row[l.id] = s.down[l.id] ?? 0
      return row
    }),
  ]
  const names = Object.fromEntries(links.map((l) => [l.id, l.name]))
  return (
    <div style={{ height }} className="w-full">
      <ResponsiveContainer>
        <AreaChart data={data} margin={{ top: 4, right: 0, bottom: 0, left: 0 }}>
          <defs>
            {links.map((l) => (
              <linearGradient key={l.id} id={`g-${l.id}`} x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stopColor={l.color} stopOpacity={0.35} />
                <stop offset="100%" stopColor={l.color} stopOpacity={0.02} />
              </linearGradient>
            ))}
          </defs>
          <XAxis dataKey="t" hide />
          <YAxis hide domain={[0, (max: number) => Math.max(max * 1.15, 64 * 1024)]} />
          <Tooltip
            cursor={{ stroke: 'rgba(255,255,255,0.15)' }}
            content={({ active, payload }) =>
              active && payload?.length ? (
                <div className="rounded-lg bg-surface-2 px-3 py-2 text-xs shadow-xl ring-1 ring-line-strong">
                  {payload.map((p) => {
                    const r = rate(Number(p.value) || 0)
                    return (
                      <div key={String(p.dataKey)} className="flex items-center gap-2 py-0.5">
                        <span className="size-2 rounded-full" style={{ background: String(p.stroke) }} />
                        <span className="text-muted">{names[String(p.dataKey)]}</span>
                        <span className="num ml-auto pl-4">{r.v} {r.u}</span>
                      </div>
                    )
                  })}
                </div>
              ) : null
            }
          />
          {links.map((l) => (
            <Area key={l.id} type="monotone" dataKey={l.id} stackId="1" stroke={l.color} strokeWidth={1.5} fill={`url(#g-${l.id})`} isAnimationActive={false} />
          ))}
        </AreaChart>
      </ResponsiveContainer>
    </div>
  )
}
