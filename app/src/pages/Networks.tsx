import { DirectRuleExceptions } from './Settings'
import { useState } from 'react'

import { Plus, ShieldAlert } from 'lucide-react'
import { call } from '../lib/api'
import { useAction, useStore } from '../lib/store'
import { Button, Card, Switch, Tip, inputCls } from '../components/ui'
import { PageHeader } from '../components/PageHeader'
import { NetworkCard } from '../components/NetworkCard'
import { AddNetworkDialog } from '../components/AddNetworkDialog'
import { SpeedTestCard } from '../components/SpeedTest'

export function Networks() {
  const { s } = useStore()
  const act = useAction()
  const [adding, setAdding] = useState(false)
  const [speed, setSpeed] = useState(1000)
  const [minutes, setMinutes] = useState(30)
  if (!s) return null
  const down = s.links.reduce((a, l) => a + l.down, 0)
  const anyVpn = s.links.some((l) => l.vpn)
  const anyDirect = s.links.some((l) => !l.vpn)
  const { temporarySpeed, temporarySpeedUntil } = s.settings
  const minutesLeft = temporarySpeedUntil ? Math.max(0, Math.ceil((temporarySpeedUntil - Date.now()) / 60_000)) : 0

  return (
    <>
      <PageHeader title="Networks" sub="For direct HTTP downloads, the operating system resolves DNS before TwinTunnel connects. DNS may use a different adapter from the one you selected. VPN downloads resolve names through the tunnel.">
        <Button variant="primary" onClick={() => setAdding(true)} tip="Add a connection (college Ethernet, phone tethering, Wi-Fi) with its own tunnel.">
          <Plus className="size-4" /> Add network
        </Button>
      </PageHeader>

      {!!s.links.length && <Card className="mb-5 flex flex-wrap items-center gap-2 p-4">
        <Tip content="Apply a preset to your configured networks."><select className="rounded bg-surface-2 p-2 text-sm" aria-label="Network preset" value="" onChange={event => {
          if (event.target.value) act(() => call('network_preset', { mode: event.target.value }), 'Network preset applied')
        }}>
          <option value="">Network presets</option>
          <option value="speed">Maximum speed</option><option value="save">Save mobile data</option>
          <option value="gaming">Gaming and calls</option><option value="wifi">Wi-Fi only</option>
        </select></Tip>
        <Tip content="Temporary download limit in KB/s."><input type="number" aria-label="Limit in KB/s" min={16} value={speed} onChange={event => setSpeed(event.target.valueAsNumber)} className={inputCls + ' max-w-24'} /></Tip>
        <Tip content="Choose when to restore normal download speed."><select className="rounded bg-surface-2 p-2 text-sm" aria-label="Limit duration" value={minutes} onChange={event => setMinutes(Number(event.target.value))}>
          {[15, 30, 60, 120].map(value => <option key={value} value={value}>{value} min</option>)}
        </select></Tip>
        <Button size="sm" disabled={!(speed >= 16)} tip="Limit combined download speed temporarily" onClick={() => act(() => call('temporary_speed', { minutes, limit: Math.round(speed * 1000) }))}>Apply temporary limit</Button>
        {!!temporarySpeed && minutesLeft > 0 && <>
          <span className="text-xs text-muted">Active limit {temporarySpeed / 1000} KB/s ({minutesLeft} min left)</span>
          <Button size="sm" tip="Restore the normal download speed now" onClick={() => act(() => call('temporary_speed', { minutes: 0 }))}>End limit</Button>
        </>}
      </Card>}
      {s.links.length > 0 && <SpeedTestCard links={s.links} vpnRequired={anyVpn && anyDirect && !s.settings.allowDirect} />}

      {anyVpn && anyDirect && (
        <Card className="mb-5 flex items-center gap-4 px-5 py-4">
          <ShieldAlert className="size-5 shrink-0 text-amber-300" />
          <div className="flex-1 text-sm">
            <div className="font-medium">Networks without a VPN</div>
            <div className="mt-0.5 text-xs leading-relaxed text-muted">
              {s.settings.allowDirect ? 'They are used alongside the tunnels. Their traffic shows your real address.' : 'Automatic routing uses VPN networks. Program rules can still use a network without a VPN.'}
            </div>
            <DirectRuleExceptions s={s} />
          </div>
          <Switch
            checked={s.settings.allowDirect}
            onCheckedChange={(v) => act(() => call('set_allow_direct', { on: v }))}
            label="Use networks without a VPN"
            tip="Control direct traffic for automatic routing. Program rules can allow it separately."
          />
        </Card>
      )}

      {s.links.length === 0 ? (
        <div>
          <Card className="flex flex-col items-center px-8 py-16 text-center">
            <div className="flex -space-x-2">
              <span className="size-10 rounded-full bg-[#60a5fa]/25 ring-2 ring-surface" />
              <span className="size-10 rounded-full bg-[#f472b6]/25 ring-2 ring-surface" />
            </div>
            <h3 className="mt-5 font-semibold tracking-tight">Add your first two networks</h3>
            <p className="mt-1.5 max-w-md text-sm leading-relaxed text-muted">
              For example college Ethernet and your phone over USB tethering, each with a free Cloudflare WARP tunnel. Close the WARP or Surfshark apps first: TwinTunnel runs its own tunnels.
            </p>
            <Button variant="primary" className="mt-6" onClick={() => setAdding(true)} tip="Pick a connection and a VPN for it.">
              <Plus className="size-4" /> Add network
            </Button>
          </Card>
        </div>
      ) : (
        <div className="grid gap-4 md:grid-cols-2">

            {s.links.map((l) => (
              <NetworkCard key={l.id} link={l} share={down > 0 ? l.down / down : 0} />
            ))}

        </div>
      )}
      <AddNetworkDialog open={adding} onOpenChange={setAdding} />
    </>
  )
}
