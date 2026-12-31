import { useEffect, useState } from 'react'
import { Cloud, FileUp, Globe, ShieldCheck } from 'lucide-react'
import type { Adapter } from '../lib/api'
import { call, pickText } from '../lib/api'
import { useAction, useStore } from '../lib/store'
import { AdapterIcon } from './NetworkCard'
import { Button, Dialog, Label, Spinner, Tip, cn, inputCls } from './ui'

type Mode = 'warp' | 'file' | 'direct'

const MODES: { id: Mode; title: string; sub: string; icon: typeof Cloud; tip: string }[] = [
  {
    id: 'warp',
    title: 'Free Cloudflare WARP',
    sub: 'One click. Makes a new free WARP account just for this network.',
    icon: Cloud,
    tip: 'TwinTunnel registers a free WARP account (like the 1.1.1.1 app does) and keeps its key. Each network gets its own account, which is what lets two tunnels run at once.',
  },
  {
    id: 'file',
    title: 'My VPN (WireGuard file)',
    sub: 'Surfshark, Proton, Mullvad, or a WARP file from wgcf.',
    icon: ShieldCheck,
    tip: 'Download a WireGuard config from your VPN provider’s website (manual setup → WireGuard) and open it here. Use a different config, with its own key, for each network.',
  },
  {
    id: 'direct',
    title: 'No VPN',
    sub: 'Use this network as it is, with your real address.',
    icon: Globe,
    tip: 'Traffic on this network is not encrypted by a VPN. While any network has a VPN, networks without one stay unused unless you allow them in Settings.',
  },
]

function guessName(a: Adapter) {
  if (a.kind === 'phone') return 'Phone tethering'
  if (a.kind === 'wifi') return 'Wi-Fi'
  return a.name.toLowerCase().startsWith('ethernet') ? 'College Ethernet' : a.name
}

