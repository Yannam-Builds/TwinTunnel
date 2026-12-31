// Latency, download and upload of every network at once, each through its own tunnel.
import { useEffect, useState } from 'react'
import { ArrowDown, ArrowUp, Gauge, Scale, Square } from 'lucide-react'
import type { Link } from '../lib/api'
import { bytes, call } from '../lib/api'
import { useAction } from '../lib/store'
import { Button, Card, Dialog, Tip, cn } from './ui'

type StLink = {
  id: string; name: string; color: string; vpn: boolean; provider: string
  pingMs: number | null; down: number; up: number; downBytes: number; upBytes: number; error: string | null
  downError: string | null; upError: string | null
}
type StStatus = {
  phase: 'idle' | 'ping' | 'download' | 'upload' | 'done'; running: boolean; progress: number
  links: StLink[]; samples: number[]; samplePhase: 'download' | 'upload' | null; finishedAt: number | null; error: string | null; cancelled: boolean
}
type Weight = { id: string; name: string; current: number; proposed: number }

/** Megabits per second, as internet plans are sold. */
function mbps(bps: number) {
  const m = (bps * 8) / 1e6
  return m >= 100 ? m.toFixed(0) : m >= 10 ? m.toFixed(1) : m.toFixed(2)
}

export function SpeedTestCard({ links, vpnRequired }: { links: Link[]; vpnRequired: boolean }) {
  const act = useAction()
  const [st, setSt] = useState<StStatus | null>(null)
  const [poll, setPoll] = useState(0)
  useEffect(() => {
    let alive = true
    let pending = false
    let timer: ReturnType<typeof setTimeout> | undefined
    const visible = () => !document.hidden || !!window.__ttFixture
    const tick = async () => {
      if (pending || !visible()) return
      pending = true
      const r = await call<StStatus>('speedtest_status').catch(() => null)
      pending = false
      if (!alive) return
      if (r) setSt(r)
      if (visible() && (!r || r.running)) timer = setTimeout(tick, r ? 250 : 750)
    }
    const onVisibility = () => {
      clearTimeout(timer)
      void tick()
    }
    void tick()
    document.addEventListener('visibilitychange', onVisibility)
    return () => {
      alive = false
      clearTimeout(timer)
      document.removeEventListener('visibilitychange', onVisibility)
    }
  }, [poll])

  const running = !!st?.running
  const usable = links.filter((l) => l.usable).length
  const phase = st?.phase ?? 'idle'
  const showUp = phase === 'upload' || phase === 'done' && st?.samplePhase === 'upload'
  const total = st?.links.reduce((a, l) => a + (showUp ? l.up : l.down), 0) ?? 0
  const label = !st || phase === 'idle' ? 'Not run yet' : phase === 'ping' ? 'Checking latency' : phase === 'download' ? 'Downloading' : phase === 'upload' ? 'Uploading' : showUp ? 'Upload, all networks together' : 'Download, all networks together'
  const ping = st ? Math.min(...st.links.map((l) => l.pingMs ?? Infinity)) : Infinity
  const used = st?.links.reduce((a, l) => a + l.downBytes + l.upBytes, 0) ?? 0
  const phaseTotal = Math.max(1, total)
  const [weights, setWeights] = useState<Weight[] | null>(null)
  const start = (id?: string) => act(async () => { await call('speedtest_start', id ? { id } : {}); setPoll((p) => p + 1) })
  const results = st?.links.filter((l) => links.some((net) => net.id === l.id)) ?? []
  const canWeigh = !!st?.finishedAt && !running && !st.cancelled && results.filter((l) => !l.error && !l.downError && l.down > 0).length >= 2

  return (
    <Card className="relative mb-5 overflow-hidden">
      {running && <div className="absolute inset-x-0 top-0 h-0.5 origin-left bg-fg transition-transform duration-150 ease-out" style={{ transform: `scaleX(${st?.progress ?? 0})` }} />}
      <div className="flex flex-wrap items-end gap-x-10 gap-y-4 px-6 pt-5">
        <div className="w-full flex items-center gap-2">
          <Gauge className="size-4 text-muted" />
          <h2 className="flex-1 text-sm font-semibold tracking-tight">Speed test</h2>
          {canWeigh && (
            <Button
              variant="ghost"
              size="sm"
              onClick={() => act(async () => {
                const rows = await call<Weight[]>('speedtest_weights')
                if (rows.length < 2) throw new Error('At least two remaining networks need measured download speeds.')
                setWeights(rows)
              })}
              tip="Give each network a share of new connections that matches its measured download speed. You’ll see the change before anything is applied."
            >
              <Scale className="size-3.5" /> Use these speeds
            </Button>
          )}
          {running ? (
            <Button size="sm" onClick={async () => { await act(() => call('speedtest_stop')); setPoll((p) => p + 1) }} tip="Stop the test now. What was measured so far stays on screen.">
              <Square className="size-3 fill-current" /> Stop
            </Button>
          ) : (
            <Button
              variant="primary"
              size="sm"
              disabled={usable === 0}
              onClick={() => start()}
              tip={usable === 0 ? vpnRequired ? 'Direct traffic is off. Connect a VPN network to run a speed test.' : 'No network is up yet.' : 'Measures latency, then download and upload, on every usable network. Takes about 20 seconds and uses data on each network (tens of MB on fast lines). Backup networks on standby are skipped.'}
            >
              {st?.finishedAt ? 'Run again' : 'Start'}
            </Button>
          )}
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
            <Metric icon={showUp ? <ArrowDown className="size-3.5" /> : <ArrowUp className="size-3.5" />} label={showUp ? 'Download' : 'Upload'} value={mbps(st.links.reduce((a, l) => a + (showUp ? l.down : l.up), 0))} unit="Mbps" tip={showUp ? 'Download speed, all networks together.' : 'Upload speed, all networks together.'} />
            <Metric label="Latency" value={Number.isFinite(ping) ? String(ping) : '–'} unit="ms" tip="Time for a request to reach the test server and come back, on the quickest network." />
            <Metric label="Data used" value={bytes(used).split(' ')[0]} unit={bytes(used).split(' ')[1]} tip="What this test downloaded and uploaded." />
          </>
        )}
      </div>

      {st && st.samples.length >= 2 ? <Sparkline samples={st.samples} /> : <div className="h-4" />}

      {st && st.links.length > 0 && (
        <div className="space-y-3 px-6 pb-5">
          {results.map((l) => {
            const canRetest = !running && links.some((net) => net.id === l.id && net.usable)
            return <Tip key={l.id} content={(l.error ? `${l.name}: ${l.error}` : `${l.name}: ${l.downError ? `download failed (${l.downError})` : `${mbps(l.down)} Mbps down`}, ${l.upError ? `upload failed (${l.upError})` : `${mbps(l.up)} Mbps up`}${l.pingMs != null ? `, ${l.pingMs} ms` : ''}, through ${l.vpn ? l.provider : 'no VPN'}.`) + (canRetest ? ' Click to test only this network.' : '')} side="top">
              <div
                role={canRetest ? 'button' : undefined}
                tabIndex={canRetest ? 0 : undefined}
                onClick={() => canRetest && start(l.id)}
                onKeyDown={(e) => { if (canRetest && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); start(l.id) } }}
                className={cn('-mx-2 flex items-center gap-3 rounded-lg px-2 py-1 transition-colors', canRetest && 'cursor-pointer hover:bg-white/[0.03]')}
              >
                <span className="size-2 rounded-full" style={{ background: l.color }} />
                <span className="w-40 truncate text-sm">{l.name}</span>
                <span className="w-28 truncate text-xs text-faint">{l.vpn ? l.provider : 'No VPN'}</span>
                <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-white/[0.06]">
                  <div className="h-full origin-left rounded-full transition-transform duration-150 ease-out" style={{ transform: `scaleX(${(showUp ? l.up : l.down) / phaseTotal})`, background: l.color }} />
                </div>
                {l.error ? (
                  <span className="w-56 text-right text-xs text-bad">didn’t connect</span>
                ) : (
                  <span className="num w-56 text-right text-xs">
                    <span className={cn(l.downError ? 'text-bad' : showUp ? 'text-muted' : 'text-fg')}>↓ {l.downError ? 'failed' : mbps(l.down)}</span>
                    <span className={cn('ml-3', l.upError ? 'text-bad' : showUp ? 'text-fg' : 'text-muted')}>↑ {l.upError ? 'failed' : phase === 'download' || phase === 'ping' ? '–' : mbps(l.up)}</span>
                    <span className="ml-3 text-faint">{l.pingMs != null ? `${l.pingMs} ms` : '–'}</span>
                  </span>
                )}
              </div>
            </Tip>
          })}
          {st.error && <p className="text-xs text-bad">{st.error}</p>}
          {st.cancelled && !running && <p className="text-xs text-faint">Stopped before the end: these are partial numbers.</p>}
        </div>
      )}
      <WeightsDialog rows={weights?.every((row) => links.some((l) => l.id === row.id)) ? weights : null} onClose={() => setWeights(null)} />
    </Card>
  )
}

