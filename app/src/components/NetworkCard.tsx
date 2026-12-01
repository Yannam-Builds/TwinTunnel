import { useState } from 'react'
import { motion } from 'motion/react'
import { ArrowDown, ArrowUp, Cable, Download, Globe, MoreHorizontal, Pencil, ShieldCheck, Smartphone, Trash2, Wifi } from 'lucide-react'
import type { AdapterKind, Link } from '../lib/api'
import { bytes, call, PALETTE, rate } from '../lib/api'
import { useAction } from '../lib/store'
import { Button, Card, Confirm, Dialog, IconButton, Label, Menu, Switch, Tip, cn, inputCls } from './ui'

export function AdapterIcon({ kind, className = 'size-4' }: { kind: AdapterKind | null; className?: string }) {
  if (kind === 'phone') return <Smartphone className={className} />
  if (kind === 'wifi') return <Wifi className={className} />
  return <Cable className={className} />
}

export function stateText(l: Link): string {
  switch (l.state.kind) {
    case 'paused':
      return 'Paused: this network carries no traffic until you switch it back on.'
    case 'no_adapter':
      return `"${l.adapter}" isn't connected. Plug in the cable or turn on USB tethering.`
    case 'connecting':
      return l.vpn ? 'Connecting the VPN tunnel. This usually takes a few seconds.' : 'Checking the connection…'
    case 'up':
      return l.vpn ? `Tunnel connected${l.handshakeAgeSec != null ? `, last handshake ${l.handshakeAgeSec}s ago` : ''}. Traffic on this network leaves with the VPN's address.` : 'Connected. Traffic on this network uses your real address.'
    case 'no_internet':
      return 'Connected, but a test connection through it failed. It is used only if no other network works.'
    case 'error':
      return `Problem: ${l.state.detail ?? 'unknown'}`
  }
}

const LABEL: Record<Link['state']['kind'], string> = {
  paused: 'Paused',
  no_adapter: 'Not connected',
  connecting: 'Connecting',
  up: 'Connected',
  no_internet: 'No internet',
  error: 'Problem',
}

export function StateDot({ link }: { link: Link }) {
  const k = link.state.kind
  const color = k === 'up' ? 'bg-ok' : k === 'connecting' || k === 'no_internet' ? 'bg-amber-300' : k === 'paused' ? 'bg-faint' : 'bg-bad'
  return <span className={cn('size-2 shrink-0 rounded-full', color)} style={k === 'up' ? { animation: 'pulse-dot 2.4s ease-in-out infinite' } : undefined} />
}

