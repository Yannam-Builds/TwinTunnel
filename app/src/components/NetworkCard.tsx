import { useState } from 'react'

import { ArrowDown, ArrowUp, Cable, Download, Gauge, Globe, LifeBuoy, MoreHorizontal, Pencil, ShieldCheck, SlidersHorizontal, Smartphone, Trash2, Wifi } from 'lucide-react'
import { toast } from 'sonner'
import type { AdapterKind, Link } from '../lib/api'
import { bytes, call, gb, PALETTE, rate, saveText } from '../lib/api'
import { useAction, useStore } from '../lib/store'
import { Button, Card, Confirm, Dialog, IconButton, Label, Menu, Switch, Tip, cn, inputCls } from './ui'
import { NetworkSettingsDialog, resetText } from './NetworkSettings'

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
    case 'capped':
      return l.budget?.broken
        ? 'Its usage records couldn’t be read, so its connection is blocked until you reset the counter in its settings.'
        : `Its connection used up its data limit. Nothing goes over it until ${l.budget ? resetText(l.budget.nextReset) : 'the reset'}, or until you raise the limit.`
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
  capped: 'Data limit reached',
  error: 'Problem',
}

const COLOR_NAMES = ['Blue', 'Pink', 'Green', 'Yellow', 'Purple', 'Orange']

export function StateDot({ link }: { link: Link }) {
  const k = link.state.kind
  const color = k === 'up' ? 'bg-ok' : k === 'connecting' || k === 'no_internet' ? 'bg-amber-300' : k === 'paused' ? 'bg-faint' : 'bg-bad'
  return <span className={cn('size-2 shrink-0 rounded-full', color)} />
}