export function AddNetworkDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const { s } = useStore()
  const act = useAction()
  const [adapter, setAdapter] = useState('')
  const [name, setName] = useState('')
  const [mode, setMode] = useState<Mode>('warp')
  const [conf, setConf] = useState('')
  const [busy, setBusy] = useState(false)
  const adapters = s?.adapters ?? []

  useEffect(() => {
    if (!open) return
    setConf('')
    setMode('warp')
    // the first connection not used yet; else the first one (the dialog then warns it's shared)
    const free = (s?.adapters ?? []).find((a) => !a.used) ?? s?.adapters[0]
    setAdapter(free?.name ?? '')
    setName(free ? guessName(free) : '')
    // only when the dialog opens: the state refreshes every second
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open])

  const chosen = adapters.find((a) => a.name === adapter)
  const confOk = /\[Interface\][\s\S]*PrivateKey[\s\S]*\[Peer\][\s\S]*Endpoint/i.test(conf)
  const ready = !!name.trim() && !!chosen && (mode !== 'file' || confOk) && !busy

  const openConf = () => act(async () => {
    const text = await pickText('WireGuard config', 'conf')
    if (text !== null) setConf(text)
  })

  async function submit(e: React.FormEvent) {
    e.preventDefault()
    if (!ready) return
    setBusy(true)
    const args = { name: name.trim(), adapter }
    const r =
      mode === 'warp'
        ? await act(() => call('warp_network', args), `Added ${args.name} with a free WARP tunnel`)
        : await act(() => call('add_network', { ...args, conf: mode === 'file' ? conf : null }), `Added ${args.name}`)
    setBusy(false)
    if (r) onOpenChange(false)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} dismissible={!busy} wide title="Add a network" description="Pick a connection on this PC and how its traffic should be protected. Each network gets its own tunnel; that is what lets several networks and a VPN work together.">
      <form onSubmit={submit} className="space-y-5">
        <div>
          <Label help="The physical connections TwinTunnel found. A phone shared over USB shows up as an extra Ethernet adapter (often called Remote NDIS).">Connection</Label>
          {s?.adapterScanStale && <p className="mb-2 text-xs text-amber-300">Waiting for the system to refresh the adapter list.</p>}
          {adapters.length === 0 && !s?.adapterScanStale && (
            <p className="rounded-xl bg-white/[0.03] px-4 py-3 text-sm text-faint ring-1 ring-inset ring-line">No connected adapters found. Plug in a cable or turn on USB tethering on your phone.</p>
          )}
          {adapters.length > 0 && (
            <div className="grid gap-2 sm:grid-cols-2">
              {adapters.map((a) => (
                <Tip key={a.name} content={`${a.description || a.name} · ${a.ipv4}${a.gateway ? '' : ' · no internet gateway'}${a.used ? ' · already used by a network' : ''}`}>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => {
                      setAdapter(a.name)
                      if (!name || adapters.some((x) => guessName(x) === name)) setName(guessName(a))
                    }}
                    className={cn(
                      'flex items-center gap-3 rounded-xl px-3 py-2.5 text-left ring-1 ring-inset transition-colors',
                      adapter === a.name ? 'bg-white/[0.08] ring-line-strong' : 'ring-line hover:bg-white/[0.04]',
                    )}
                  >
                    <AdapterIcon kind={a.kind} className="size-4 text-muted" />
                    <span className="min-w-0 flex-1">
                      <span className="block truncate text-sm">{a.name}</span>
                      <span className="num block truncate text-xs text-faint">{a.ipv4}{a.used && ' · in use'}</span>
                    </span>
                  </button>
                </Tip>
              ))}
            </div>
          )}
          {chosen?.used && <p className="mt-2 text-xs text-amber-300">Another network already uses this connection. Two networks on one connection share its line, so they add no speed.</p>}
        </div>

        <div>
          <Label help="A short name you'll recognise, like College Ethernet or Phone.">Name</Label>
          <Tip content="Name this network.">
            <input className={inputCls} value={name} disabled={busy} onChange={(e) => setName(e.target.value)} placeholder="College Ethernet" maxLength={40} />
          </Tip>
        </div>

        <div>
          <Label>Protection</Label>
          <div className="grid gap-2 sm:grid-cols-3">
            {MODES.map((m) => (
              <Tip key={m.id} content={m.tip}>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => setMode(m.id)}
                  className={cn(
                    'flex h-full flex-col items-start gap-1.5 rounded-xl px-3.5 py-3 text-left ring-1 ring-inset transition-colors',
                    mode === m.id ? 'bg-white/[0.08] ring-line-strong' : 'ring-line hover:bg-white/[0.04]',
                  )}
                >
                  <m.icon className={cn('size-4', m.id === 'direct' ? 'text-amber-300' : 'text-ok')} />
                  <span className="text-sm font-medium">{m.title}</span>
                  <span className="text-xs leading-relaxed text-faint">{m.sub}</span>
                </button>
              </Tip>
            ))}
          </div>
        </div>

        {mode === 'file' && (
          <div>
            <Label hint="drop a file or paste" help="A standard WireGuard .conf file. It starts with [Interface] and contains a PrivateKey and an [Peer] Endpoint.">WireGuard config</Label>
            <div className="relative" onDragOver={(e) => e.preventDefault()} onDrop={async (e) => { e.preventDefault(); const f = e.dataTransfer.files[0]; if (f && !busy) setConf(await f.text()) }}>
              <Tip content="Paste your WireGuard configuration here."><textarea
                className={cn(inputCls, 'num h-36 resize-none text-xs leading-relaxed')}
                value={conf}
                disabled={busy}
                onChange={(e) => setConf(e.target.value)}
                spellCheck={false}
                placeholder={'[Interface]\nPrivateKey = …\nAddress = …\n\n[Peer]\nPublicKey = …\nEndpoint = …'}
              /></Tip>
              <Button type="button" size="sm" className="absolute bottom-2.5 right-2.5" onClick={openConf} disabled={busy} tip="Choose a .conf file from your PC.">
                <FileUp className="size-3.5" /> Open .conf
              </Button>
            </div>
            {conf && !confOk && <p className="mt-1.5 text-xs text-amber-300">This doesn't look like a complete WireGuard config yet.</p>}
          </div>
        )}
        {mode === 'direct' && (
          <p className="rounded-xl bg-amber-400/10 px-3.5 py-3 text-xs leading-relaxed text-amber-200 ring-1 ring-inset ring-amber-400/20">
            Traffic on this network uses your real address. Websites, torrent peers and your network's admin can see it.
          </p>
        )}

        <div className="flex justify-end gap-2 pt-1">
          <Button type="button" variant="ghost" onClick={() => onOpenChange(false)} disabled={busy} tip={busy ? 'Wait for this network to be added.' : 'Close without adding a network.'}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={!ready} tip={busy ? 'Wait for this network to be added.' : !chosen ? 'Pick a connected adapter.' : !name.trim() ? 'Name this network first.' : mode === 'file' && !confOk ? 'Add a WireGuard config first.' : 'Add this network.'}>
            {busy ? <><Spinner /> {mode === 'warp' ? 'Creating WARP account…' : 'Connecting…'}</> : 'Add network'}
          </Button>
        </div>
      </form>
    </Dialog>
  )
}