export function NetworkCard({ link, share }: { link: Link; share: number }) {
  const act = useAction()
  const [removing, setRemoving] = useState(false)
  const [renaming, setRenaming] = useState(false)
  const [name, setName] = useState(link.name)
  const d = rate(link.down)
  const u = rate(link.up)
  const patch = (p: Record<string, unknown>) => act(() => call('update_network', { id: link.id, ...p }))

  async function exportConf() {
    const r = await act(() => call<{ conf: string }>('export_conf', { id: link.id }))
    if (!r) return
    const a = document.createElement('a')
    a.href = URL.createObjectURL(new Blob([r.conf], { type: 'text/plain' }))
    a.download = `${link.name}.conf`
    a.click()
  }

  return (
    <motion.div layout initial={{ opacity: 0, y: 8 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, scale: 0.97 }} transition={{ duration: 0.22, ease: [0.23, 1, 0.32, 1] }}>
      <Card className={cn('relative overflow-hidden p-5 transition-opacity duration-200', !link.enabled && 'opacity-55')}>
        <div className="absolute inset-y-0 left-0 w-[3px]" style={{ background: link.color }} />
        <div className="flex items-start gap-3">
          <Tip content={`Adapter "${link.adapter}"${link.adapterIp ? ` (${link.adapterIp})` : ''}`}>
            <div className="grid size-9 shrink-0 place-items-center rounded-xl" style={{ background: link.color + '22', color: link.color }}>
              <AdapterIcon kind={link.adapterKind} />
            </div>
          </Tip>
          <div className="min-w-0 flex-1">
            <div className="truncate font-semibold tracking-tight">{link.name}</div>
            <div className="mt-0.5 truncate text-xs text-faint">
              {link.adapter}
              {link.adapterIp && <span className="num"> · {link.adapterIp}</span>}
            </div>
          </div>
          <Switch
            checked={link.enabled}
            onCheckedChange={(v) => patch({ enabled: v })}
            label={`Use ${link.name}`}
            tip={link.enabled ? 'On: new connections may use this network. Switch off to pause it (open connections finish).' : 'Paused. Switch on to use this network again.'}
          />
          <Menu.Root>
            <Menu.Trigger asChild>
              <IconButton tip="More options for this network"><MoreHorizontal className="size-4" /></IconButton>
            </Menu.Trigger>
            <Menu.Content>
              <Menu.Item onSelect={() => { setName(link.name); setRenaming(true) }} tip="Give this network another name.">
                <Pencil className="size-4" /> Rename
              </Menu.Item>
              <Menu.Sep />
              <Menu.Label>Share of new connections</Menu.Label>
              {[0.5, 1, 2, 3].map((w) => (
                <Menu.Item key={w} onSelect={() => patch({ weight: w })} tip={w === 1 ? 'Same share as the others.' : w < 1 ? 'Half the share: for a slow or metered network.' : `${w} times the share: for a network that is ${w} times faster.`}>
                  <span className="num w-8">{w}×</span>
                  <span className="text-muted">{w === 1 ? 'Equal' : w < 1 ? 'Less' : 'More'}</span>
                  {link.weight === w && <span className="ml-auto size-1.5 rounded-full bg-fg" />}
                </Menu.Item>
              ))}
              <Menu.Sep />
              <Menu.Label>Color</Menu.Label>
              <div className="flex gap-1.5 px-2.5 pb-2 pt-0.5">
                {PALETTE.map((c) => (
                  <Tip key={c} content="Use this color for the network in charts and lists.">
                    <button aria-label={`Color ${c}`} onClick={() => patch({ color: c })} className={cn('size-5 rounded-full ring-offset-2 ring-offset-surface-2 transition-transform active:scale-90', link.color === c && 'ring-2 ring-white/70')} style={{ background: c }} />
                  </Tip>
                ))}
              </div>
              {link.vpn && (
                <>
                  <Menu.Sep />
                  <Menu.Item onSelect={exportConf} tip="Save this network's WireGuard config as a file. It contains a private key: keep it to yourself.">
                    <Download className="size-4" /> Export WireGuard config
                  </Menu.Item>
                </>
              )}
              <Menu.Sep />
              <Menu.Item className="text-bad" onSelect={() => setRemoving(true)} tip="Remove this network and its tunnel.">
                <Trash2 className="size-4" /> Remove
              </Menu.Item>
            </Menu.Content>
          </Menu.Root>
        </div>

        <div className="mt-4 flex flex-wrap items-center gap-2 text-xs">
          <Tip content={link.vpn ? `This network's traffic goes inside its own ${link.provider} tunnel${link.endpoint ? ` (server ${link.endpoint})` : ''}.` : 'No VPN: traffic on this network uses your real address.'}>
            <span className={cn('inline-flex items-center gap-1.5 rounded-full bg-white/[0.05] px-2 py-1 font-medium', link.vpn ? 'text-fg' : 'text-amber-200')}>
              {link.vpn ? <ShieldCheck className="size-3.5" /> : <Globe className="size-3.5" />}
              {link.vpn ? link.provider : 'No VPN'}
            </span>
          </Tip>
          <Tip content={stateText(link)}>
            <span className="inline-flex items-center gap-1.5 text-muted">
              <StateDot link={link} />
              {LABEL[link.state.kind]}
            </span>
          </Tip>
        </div>
        {link.state.kind === 'error' && <p className="mt-2 line-clamp-2 text-xs text-bad">{link.state.detail}</p>}

        <div className="mt-5 grid grid-cols-3 gap-3">
          <Stat icon={<ArrowDown className="size-3.5" />} label="Download" value={d.v} unit={d.u} tip="Download speed through this network right now." />
          <Stat icon={<ArrowUp className="size-3.5" />} label="Upload" value={u.v} unit={u.u} tip="Upload speed through this network right now." />
          <Stat label="Connections" value={String(link.active)} unit={`${link.total} total`} tip="Connections open through this network now, and how many it has carried in total." />
        </div>
        <Tip content={`This network delivered ${Math.round(share * 100)}% of the current download speed. ${bytes(link.downTotal)} received since the app started.`}>
          <div className="mt-4">
            <div className="mb-1.5 flex justify-between text-[11px] text-faint">
              <span>Share of combined speed</span>
              <span className="num">{Math.round(share * 100)}% · {bytes(link.downTotal)}</span>
            </div>
            <div className="h-1 overflow-hidden rounded-full bg-white/[0.06]">
              <div className="h-full rounded-full transition-[width] duration-700 ease-out" style={{ width: `${share * 100}%`, background: link.color }} />
            </div>
          </div>
        </Tip>
      </Card>

      <Confirm
        open={removing}
        onOpenChange={setRemoving}
        title={`Remove ${link.name}?`}
        body={link.vpn ? 'Its tunnel stops and its WireGuard config is deleted from TwinTunnel. If you made it with the WARP button, that WARP account is gone with it.' : 'This network will no longer be used.'}
        confirm="Remove"
        onConfirm={() => act(() => call('remove_network', { id: link.id }), `Removed ${link.name}`)}
      />
      <Dialog open={renaming} onOpenChange={setRenaming} title="Rename network">
        <form
          onSubmit={async (e) => {
            e.preventDefault()
            await patch({ name })
            setRenaming(false)
          }}
          className="space-y-4"
        >
          <div>
            <Label>Name</Label>
            <input className={inputCls} value={name} onChange={(e) => setName(e.target.value)} maxLength={40} autoFocus />
          </div>
          <div className="flex justify-end gap-2">
            <Button type="button" variant="ghost" onClick={() => setRenaming(false)}>Cancel</Button>
            <Button type="submit" variant="primary" disabled={!name.trim()}>Save</Button>
          </div>
        </form>
      </Dialog>
    </motion.div>
  )
}

function Stat({ icon, label, value, unit, tip }: { icon?: React.ReactNode; label: string; value: string; unit: string; tip: string }) {
  return (
    <Tip content={tip}>
      <div>
        <div className="flex items-center gap-1 text-[11px] text-faint">{icon}{label}</div>
        <div className="mt-1 flex items-baseline gap-1">
          <span className="num text-lg font-medium">{value}</span>
          <span className="text-[11px] text-faint">{unit}</span>
        </div>
      </div>
    </Tip>
  )
}
