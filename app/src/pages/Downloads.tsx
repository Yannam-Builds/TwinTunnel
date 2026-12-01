import { useRef, useState } from 'react'
import { AnimatePresence, motion } from 'motion/react'
import { ArrowDownToLine, ArrowUpFromLine, Check, ChevronDown, FileUp, FolderOpen, Link2, ListTree, Magnet, Pause, Play, Square, Trash2, Users, Zap } from 'lucide-react'
import type { Page } from '../App'
import type { Download, Link } from '../lib/api'
import { bytes, call, duration, rate, reveal } from '../lib/api'
import { useAction, useStore } from '../lib/store'
import { Button, Card, Checkbox, Confirm, IconButton, Popover, Spinner, Tip, cn, inputCls } from '../components/ui'
import { PageHeader } from '../components/PageHeader'
import { TorrentDetails, useChooseFiles } from '../components/TorrentDialogs'

export function Downloads({ go }: { go: (p: Page) => void }) {
  const { s } = useStore()
  const act = useAction()
  const [source, setSource] = useState('')
  const [picked, setPicked] = useState<string[]>([]) // empty = every network
  const [busy, setBusy] = useState(false)
  const fileRef = useRef<HTMLInputElement>(null)
  const choose = useChooseFiles()
  if (!s) return null
  const usable = s.links.filter((l) => l.usable)

  async function add(e: React.FormEvent) {
    e.preventDefault()
    if (!source.trim()) return
    setBusy(true)
    // torrents are added paused, so their files can be picked before anything downloads
    const torrent = source.trim().startsWith('magnet:')
    const r = await act(() => call<{ id: string }>('add_download', { source: source.trim(), networks: picked, paused: torrent }))
    setBusy(false)
    if (r) {
      setSource('')
      if (torrent) choose(r.id)
    }
  }

  async function openTorrent(f: File) {
    setBusy(true)
    const buf = new Uint8Array(await f.arrayBuffer())
    let bin = ''
    for (let i = 0; i < buf.length; i += 0x8000) bin += String.fromCharCode(...buf.subarray(i, i + 0x8000))
    const r = await act(() => call<{ id: string }>('add_torrent_file', { name: f.name, data: btoa(bin), paused: true }))
    setBusy(false)
    if (r) choose(r.id)
  }

  return (
    <>
      <PageHeader title="Downloads" sub="Files are cut into pieces that download over your networks at the same time; torrents spread their peers across the tunnels. Everything goes through the VPNs, trackers included." />

      <Card className="p-4">
        <form onSubmit={add} className="flex items-center gap-2">
          <div className="relative min-w-0 flex-1">
            <Link2 className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-faint" />
            <input
              className={cn(inputCls, 'pl-9')}
              value={source}
              onChange={(e) => setSource(e.target.value)}
              placeholder="Paste a download link or a magnet link"
              onDragOver={(e) => e.preventDefault()}
              onDrop={(e) => { e.preventDefault(); const f = e.dataTransfer.files[0]; if (f?.name.endsWith('.torrent')) openTorrent(f) }}
            />
          </div>
          <NetworkPicker links={usable} picked={picked} onChange={setPicked} />
          <Button type="button" onClick={() => fileRef.current?.click()} tip="Open a .torrent file from your PC. You can also drop it on the link box.">
            <FileUp className="size-4" /> .torrent
          </Button>
          <input ref={fileRef} type="file" accept=".torrent,application/x-bittorrent" hidden onChange={(e) => { const f = e.target.files?.[0]; if (f) openTorrent(f); e.target.value = '' }} />
          <Button type="submit" variant="primary" disabled={!source.trim() || busy || usable.length === 0} tip={usable.length === 0 ? 'No network is up yet. Add one on the Networks page.' : 'Add it. For a magnet link this first fetches the torrent’s file list (it can take a moment), then lets you pick which files to download.'}>
            {busy ? <Spinner /> : <ArrowDownToLine className="size-4" />} Download
          </Button>
        </form>
        {usable.length === 0 && (
          <p className="mt-3 text-xs text-amber-300">
            No network is up. <button className="underline underline-offset-2" onClick={() => go('networks')}>Add or switch on a network</button> first.
          </p>
        )}
        <p className="mt-3 text-xs text-faint">
          Saving to <span className="num text-muted">{s.settings.downloadDir}</span>. Change it in Settings.
        </p>
      </Card>

      <div className="mt-6 space-y-3">
        <AnimatePresence initial={false}>
          {s.downloads.map((d) => (
            <motion.div key={d.id} layout initial={{ opacity: 0, y: 6 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, height: 0 }} transition={{ duration: 0.2, ease: [0.23, 1, 0.32, 1] }}>
              <DownloadRow d={d} links={s.links} />
            </motion.div>
          ))}
        </AnimatePresence>
        {s.downloads.length === 0 && (
          <Card className="flex flex-col items-center px-8 py-14 text-center">
            <ArrowDownToLine className="size-6 text-faint" />
            <p className="mt-3 text-sm text-muted">No downloads yet.</p>
            <p className="mt-1 max-w-sm text-xs leading-relaxed text-faint">One large file goes faster only if the server lets it be downloaded in pieces; most do. Torrents get faster with more peers.</p>
          </Card>
        )}
      </div>
    </>
  )
}