/** "Use these speeds": what each network's share becomes, applied only on confirmation. */
function WeightsDialog({ rows, onClose }: { rows: Weight[] | null; onClose: () => void }) {
  const act = useAction()
  const changed = rows?.some((r) => r.current !== r.proposed) ?? false
  return (
    <Dialog open={!!rows} onOpenChange={(o) => !o && onClose()} title="Use the measured speeds" description="Each network’s share of new connections, set from its download speed in this test. Nothing changes until you apply it; you can still set shares by hand afterwards.">
      <div className="space-y-2">
        {rows?.map((r) => (
          <div key={r.id} className="flex items-center justify-between rounded-lg bg-white/[0.03] px-3 py-2 text-sm">
            <span className="truncate">{r.name}</span>
            <span className="num text-muted">
              {r.current}× <span className="px-1.5 text-faint">→</span> <span className={cn(r.current !== r.proposed && 'text-fg')}>{r.proposed}×</span>
            </span>
          </div>
        ))}
      </div>
      <div className="mt-5 flex justify-end gap-2">
        <Button variant="ghost" onClick={onClose} tip="Close without changing shares.">Cancel</Button>
        <Button
          variant="primary"
          disabled={!changed}
          tip={changed ? 'Set these shares now.' : 'The shares already match the measured speeds.'}
          onClick={async () => {
            if (await act(() => call('apply_weights', { weights: Object.fromEntries((rows ?? []).map((r) => [r.id, r.proposed])) }), 'Shares updated')) onClose()
          }}
        >
          Apply
        </Button>
      </div>
    </Dialog>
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
