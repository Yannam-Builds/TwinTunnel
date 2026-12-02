// Latency, download and upload of every network at once, each through its own tunnel.
import { useEffect, useState } from 'react'
import { ArrowDown, ArrowUp, Gauge } from 'lucide-react'
import type { Link } from '../lib/api'
import { bytes, call } from '../lib/api'
import { useAction } from '../lib/store'
import { Button, Card, Spinner, Tip, cn } from './ui'

type StLink = {
  id: string; name: string; color: string; vpn: boolean; provider: string
  pingMs: number | null; down: number; up: number; downBytes: number; upBytes: number; error: string | null
}
type StStatus = {
  phase: 'idle' | 'ping' | 'download' | 'upload' | 'done'; running: boolean; progress: number
  links: StLink[]; samples: number[]; finishedAt: number | null; error: string | null
}

/** Megabits per second, as internet plans are sold. */
function mbps(bps: number) {
  const m = (bps * 8) / 1e6
  return m >= 100 ? m.toFixed(0) : m >= 10 ? m.toFixed(1) : m.toFixed(2)
}

export function SpeedTestCard({ links }: { links: Link[] }) {
  const act = useAction()
  const [st, setSt] = useState<StStatus | null>(null)
  const [poll, setPoll] = useState(0)
  useEffect(() => {
    let alive = true
    const tick = async () => {
      const r = await call<StStatus>('speedtest_status').catch(() => null)
      if (!alive || !r) return
      setSt(r)
      if (r.running) setTimeout(tick, 250)
    }
    tick()
    return () => { alive = false }
  }, [poll])

  const running = !!st?.running
  const usable = links.filter((l) => l.usable).length
  const phase = st?.phase ?? 'idle'
  const showUp = phase === 'upload'
  const total = st?.links.reduce((a, l) => a + (showUp ? l.up : l.down), 0) ?? 0
  const label = !st || phase === 'idle' ? 'Not run yet' : phase === 'ping' ? 'Checking latency' : phase === 'download' ? 'Downloading' : phase === 'upload' ? 'Uploading' : 'Download, all networks together'
  const ping = st ? Math.min(...st.links.map((l) => l.pingMs ?? Infinity)) : Infinity
  const used = st?.links.reduce((a, l) => a + l.downBytes + l.upBytes, 0) ?? 0
  const phaseTotal = Math.max(1, total)

  return (
    <Card className="relative mb-5 overflow-hidden">
      {running && <div className="absolute inset-x-0 top-0 h-0.5 bg-fg transition-[width] duration-300 ease-out" style={{ width: `${(st?.progress ?? 0) * 100}%` }} />}
      <div className="flex flex-wrap items-end gap-x-10 gap-y-4 px-6 pt-5">
        <div className="w-full flex items-center gap-2">
          <Gauge className="size-4 text-muted" />
          <h2 className="flex-1 text-sm font-semibold tracking-tight">Speed test</h2>
          <Button
            variant="primary"
            size="sm"
            disabled={running || usable === 0}
            onClick={() => act(async () => { await call('speedtest_start'); setPoll((p) => p + 1) })}
            tip={usable === 0 ? 'No network is up yet.' : 'Measures latency, then download and upload, on every network at once, each through its own tunnel. Takes about 20 seconds.'}
          >
            {running ? <><Spinner /> Testing…</> : st?.finishedAt ? 'Run again' : 'Start'}
          </Button>
        </div>
        <Tip content="The speed of all your networks added together, in megabits per second: the unit internet plans use.">
          <div>
            <div className="flex items-center gap-1.5 text-xs text-faint">{showUp ? <ArrowUp className="size-3.5" /> : <ArrowDown className="size-3.5" />} {label}</div>
            <div className="mt-1 flex items-baseline gap-2">
              <span className="num text-5xl font-medium">{!st || phase === 'idle' || phase === 'ping' ? '–' : mbps(total)}</span>
              <span className="text-sm text-muted">Mbps</span>
            </div>
          </div>
        </Tip>
        {st && (st.finishedAt || phase === 'upload') && (
          <>
            <Metric icon={<ArrowUp className="size-3.5" />} label="Upload" value={phase === 'upload' ? '…' : mbps(st.links.reduce((a, l) => a + l.up, 0))} unit="Mbps" tip="Upload speed, all networks together." />
            <Metric label="Latency" value={Number.isFinite(ping) ? String(ping) : '–'} unit="ms" tip="Time for a request to reach the test server and come back, on the quickest network." />
            <Metric label="Data used" value={bytes(used).split(' ')[0]} unit={bytes(used).split(' ')[1]} tip="What this test downloaded and uploaded." />
          </>
        )}
      </div>

      {st && st.samples.length >= 2 ? <Sparkline samples={st.samples} /> : <div className="h-4" />}

      {st && st.links.length > 0 && (
        <div className="space-y-3 px-6 pb-5">
          {st.links.map((l) => (
            <Tip key={l.id} content={l.error ? `${l.name}: ${l.error}` : `${l.name}: ${mbps(l.down)} Mbps down, ${mbps(l.up)} Mbps up${l.pingMs != null ? `, ${l.pingMs} ms` : ''}, through ${l.vpn ? l.provider : 'no VPN'}.`} side="top">
              <div className="flex items-center gap-3">
                <span className="size-2 rounded-full" style={{ background: l.color }} />
                <span className="w-40 truncate text-sm">{l.name}</span>
                <span className="w-28 truncate text-xs text-faint">{l.vpn ? l.provider : 'No VPN'}</span>
                <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-white/[0.06]">
                  <div className="h-full rounded-full transition-[width] duration-300 ease-out" style={{ width: `${((showUp ? l.up : l.down) / phaseTotal) * 100}%`, background: l.color }} />
                </div>
                {l.error ? (
                  <span className="w-56 text-right text-xs text-bad">didn’t connect</span>
                ) : (
                  <span className="num w-56 text-right text-xs">
                    <span className={cn(showUp ? 'text-muted' : 'text-fg')}>↓ {mbps(l.down)}</span>
                    <span className={cn('ml-3', showUp ? 'text-fg' : 'text-muted')}>↑ {phase === 'download' || phase === 'ping' ? '–' : mbps(l.up)}</span>
                    <span className="ml-3 text-faint">{l.pingMs != null ? `${l.pingMs} ms` : '–'}</span>
                  </span>
                )}
              </div>
            </Tip>
          ))}
          {st.error && <p className="text-xs text-bad">{st.error}</p>}
        </div>
      )}
    </Card>
  )
}