function NetworkPicker({ links, picked, onChange }: { links: Link[]; picked: string[]; onChange: (p: string[]) => void }) {
  const all = picked.length === 0
  const label = all ? 'All networks' : picked.length === 1 ? links.find((l) => l.id === picked[0])?.name ?? '1 network' : `${picked.length} networks`
  return (
    <Popover.Root>
      <Tip content="Which networks this download may use. All networks is fastest; pick one to keep a download off a metered phone connection, for example.">
        <Popover.Trigger asChild>
          <button type="button" className="flex h-9 shrink-0 items-center gap-2 whitespace-nowrap rounded-lg bg-white/[0.04] px-3 text-sm text-fg ring-1 ring-inset ring-line transition-colors hover:bg-white/[0.07]">
            {label} <ChevronDown className="size-4 text-faint" />
          </button>
        </Popover.Trigger>
      </Tip>
      <Popover.Content align="end" className="w-64">
        <button type="button" onClick={() => onChange([])} className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-sm hover:bg-white/[0.06]">
          <span className="grid size-4 place-items-center">{all && <Check className="size-3.5" />}</span> All networks
        </button>
        <div className="my-1 h-px bg-line" />
        {links.length === 0 && <p className="px-2.5 py-2 text-xs text-faint">No network is up.</p>}
        {links.map((l) => (
          <label key={l.id} className="flex cursor-default items-center gap-2.5 rounded-lg px-2.5 py-2 text-sm hover:bg-white/[0.06]">
            <Checkbox
              checked={!all && picked.includes(l.id)}
              onCheckedChange={(v) => onChange(v ? [...picked, l.id] : picked.filter((x) => x !== l.id))}
              label={`Use ${l.name}`}
            />
            <span className="size-2 rounded-full" style={{ background: l.color }} />
            <span className="truncate">{l.name}</span>
          </label>
        ))}
      </Popover.Content>
    </Popover.Root>
  )
}

const STATUS: Record<Download['status'], { label: string; cls: string; tip: string }> = {
  queued: { label: 'Waiting', cls: 'text-muted', tip: 'Waiting for its turn: only a few torrents download at once (Settings → Torrents).' },
  seeding: { label: 'Sharing', cls: 'text-sky-300', tip: 'Finished. Still sending pieces to other peers, like any torrent app. Stop it with the square button.' },
  running: { label: 'Downloading', cls: 'text-ok', tip: 'Downloading over your networks.' },
  paused: { label: 'Paused', cls: 'text-faint', tip: 'Paused. Press play to continue where it stopped.' },
  done: { label: 'Done', cls: 'text-ok', tip: 'Finished and saved.' },
  failed: { label: 'Failed', cls: 'text-bad', tip: 'Stopped with an error. Press play to try again; finished pieces are kept.' },
}

