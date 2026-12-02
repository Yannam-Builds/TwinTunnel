import { useState } from 'react'
import { AnimatePresence, motion } from 'motion/react'
import { Plus, ShieldAlert } from 'lucide-react'
import { call } from '../lib/api'
import { useAction, useStore } from '../lib/store'
import { Button, Card, Switch } from '../components/ui'
import { PageHeader } from '../components/PageHeader'
import { NetworkCard } from '../components/NetworkCard'
import { AddNetworkDialog } from '../components/AddNetworkDialog'
import { SpeedTestCard } from '../components/SpeedTest'

export function Networks() {
  const { s } = useStore()
  const act = useAction()
  const [adding, setAdding] = useState(false)
  if (!s) return null
  const down = s.links.reduce((a, l) => a + l.down, 0)
  const anyVpn = s.links.some((l) => l.vpn)
  const anyDirect = s.links.some((l) => !l.vpn)

  return (
    <>
      <PageHeader title="Networks" sub="Each network is one connection on this PC with its own VPN tunnel. New connections go to whichever network is least busy, so downloads and torrents use all of them at once.">
        <Button variant="primary" onClick={() => setAdding(true)} tip="Add a connection (college Ethernet, phone tethering, Wi-Fi) with its own tunnel.">
          <Plus className="size-4" /> Add network
        </Button>
      </PageHeader>

      {s.links.length > 0 && <SpeedTestCard links={s.links} />}

      {anyVpn && anyDirect && (
        <Card className="mb-5 flex items-center gap-4 px-5 py-4">
          <ShieldAlert className="size-5 shrink-0 text-amber-300" />
          <div className="flex-1 text-sm">
            <div className="font-medium">Networks without a VPN</div>
            <div className="mt-0.5 text-xs leading-relaxed text-muted">
              {s.settings.allowDirect ? 'They are used alongside the tunnels. Their traffic shows your real address.' : 'They stay unused while you have VPN networks, so nothing leaves with your real address.'}
            </div>
          </div>
          <Switch
            checked={s.settings.allowDirect}
            onCheckedChange={(v) => act(() => call('set_allow_direct', { on: v }))}
            label="Use networks without a VPN"
            tip="On: networks without a VPN carry traffic too (faster, less private). Off: only tunnels are used."
          />
        </Card>
      )}

      {s.links.length === 0 ? (
        <motion.div initial={{ opacity: 0 }} animate={{ opacity: 1 }}>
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
        </motion.div>
      ) : (
        <div className="grid gap-4 md:grid-cols-2">
          <AnimatePresence mode="popLayout">
            {s.links.map((l) => (
              <NetworkCard key={l.id} link={l} share={down > 0 ? l.down / down : 0} />
            ))}
          </AnimatePresence>
        </div>
      )}
      <AddNetworkDialog open={adding} onOpenChange={setAdding} />
    </>
  )
}