function Metric({ icon, label, value, unit, tip }: { icon?: React.ReactNode; label: string; value: string; unit: string; tip: string }) {
  return (
    <Tip content={tip}>
      <div className="pb-1">
        <div className="flex items-center gap-1.5 text-xs text-faint">{icon}{label}</div>
        <div className="mt-1 flex items-baseline gap-1.5">
          <span className="num text-xl font-medium">{value}</span>
          <span className="text-xs text-faint">{unit}</span>
        </div>
      </div>
    </Tip>
  )
}

/** The combined speed through the current phase (8 s of 250 ms samples). */
function Sparkline({ samples }: { samples: number[] }) {
  const n = 32
  const s = samples.slice(-n)
  const max = Math.max(1, ...s) * 1.15
  const x = (i: number) => (i / (n - 1)) * 1000
  const y = (v: number) => 96 - (v / max) * 92
  const line = s.map((v, i) => `${i ? 'L' : 'M'}${x(i).toFixed(1)},${y(v).toFixed(1)}`).join('')
  const area = `${line}L${x(s.length - 1).toFixed(1)},96L0,96Z`
  return (
    <svg viewBox="0 0 1000 96" preserveAspectRatio="none" className="mt-4 h-24 w-full">
      <defs>
        <linearGradient id="st-g" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="#fafafa" stopOpacity="0.22" />
          <stop offset="100%" stopColor="#fafafa" stopOpacity="0.01" />
        </linearGradient>
      </defs>
      <path d={area} fill="url(#st-g)" />
      <path d={line} fill="none" stroke="#fafafa" strokeOpacity="0.85" strokeWidth="1.5" vectorEffect="non-scaling-stroke" />
    </svg>
  )
}