function DownloadRow({ d, links }: { d: Download; links: Link[] }) {
  const act = useAction()
  const [removing, setRemoving] = useState(false)
  const [deleteFiles, setDeleteFiles] = useState(false)
  const [details, setDetails] = useState(false)
  const up = rate(d.up_rate)
  const pct = d.total ? Math.min(100, (d.done / d.total) * 100) : 0
  const r = rate(d.rate)
  const st = STATUS[d.status]
  const parts = Object.entries(d.per_link).filter(([, n]) => n > 0)
  const partsTotal = parts.reduce((a, [, n]) => a + n, 0)
  const nameOf = (id: string) => links.find((l) => l.id === id)?.name ?? 'Removed network'
  const colorOf = (id: string) => links.find((l) => l.id === id)?.color ?? '#71717a'

  return (
    <Card className="p-4">
      <div className="flex items-start gap-3">
        <Tip content={d.kind === 'torrent' ? 'Torrent: its peers are spread across your tunnels.' : d.ranges ? 'File split into pieces over your networks.' : 'This server only allows one stream, so the file comes over one network.'}>
          <div className="grid size-9 shrink-0 place-items-center rounded-xl bg-white/[0.05] text-muted">
            {d.kind === 'torrent' ? <Magnet className="size-4" /> : <ArrowDownToLine className="size-4" />}
          </div>
        </Tip>
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            {d.kind === 'torrent' ? (
              <Tip content="Show its files, peers, trackers and limits.">
                <button type="button" onClick={() => setDetails(true)} className="truncate text-left font-medium hover:underline hover:underline-offset-2">{d.name}</button>
              </Tip>
            ) : (
              <Tip content={d.source}>
                <span className="truncate font-medium">{d.name}</span>
              </Tip>
            )}
          </div>
          <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-faint">
            <Tip content={st.tip}><span className={st.cls}>{st.label}{d.status === 'queued' && d.queue_pos ? ` · #${d.queue_pos}` : ''}</span></Tip>
            <span className="num">{bytes(d.done)}{d.total ? ` of ${bytes(d.total)}` : ''}</span>
            {d.status === 'running' && <span className="num text-muted">{r.v} {r.u}</span>}
            {d.status === 'running' && d.eta_sec != null && <Tip content="Time left at the current speed."><span className="num">{duration(d.eta_sec)} left</span></Tip>}
            {d.kind === 'torrent' && (d.status === 'running' || d.status === 'seeding') && d.up_rate > 0 && (
              <Tip content="Sending to other peers right now."><span className="num flex items-center gap-1"><ArrowUpFromLine className="size-3" />{up.v} {up.u}</span></Tip>
            )}
            {d.kind === 'torrent' && d.uploaded > 0 && (
              <Tip content={`Shared ${bytes(d.uploaded)} in total. Ratio is shared ÷ size.`}><span className="num">ratio {d.ratio.toFixed(2)}</span></Tip>
            )}
            {d.kind === 'torrent' && (d.down_limit > 0 || d.up_limit > 0) && (
              <Tip content={`This torrent has its own speed limit: ${d.down_limit ? rate(d.down_limit).v + ' ' + rate(d.down_limit).u + ' down' : 'no download limit'}, ${d.up_limit ? rate(d.up_limit).v + ' ' + rate(d.up_limit).u + ' up' : 'no upload limit'}.`}><span className="text-amber-300/80">limited</span></Tip>
            )}
            {d.kind === 'torrent' && (d.status === 'running' || d.status === 'seeding') && (
              <Tip content="Peers connected right now, spread across your tunnels."><span className="num flex items-center gap-1"><Users className="size-3" />{d.peers}</span></Tip>
            )}
          </div>
        </div>
        <div className="flex items-center gap-0.5">
          {d.status === 'queued' && (
            <IconButton tip="Start now, without waiting for its turn." onClick={() => act(() => call('force_start', { id: d.id }))}><Zap className="size-4" /></IconButton>
          )}
          {d.status === 'running' || d.status === 'queued' ? (
            <IconButton tip="Pause. Already downloaded pieces are kept." onClick={() => act(() => call('pause_download', { id: d.id }))}><Pause className="size-4" /></IconButton>
          ) : d.status === 'seeding' ? (
            <IconButton tip="Stop sharing. The files stay; nothing more is sent to other peers." onClick={() => act(() => call('pause_download', { id: d.id }))}><Square className="size-3.5" /></IconButton>
          ) : d.status === 'done' && d.kind === 'torrent' ? (
            <IconButton tip="Share again: send pieces to other peers." onClick={() => act(() => call('resume_download', { id: d.id }))}><ArrowUpFromLine className="size-4" /></IconButton>
          ) : d.status !== 'done' ? (
            <IconButton tip={d.status === 'failed' ? 'Try again from where it stopped.' : 'Continue downloading.'} onClick={() => act(() => call('resume_download', { id: d.id }))}><Play className="size-4" /></IconButton>
          ) : null}
          {d.kind === 'torrent' && (
            <IconButton tip="Choose files, see peers and trackers, set speed limits." onClick={() => setDetails(true)}><ListTree className="size-4" /></IconButton>
          )}
          <IconButton
            tip="Show the file in its folder."
            onClick={() => act(async () => { const p = await call<{ path: string }>('download_path', { id: d.id }); await reveal(p.path) })}
          >
            <FolderOpen className="size-4" />
          </IconButton>
          <IconButton tip="Remove from the list (you can also delete the file)." onClick={() => { setDeleteFiles(false); setRemoving(true) }}><Trash2 className="size-4" /></IconButton>
        </div>
      </div>

      <Tip content={parts.length ? parts.map(([id, n]) => `${nameOf(id)}: ${bytes(n)}`).join(' · ') : 'Progress'}>
        <div className="mt-3 h-1.5 overflow-hidden rounded-full bg-white/[0.06]">
          {parts.length > 0 ? (
            <div className="flex h-full transition-[width] duration-500 ease-out" style={{ width: `${pct}%` }}>
              {parts.map(([id, n]) => (
                <div key={id} className="h-full first:rounded-l-full last:rounded-r-full" style={{ width: `${(n / partsTotal) * 100}%`, background: colorOf(id) }} />
              ))}
            </div>
          ) : (
            <div className="h-full rounded-full bg-fg/70 transition-[width] duration-500 ease-out" style={{ width: `${pct}%` }} />
          )}
        </div>
      </Tip>
      {parts.length > 1 && (
        <div className="mt-2 flex flex-wrap gap-x-4 gap-y-1">
          {parts.map(([id, n]) => (
            <span key={id} className="flex items-center gap-1.5 text-[11px] text-faint">
              <span className="size-1.5 rounded-full" style={{ background: colorOf(id) }} />
              {nameOf(id)} <span className="num">{Math.round((n / partsTotal) * 100)}%</span>
            </span>
          ))}
        </div>
      )}
      {d.error && <p className="mt-2 text-xs text-bad">{d.error}</p>}

      {d.kind === 'torrent' && details && <TorrentDetails d={d} links={links} open={details} onOpenChange={setDetails} />}
      <Confirm
        open={removing}
        onOpenChange={setRemoving}
        title={`Remove "${d.name}"?`}
        body="It leaves the list. Unless you tick the box, the file stays where it is."
        confirm={deleteFiles ? 'Remove and delete' : 'Remove'}
        onConfirm={() => act(() => call('remove_download', { id: d.id, deleteFiles }))}
      >
        <label className="mt-4 flex items-center gap-2.5 text-sm">
          <Checkbox checked={deleteFiles} onCheckedChange={setDeleteFiles} label="Also delete the file" />
          Also delete the downloaded file{d.kind === 'torrent' ? 's' : ''}
        </label>
      </Confirm>
    </Card>
  )
}