export function NetworkCard({ link, share }: { link: Link; share: number }) {
  const act = useAction()
  const { s: st } = useStore()
  const [removing, setRemoving] = useState(false)
  const [renaming, setRenaming] = useState(false)
  const [editing, setEditing] = useState(false)
  const backupBusy = link.priority === 'backup' && !!st?.backupInUse && link.usable
  const directBlocked = link.enabled && !!link.adapterIp && !link.vpn && st && !st.settings.allowDirect && st.links.some((l) => l.vpn) && !st.apps.some((a) => a.enabled && a.networks.includes(link.id))
  const [name, setName] = useState(link.name)
  const d = rate(link.down)
  const u = rate(link.up)
  const patch = (p: Record<string, unknown>) => act(() => call('update_network', { id: link.id, ...p }))

  async function exportConf() {
    const r = await act(() => call<{ conf: string }>('export_conf', { id: link.id }))
    if (!r) return
    const saved = await act(() => saveText(`${link.name.replace(/[<>:"/\\|?*]/g, '-')}.conf`, 'WireGuard config', 'conf', r.conf))
    if (saved) toast.success('Config saved')
  }

  async function remove() {
    const r = await act(() => call<{ warning: string | null }>('remove_network', { id: link.id }))
    if (r?.warning) toast.error(r.warning)
    else if (r) toast.success(`Removed ${link.name}`)
  }

  return (
    <div>
      <Card className={cn('relative overflow-hidden p-5 transition-opacity duration-200', !link.enabled && 'opacity-55')}>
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
            tip={link.enabled ? link.vpn ? 'Switch off to pause this network and interrupt its open VPN connections.' : 'Switch off to pause new connections. Open connections can finish.' : 'Paused. Switch on to use this network again.'}
          />
          <Menu.Root>
            <Menu.Trigger asChild>
              <IconButton tip="More options for this network"><MoreHorizontal className="size-4" /></IconButton>
            </Menu.Trigger>
            <Menu.Content>
              <Menu.Item onSelect={() => setEditing(true)} tip="Main or backup, a monthly data limit, speed limits, hotspot battery saving.">
                <SlidersHorizontal className="size-4" /> Settings…
              </Menu.Item>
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
              <Menu.RadioGroup value={link.color} onValueChange={(color) => patch({ color })} className="flex gap-1.5 px-2.5 pb-2 pt-0.5">
                {PALETTE.map((c, i) => (
                  <Menu.RadioItem key={c} value={c} textValue={COLOR_NAMES[i]} aria-label={COLOR_NAMES[i]} tip={`Use ${COLOR_NAMES[i].toLowerCase()} for this network in charts and lists.`} className={cn('size-5 rounded-full ring-offset-2 ring-offset-surface-2 transition-transform active:scale-90', link.color === c && 'ring-2 ring-white/70')} style={{ background: c }} />
                ))}
              </Menu.RadioGroup>
              {link.vpn && (
                <>
                  <Menu.Sep />
                  <Menu.Item onSelect={exportConf} tip="Save this network's WireGuard config as a file. It contains a private key: keep it to yourself.">
                    <Download className="size-4" /> Export WireGuard config
                  </Menu.Item>
                </>
              )}
              <Menu.Sep />
              {(link.enabledInSettings ? link.temporarilyPaused ? [0] : [15, 60] : []).map(minutes => <Menu.Item key={minutes} onSelect={() => act(() => call('temporary_pause', { id: link.id, minutes }))} tip={minutes ? link.vpn ? 'Interrupt open VPN connections and pause this network until the timer ends.' : 'Pause new connections until the timer ends.' : 'End the temporary pause now.'}>
                {minutes ? 'Pause for ' + minutes + ' min' : 'End temporary pause'}
              </Menu.Item>)}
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
          {link.priority === 'backup' && (
            <Tip content={backupBusy ? 'Backup, carrying traffic now: no main network can.' : 'Backup: stands by, and carries traffic only while no main network can.'}>
              <span className={cn('inline-flex items-center gap-1.5 rounded-full px-2 py-1 font-medium', backupBusy ? 'bg-amber-300/10 text-amber-200' : 'bg-white/[0.05] text-muted')}>
                <LifeBuoy className="size-3.5" /> {backupBusy ? 'Backup in use' : 'Backup'}
              </span>
            </Tip>
          )}
          {(link.downMbps || link.upMbps) && (
            <Tip content={`Speed limit: ${link.downMbps ? `${link.downMbps} Mbit/s down` : 'no download limit'}, ${link.upMbps ? `${link.upMbps} Mbit/s up` : 'no upload limit'}. Change it in this network's settings.`}>
              <span className="num inline-flex items-center gap-1.5 rounded-full bg-white/[0.05] px-2 py-1 text-muted">
                <Gauge className="size-3.5" />
                {link.downMbps ? `↓${link.downMbps}` : ''}{link.downMbps && link.upMbps ? ' ' : ''}{link.upMbps ? `↑${link.upMbps}` : ''}
              </span>
            </Tip>
          )}
          <Tip content={directBlocked ? 'Direct traffic is off while VPN networks are configured.' : stateText(link)}>
            <span className="inline-flex items-center gap-1.5 text-muted">
              <StateDot link={link} />
              {directBlocked ? 'VPN required' : LABEL[link.state.kind]}
            </span>
          </Tip>
        </div>
        {link.state.kind === 'error' && <p className="mt-2 line-clamp-2 text-xs text-bad">{link.state.detail}</p>}

        <div className="mt-5 grid grid-cols-3 gap-3">
          <Stat icon={<ArrowDown className="size-3.5" />} label="Download" value={d.v} unit={d.u} tip="Download speed through this network right now." />
          <Stat icon={<ArrowUp className="size-3.5" />} label="Upload" value={u.v} unit={u.u} tip="Upload speed through this network right now." />
          <Stat label="Connections" value={String(link.active)} unit={`${link.total} total`} tip="Connections open through this network now, and how many it has carried in total." />
        </div>
        {link.budget?.limit && <BudgetBar link={link} />}
        <Tip content={`This network delivered ${Math.round(share * 100)}% of the current download speed. ${bytes(link.downTotal)} received since the app started.`}>
          <div className="mt-4">
            <div className="mb-1.5 flex justify-between text-[11px] text-faint">
              <span>Share of combined speed</span>
              <span className="num">{Math.round(share * 100)}% · {bytes(link.downTotal)}</span>
            </div>
            <div className="h-1 overflow-hidden rounded-full bg-white/[0.06]">
              <div className="h-full origin-left rounded-full transition-transform duration-150 ease-out" style={{ transform: `scaleX(${share})`, background: link.color }} />
            </div>
          </div>
        </Tip>
      </Card>

      <Confirm
        open={removing}
        onOpenChange={setRemoving}
        title={`Remove ${link.name}?`}
        body={link.vpn ? 'TwinTunnel will stop this tunnel and delete its local WireGuard config. For WARP networks, this removes TwinTunnel’s access to the WARP account.' : 'This network will no longer be used.'}
        confirm="Remove"
        confirmTip="Remove this network from TwinTunnel."
        onConfirm={remove}
      />
      <NetworkSettingsDialog link={link} open={editing} onOpenChange={setEditing} />
      <Dialog open={renaming} onOpenChange={setRenaming} title="Rename network">
        <form
          onSubmit={async (e) => {
            e.preventDefault()
            if (await patch({ name })) setRenaming(false)
          }}
          className="space-y-4"
        >
          <div>
            <Label>Name</Label>
            <Tip content="Enter a new name for this network.">
              <input className={inputCls} value={name} onChange={(e) => setName(e.target.value)} maxLength={40} autoFocus />
            </Tip>
          </div>
          <div className="flex justify-end gap-2">
            <Button type="button" variant="ghost" onClick={() => setRenaming(false)} tip="Close without renaming.">Cancel</Button>
            <Button type="submit" variant="primary" disabled={!name.trim()} tip="Save the new network name.">Save</Button>
          </div>
        </form>
      </Dialog>
    </div>
  )
}

/** This month's use of the connection's data limit. */
function BudgetBar({ link }: { link: Link }) {
  const b = link.budget!
  const limit = b.limit!
  const frac = Math.min(1, b.used / limit)
  const tone = b.blocked ? 'bg-bad' : frac >= 0.8 ? 'bg-amber-300' : 'bg-fg/70'
  const tip = b.broken
    ? 'The usage records couldn’t be read, so this connection is blocked until you reset its counter (network settings).'
    : `${gb(b.used)} of ${gb(limit)} GB used since the ${b.resetDay === 1 ? '1st' : `reset on day ${b.resetDay}`}. Starts over on ${resetText(b.nextReset)}.${b.shared > 1 ? ` Shared by the ${b.shared} networks on this connection.` : ''} Counts TwinTunnel’s own traffic only.`
  return (
    <Tip content={tip}>
      <div className="mt-4">
        <div className="mb-1.5 flex justify-between text-[11px] text-faint">
          <span>{b.blocked ? (b.broken ? 'Blocked: usage records unreadable' : `Limit reached · resets ${resetText(b.nextReset)}`) : 'Data this month'}</span>
          <span className="num">{gb(b.used)} / {gb(limit)} GB</span>
        </div>
        <div className="h-1 overflow-hidden rounded-full bg-white/[0.06]">
          <div className={cn('h-full origin-left rounded-full transition-transform duration-150 ease-out', tone)} style={{ transform: `scaleX(${frac})` }} />
        </div>
      </div>
    </Tip>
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
