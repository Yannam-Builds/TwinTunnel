import { useState } from 'react'
import { Monitor, ShieldCheck, TriangleAlert } from 'lucide-react'
import { toast } from 'sonner'
import type { Page } from '../App'
import { call, elevate } from '../lib/api'
import { useStore } from '../lib/store'
import { Button, Card, Spinner, Switch, Tip, cn } from '../components/ui'
import { PageHeader } from '../components/PageHeader'

export function WholePc({ go }: { go: (p: Page) => void }) {
  const { s, refresh } = useStore()
  const [busy, setBusy] = useState(false)
  if (!s) return null
  const on = s.system.on
  const usable = s.links.filter((l) => l.usable).length

  async function toggle(v: boolean) {
    setBusy(true)
    try {
      const r = await call<{ ok?: boolean; needsAdmin?: boolean }>('system_wide', { on: v })
      if (r.needsAdmin) {
        toast('Windows will ask for permission. TwinTunnel restarts with administrator rights and turns this on.')
        await elevate()
      }
    } catch (e) {
      toast.error((e as Error).message)
    }
    setBusy(false)
    refresh()
  }

  return (
    <>
      <PageHeader title="Whole PC" sub="Send every app's traffic (browser, games, Steam, Windows Update) through your networks and their tunnels. Without this, only TwinTunnel's own downloads and apps set to use its proxy go through." />

      <Card className={cn('flex items-center gap-5 p-6 transition-colors', on && 'ring-ok/30')}>
        <div className={cn('grid size-12 shrink-0 place-items-center rounded-2xl', on ? 'bg-ok/15 text-ok' : 'bg-white/[0.05] text-muted')}>
          <Monitor className="size-6" />
        </div>
        <div className="flex-1">
          <div className="text-base font-semibold tracking-tight">{on ? 'Every app is routed through TwinTunnel' : 'Off'}</div>
          <div className="mt-1 text-sm text-muted">
            {on
              ? `Traffic is spread over ${usable} network${usable === 1 ? '' : 's'}, each inside its own tunnel.`
              : s.system.admin
                ? 'Switch on to route everything.'
                : 'Switching on needs administrator rights: Windows will ask once, then TwinTunnel restarts with them.'}
          </div>
        </div>
        {busy ? (
          <Spinner className="text-muted" />
        ) : (
          <Switch
            checked={on}
            onCheckedChange={toggle}
            label="Route the whole PC"
            disabled={!on && usable === 0}
            tip={!on && usable === 0 ? 'Add a network first.' : on ? 'Switch off: apps go back to using your connections directly.' : 'Switch on: every app goes through your networks and tunnels.'}
          />
        )}
      </Card>
      {s.system.error && <p className="mt-3 text-sm text-bad">{s.system.error}</p>}
      {!on && usable === 0 && (
        <p className="mt-3 text-sm text-amber-300">
          No network is up yet. <button className="underline underline-offset-2" onClick={() => go('networks')}>Add a network</button> first.
        </p>
      )}

      <div className="mt-6 grid gap-4 md:grid-cols-2">
        <Card className="p-5">
          <h2 className="flex items-center gap-2 text-sm font-semibold"><ShieldCheck className="size-4 text-ok" /> What it does</h2>
          <ul className="mt-3 space-y-2.5 text-sm leading-relaxed text-muted">
            <li>Adds a virtual network adapter called “TwinTunnel” and points the PC's traffic at it.</li>
            <li>Each new connection goes to the least busy network, inside that network's own tunnel.</li>
            <li>Name lookups (DNS) go through the tunnels too.</li>
            <li>Your real connections keep their settings. The change is undone when you switch off, and Windows forgets it at the next restart even if the app crashes.</li>
          </ul>
        </Card>
        <Card className="p-5">
          <h2 className="flex items-center gap-2 text-sm font-semibold"><TriangleAlert className="size-4 text-amber-300" /> Good to know</h2>
          <ul className="mt-3 space-y-2.5 text-sm leading-relaxed text-muted">
            <li>One single connection (a game, a video call) still uses one network at a time; many connections add up.</li>
            <li>Sites that check your address may ask you to log in again, since it changes between connections.</li>
            <li>Close other VPN apps (WARP, Surfshark) first. Two programs both trying to route everything get in each other's way.</li>
            <li>Devices on your local network (printers, the router page) are reached directly, not through the tunnels.</li>
          </ul>
          {!s.system.admin && s.system.platform === 'windows' && (
            <Tip content="Restart TwinTunnel with administrator rights now, without switching on.">
              <Button size="sm" className="mt-4" onClick={() => elevate().catch((e) => toast.error(e.message))}>Restart as administrator</Button>
            </Tip>
          )}
        </Card>
      </div>
    </>
  )
}
