import { ArrowDown, ArrowDownToLine, ArrowUp, CheckCircle2, Circle, Monitor, Network, Plus } from 'lucide-react'
import type { Page } from '../App'
import { rate } from '../lib/api'
import { useStore } from '../lib/store'
import { Button, Card, Tip, cn } from '../components/ui'
import { PageHeader } from '../components/PageHeader'
import { SpeedChart } from '../components/SpeedChart'
import { StateDot, stateText } from '../components/NetworkCard'

export function Overview({ go }: { go: (p: Page) => void }) {
  const { s } = useStore()
  if (!s) return null
  const links = s.links
  const down = links.reduce((a, l) => a + l.down, 0)
  const up = links.reduce((a, l) => a + l.up, 0)
  const conns = links.reduce((a, l) => a + l.active, 0)
  const usable = links.filter((l) => l.usable)
  const d = rate(down)
  const u = rate(up)
  const vpnCount = links.filter((l) => l.vpn).length

  const steps = [
    { done: links.length >= 1, text: 'Add your first network', hint: 'For example college Ethernet, with a free Cloudflare WARP tunnel.', action: () => go('networks') },
    { done: links.length >= 2, text: 'Add a second network', hint: 'Your phone over USB tethering, with its own tunnel. Two networks is what makes it faster.', action: () => go('networks') },
    { done: s.downloads.length > 0 || s.system.on, text: 'Use it', hint: 'Start a download here, turn on Whole PC, or point qBittorrent at the proxy.', action: () => go('downloads') },
  ]
  // gone for good once the networks are in; using them is up to you
  const setupDone = steps[0].done && steps[1].done

  return (
    <>
      <PageHeader title="Overview" sub="Everything at a glance. Each network keeps its own VPN tunnel, and new connections go to whichever one is least busy." />

      {!setupDone && (
        <Card className="mb-6 p-5">
          <h2 className="text-sm font-semibold tracking-tight">Getting started</h2>
          <ol className="mt-3 space-y-1">
            {steps.map((st, i) => (
              <li key={i}>
                <Tip content={st.hint} side="right">
                  <button onClick={st.action} className="flex w-full items-center gap-3 rounded-lg px-2 py-2 text-left text-sm transition-colors hover:bg-white/[0.04]">
                    {st.done ? <CheckCircle2 className="size-4 text-ok" /> : <Circle className="size-4 text-faint" />}
                    <span className={cn(st.done && 'text-faint line-through')}>{st.text}</span>
                  </button>
                </Tip>
              </li>
            ))}
          </ol>
        </Card>
      )}

      <Card className="overflow-hidden">
        <div className="flex flex-wrap items-end gap-x-10 gap-y-4 px-6 pt-6">
          <Tip content="Download speed of everything going through TwinTunnel, all networks added together.">
            <div>
              <div className="flex items-center gap-1.5 text-xs text-faint"><ArrowDown className="size-3.5" /> Combined download</div>
              <div className="mt-1 flex items-baseline gap-2">
                <span className="num text-5xl font-medium">{d.v}</span>
                <span className="text-sm text-muted">{d.u}</span>
              </div>
            </div>
          </Tip>
          <Metric icon={<ArrowUp className="size-3.5" />} label="Upload" value={u.v} unit={u.u} tip="Upload speed, all networks together." />
          <Metric label="Connections" value={String(conns)} unit="open" tip="Connections open right now. Each one goes over a single network; many connections are what get spread out." />
          <Metric label="Networks" value={`${usable.length}/${links.length}`} unit="up" tip="Networks that can carry traffic right now, out of all you've added." />
          <div className="ml-auto hidden flex-wrap items-center gap-3 pb-1 md:flex">
            {links.map((l) => (
              <span key={l.id} className="flex items-center gap-1.5 text-xs text-muted">
                <span className="size-2 rounded-full" style={{ background: l.color }} />
                {l.name}
              </span>
            ))}
          </div>
        </div>
        <div className="relative mt-4">
          <SpeedChart history={s.history} links={links} />
          {down + up === 0 && (
            <div className="pointer-events-none absolute inset-0 grid place-items-center text-xs text-faint">
              {usable.length ? 'Nothing is downloading right now' : 'Add a network to get started'}
            </div>
          )}
        </div>
      </Card>

      <div className="mt-6 grid items-start gap-6 lg:grid-cols-[1fr_340px]">
        <Card className="p-5">
          <div className="mb-3 flex items-center justify-between">
            <h2 className="flex items-center gap-2 text-sm font-semibold tracking-tight"><Network className="size-4 text-muted" /> Networks</h2>
            <Button size="sm" variant="ghost" onClick={() => go('networks')} tip="Add, pause or change networks."><Plus className="size-4" />Manage</Button>
          </div>
          {links.length === 0 ? (
            <p className="py-6 text-center text-sm text-faint">No networks yet.</p>
          ) : (
            <div className="space-y-3">
              {links.map((l) => {
                const share = down > 0 ? l.down / down : 0
                const r = rate(l.down)
                return (
                  <Tip key={l.id} content={stateText(l)} side="top">
                    <div className="flex items-center gap-3">
                      <StateDot link={l} />
                      <span className="w-40 truncate text-sm">{l.name}</span>
                      <span className="w-28 truncate text-xs text-faint">{l.vpn ? l.provider : 'No VPN'}</span>
                      <div className="h-1.5 flex-1 overflow-hidden rounded-full bg-white/[0.06]">
                        <div className="h-full rounded-full transition-[width] duration-700 ease-out" style={{ width: `${share * 100}%`, background: l.color }} />
                      </div>
                      <span className="num w-20 text-right text-xs text-muted">{r.v} {r.u}</span>
                    </div>
                  </Tip>
                )
              })}
            </div>
          )}
          {vpnCount === 0 && links.length > 0 && (
            <p className="mt-4 rounded-lg bg-amber-400/10 px-3 py-2 text-xs text-amber-200 ring-1 ring-inset ring-amber-400/20">None of your networks has a VPN tunnel, so traffic leaves with your real IP address.</p>
          )}
        </Card>

        <Card className="p-5">
          <h2 className="text-sm font-semibold tracking-tight">Recent activity</h2>
          <ul className="mt-3 space-y-2.5">
            {s.events.slice(-7).reverse().map((ev) => (
              <li key={ev.id} className="flex gap-2.5 text-xs leading-relaxed">
                <span className={cn('mt-1.5 size-1.5 shrink-0 rounded-full', ev.kind === 'up' ? 'bg-ok' : ev.kind === 'info' ? 'bg-faint' : 'bg-bad')} />
                <span className="text-muted">{ev.msg}</span>
                <span className="num ml-auto shrink-0 text-faint">{new Date(ev.at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}</span>
              </li>
            ))}
            {s.events.length === 0 && <li className="text-xs text-faint">Nothing yet.</li>}
          </ul>
          <div className="mt-5 flex gap-2">
            <Button size="sm" onClick={() => go('downloads')} tip="Paste a link or magnet, or open a .torrent file."><ArrowDownToLine className="size-4" />Download</Button>
            <Button size="sm" onClick={() => go('wholepc')} tip="Route every app on this PC through your networks and tunnels."><Monitor className="size-4" />Whole PC</Button>
          </div>
        </Card>
      </div>
    </>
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
