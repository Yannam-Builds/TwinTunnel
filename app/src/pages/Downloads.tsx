import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { toast } from 'sonner'
import { AnimatePresence, motion } from 'motion/react'
import { SlidersHorizontal, Film, ArrowDownToLine, ArrowUpFromLine, Check, ChevronDown, FileUp, FolderOpen, Link2, ListTree, Magnet, Pause, Play, RefreshCw, Square, Trash2, Users, X, Zap } from 'lucide-react'
import type { Page } from '../App'
import type { Download, Link } from '../lib/api'
import { bytes, call, chooseDownloadFolder, duration, handoffNzb, rate, reveal, inApp, pickFile, pickFolder, playMedia } from '../lib/api'
import { share, useAction, useStore } from '../lib/store'
import { useAddMagnet } from '../lib/magnets'
import { Button, Card, Checkbox, Confirm, Dialog, IconButton, Label, Popover, Spinner, Tip, cn, inputCls } from '../components/ui'
import { PageHeader } from '../components/PageHeader'
import { ViewportRows } from '../components/ViewportRows'
import { TorrentDetails, useChooseFiles } from '../components/TorrentDialogs'

import { NewDownload, type DownloadOptions } from '../components/NewDownload'

type RowDialog = 'replace' | 'remove' | 'options' | 'details'
type BulkResult = { done: number; failed: { id: string; error: string }[] }
const torrentSource = (link: string) => link.startsWith('magnet:') || link.endsWith('.torrent') && !link.startsWith('http')

export function Downloads({ go }: { go: (p: Page) => void }) {
  const { s } = useStore()
  const act = useAction()
  const [source, setSource] = useState('')
  const [picked, setPicked] = useState<string[]>(() => {
    try {
      const ids: unknown = JSON.parse(localStorage.getItem('tt.download.networks') ?? '[]')
      return Array.isArray(ids) ? ids.filter((id): id is string => typeof id === 'string') : []
    } catch { return [] }
  })
  const [pending, setPending] = useState<string[] | null>(null)
  const [query, setQuery] = useState('')
  const [status, setStatus] = useState('all')
  const [sort, setSort] = useState('date')
  const filterRef = useRef<HTMLInputElement>(null)
  const [dragging, setDragging] = useState<string | null>(null)
  useEffect(() => {
    function shortcuts(event: KeyboardEvent) {
      if (!(event.ctrlKey || event.metaKey) || document.querySelector('[role=dialog]')) return
      if (event.key.toLowerCase() === 'a' && !(event.target instanceof HTMLElement && event.target.closest('input, textarea, select, [contenteditable]'))) {
        event.preventDefault()
        document.querySelector<HTMLButtonElement>('[data-select-downloads]')?.click()
      }
      if (event.key.toLowerCase() === 'f') { event.preventDefault(); filterRef.current?.focus() }
      if (event.key.toLowerCase() === 'l') { event.preventDefault(); document.querySelector<HTMLTextAreaElement>('[aria-label="Download links"]')?.focus() }
    }
    window.addEventListener('keydown', shortcuts)
    return () => window.removeEventListener('keydown', shortcuts)
  }, [])
  const [busy, setBusy] = useState(false)
  const choose = useChooseFiles()
  const [selected, setSelected] = useState<string[]>([])
  const [bulkRemove, setBulkRemove] = useState(false)
  const [bulkDelete, setBulkDelete] = useState(false)
  const [usenet, setUsenet] = useState(false)
  const [dialog, setDialog] = useState<{ id: string; type: RowDialog } | null>(null)
  const showDialog = useCallback((id: string, type: RowDialog) => setDialog({ id, type }), [])
  const addMagnet = useAddMagnet()
  const toggle = useCallback((id: string, on: boolean) => setSelected((x) => (on ? [...x.filter((y) => y !== id), id] : x.filter((y) => y !== id))), [])
  // what the rows need of the networks: their speeds change every second, this hardly ever does
  const netsRef = useRef<Net[]>([])
  const nets = useMemo(() => netsRef.current = share(netsRef.current, (s?.links ?? []).map(({ id, name, color, usable }) => ({ id, name, color, usable }))), [s?.links])
  if (!s) return null
  const mpv = !!s.settings.useMpv
  const usable = s.links.filter((l) => l.usable)
  const sources = [...new Set(source.trim().split(/\s+/).filter(Boolean))]
  const torrentsOnly = sources.length > 0 && sources.every(torrentSource)
  const missingNetwork = picked.some(id => !s.links.some(link => link.id === id))
  const blocked = missingNetwork && !torrentsOnly
  const dialogDownload = s.downloads.find(d => d.id === dialog?.id)
  // drop selections of downloads that are gone
  const downloadIds = new Set(s.downloads.map(d => d.id))
  const sel = selected.filter(id => downloadIds.has(id))
  const selectedIds = new Set(sel)
  const selectionStopping = s.downloads.some(d => selectedIds.has(d.id) && d.status === 'stopping')
  async function bulk(action: 'pause' | 'resume' | 'remove', deleteFiles = false) {
    const r = await bulkAction('bulk_downloads', { ids: sel, action, deleteFiles })
    if (r && action === 'remove') setSelected([])
  }
  async function bulkAction(command: string, args: Record<string, unknown>) {
    const r = await act(() => call<BulkResult>(command, args))
    if (r?.failed.length) toast.error(`${r.failed.length} couldn’t be changed: ${r.failed[0].error}`)
    return r
  }

  const visible = s.downloads.filter(d => d.name.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()) &&
    (status === 'all' || d.status === status || status === 'torrent' && d.kind === 'torrent' || status === 'done' && d.status === 'seeding'))
  if (sort !== 'date') visible.sort((a, b) => {
    if (sort === 'name') return a.name.localeCompare(b.name, undefined, { numeric: true })
    if (sort === 'size') return (b.total ?? 0) - (a.total ?? 0)
    if (sort === 'speed') return b.rate - a.rate
    if (sort === 'eta') return (a.eta_sec ?? Infinity) - (b.eta_sec ?? Infinity) || 0
    if (sort === 'progress') return b.done / (b.total || Infinity) - a.done / (a.total || Infinity)
    return (a.queue_pos ?? Infinity) - (b.queue_pos ?? Infinity) || 0
  })

  async function add(e: React.FormEvent) {
    e.preventDefault()
    if (!sources.length || busy || blocked) return
    if (s?.settings.askDownloadFolder || sources.length > 1) setPending(sources)
    else await submit(sources)
  }

  async function submit(sources: string[], options?: DownloadOptions) {
    if (sources.some(link => !torrentSource(link)) && missingNetwork) {
      toast.error('A selected network was removed. Choose another network or All networks.')
      return false
    }
    // magnets go on in the background; the box is free again right away
    for (const magnet of sources.filter(link => link.startsWith('magnet:'))) void addMagnet(magnet, { networks: [], ...options })
    const links = sources.filter(link => !link.startsWith('magnet:'))
    if (!links.length) { setSource(''); return true }
    setBusy(true)
    const failed: string[] = []
    try {
      for (const link of links) {
        const torrent = torrentSource(link)
        const r = await act(() => call<{ id: string }>('add_download', { source: link, networks: torrent ? [] : picked, paused: torrent, chooseFiles: torrent, ...options }))
        if (!r) failed.push(link)
        else if (torrent) choose(r.id)
      }
      setSource(failed.join('\n'))
      return failed.length < sources.length
    } finally {
      setBusy(false)
    }
  }

  /** A .torrent dropped here, or chosen in Windows' own file window. */
  async function openTorrent(dropped?: File) {
    if (busy) return
    if (dropped && dropped.size > 32 * 1024 * 1024) {
      toast.error('Torrent files must be 32 MiB or smaller')
      return
    }
    setBusy(true)
    try {
      const r = await act(async () => {
        const path = !dropped && inApp ? await pickFile('Torrent', ['torrent']) : null
        if (!dropped && !path) return null
        const dir = s?.settings.askDownloadFolder ? await pickFolder(s.settings.downloadDir) : undefined
        if (dir === null) return null
        if (path) return call<{ id: string }>('add_torrent_path', { path, chooseFiles: true, dir })
        const buf = new Uint8Array(await dropped!.arrayBuffer())
        let bin = ''
        for (let i = 0; i < buf.length; i += 0x8000) bin += String.fromCharCode(...buf.subarray(i, i + 0x8000))
        return call<{ id: string }>('add_torrent_file', { name: dropped!.name, data: btoa(bin), chooseFiles: true, dir })
      })
      if (r) choose(r.id)
    } finally {
      setBusy(false)
    }
  }

  return (
    <>
      <PageHeader title="Downloads" sub="Downloads can use several networks at once. If you allow direct traffic, eligible networks can carry downloads without a tunnel." />

      <Card className="p-4">
        <form onSubmit={add} className="flex items-center gap-2">
          <div className="relative min-w-0 flex-1">
            <Link2 className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-faint" />
            <textarea rows={1} title="Paste one or more download links" aria-label="Download links"
              className={cn(inputCls, 'resize-none pl-9 pt-2')}
              value={source}
              readOnly={busy}
              onChange={(e) => setSource(e.target.value)}
              placeholder="Paste a download link or a magnet link"
              onDragOver={(e) => e.preventDefault()}
              onDrop={(e) => { e.preventDefault(); const f = e.dataTransfer.files[0]; if (f?.name.toLowerCase().endsWith('.torrent')) openTorrent(f) }}
            />
          </div>
          <NetworkPicker links={s.links} picked={picked} disabled={torrentsOnly || busy} torrent={torrentsOnly} onChange={value => {
            try {
              localStorage.setItem('tt.download.networks', JSON.stringify(value))
              setPicked(value)
            } catch (e) { toast.error((e as Error).message) }
          }} />
          <Button type="button" disabled={busy} onClick={() => openTorrent()} tip="Open a .torrent file. Torrents choose networks automatically.">
            <FileUp className="size-4" /> .torrent
          </Button>
          {!s.settings.askDownloadFolder && <Button type="button" disabled={!source.trim() || busy || blocked || usable.length === 0} onClick={() => setPending(sources)} tip="Review name, folder and network usage before starting">Review</Button>}
          <Button type="submit" variant="primary" disabled={!source.trim() || busy || blocked || usable.length === 0} tip={usable.length === 0 ? 'No network is up yet. Add one on the Networks page.' : 'Add it. For a magnet link this first fetches the torrent’s file list (it can take a moment), then lets you pick which files to download.'}>
            {busy ? <Spinner /> : <ArrowDownToLine className="size-4" />} Download
          </Button>
        </form>
        {torrentsOnly && <p className="mt-3 text-xs text-faint">Torrents choose networks automatically.</p>}
        {blocked && <p className="mt-3 text-xs text-amber-300">A selected network was removed. Choose another network or All networks.</p>}
        {usable.length === 0 && (
          <p className="mt-3 text-xs text-amber-300">
            No network is up. <button title="Open Networks" className="underline underline-offset-2" onClick={() => go('networks')}>Add or switch on a network</button> first.
          </p>
        )}
        <p className="mt-3 text-xs text-faint">
          Saving to <span className="num text-muted">{s.settings.downloadDir}</span>
          {s.settings.downloadFree != null && <> · <span className={cn('num', s.settings.downloadFree < 2 * 1024 ** 3 ? 'text-amber-300' : 'text-muted')}>{bytes(s.settings.downloadFree)}</span> free</>}
          . Change it in Settings.
        </p>
        {inApp && !window.__ttFixture && (
          <Button size="sm" className="mt-2" onClick={() => setUsenet(true)}
            tip="Send an NZB file to a SABnzbd service on this computer.">Send NZB to SABnzbd</Button>
        )}
      </Card>

      {usenet && <UsenetHandoff close={() => setUsenet(false)} />}
      {pending && <NewDownload sources={pending} initialDir={s.settings.downloadDir} organize={!!s.settings.organizeDownloads} links={s.links} networks={picked} close={() => setPending(null)} submit={options => submit(pending, options)} />}
      <div className="mt-4 flex flex-wrap items-center gap-2">
        <input ref={filterRef} title="Filter by filename (Ctrl+F)" aria-label="Find downloads" className={cn(inputCls, 'max-w-52')} placeholder="Find downloads" value={query} onChange={event => setQuery(event.target.value)} />
        <select title="Filter downloads by status or type" aria-label="Download filter" value={status} onChange={event => setStatus(event.target.value)} className="rounded bg-surface-2 p-2 text-sm">
          {Object.entries({ all: 'All downloads', running: 'Active', done: 'Completed', queued: 'Queued', paused: 'Paused', failed: 'Failed', torrent: 'Torrents' }).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
        </select>
        <select title="Choose download sort order" aria-label="Sort downloads" value={sort} onChange={event => setSort(event.target.value)} className="rounded bg-surface-2 p-2 text-sm">
          {Object.entries({ date: 'Newest', name: 'Name', size: 'Size', speed: 'Speed', progress: 'Progress', eta: 'Time remaining', queue: 'Queue position' }).map(([key, label]) => <option key={key} value={key}>{label}</option>)}
        </select>
        {Object.entries({ pause: 'Pause all', resume: 'Resume all', clear: 'Clear completed' }).map(([action, label]) => <Button key={action} size="sm" onClick={() => bulkAction('all_downloads', { action })} tip={action === 'clear' ? 'Clear finished entries and keep their files and active seeds' : action === 'pause' ? 'Pause all downloads. Files from single-stream servers restart when resumed.' : 'Continue paused downloads.'}>{label}</Button>)}
        <Button data-select-downloads size="sm" disabled={!visible.length} onClick={() => setSelected(visible.map(d => d.id))} tip="Select each download in this view (Ctrl+A when outside a text field)">Select visible</Button>
      </div>
      <AnimatePresence>
        {sel.length > 0 && (
          <motion.div
            initial={{ opacity: 0, y: -4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -4 }}
            transition={{ duration: 0.16, ease: [0.23, 1, 0.32, 1] }}
            className="sticky top-10 z-10 mt-6 flex items-center gap-1.5 rounded-xl bg-surface-2/95 px-3 py-2 shadow-xl ring-1 ring-line-strong"
          >
            <span className="num mr-auto pl-1 text-sm">{sel.length} selected</span>
            <Button size="sm" variant="ghost" onClick={() => bulk('pause')} tip="Pause the selected downloads and stop sharing. Files from single-stream servers restart when resumed."><Pause className="size-3.5" /> Pause</Button>
            <Button size="sm" variant="ghost" disabled={selectionStopping} onClick={() => bulk('resume')} tip={selectionStopping ? 'Wait for the selected torrents to stop before resuming.' : 'Continue or retry the selected downloads. They still take turns and respect the download window.'}><Play className="size-3.5" /> Resume</Button>
            <Button size="sm" variant="ghost" onClick={() => { setBulkDelete(false); setBulkRemove(true) }} tip="Remove the selected downloads from the list; you choose whether their files go too."><Trash2 className="size-3.5" /> Remove</Button>
            <IconButton tip="Clear the selection." onClick={() => setSelected([])}><X className="size-4" /></IconButton>
          </motion.div>
        )}
      </AnimatePresence>
      <div className={cn('space-y-3', sel.length ? 'mt-3' : 'mt-6')}>
        <ViewportRows items={visible} rowHeight={106} itemKey={d => d.id} render={d => (
          <div className="pb-3" draggable={sort === 'queue' && d.queue_pos != null}
            onDragStart={event => { if (d.queue_pos == null) return; event.dataTransfer.setData('text/plain', d.id); setDragging(d.id) }}
            onDragEnd={() => setDragging(null)}
            onDragOver={event => { if (dragging && d.queue_pos != null) event.preventDefault() }}
            onDrop={event => { if (!dragging || dragging === d.id || d.queue_pos == null) return; event.preventDefault(); void act(() => call('reorder_download', { id: dragging, target: d.id })); setDragging(null) }}>
            <DownloadRow d={d} links={nets} mpv={mpv} selected={selectedIds.has(d.id)} selecting={sel.length > 0} onSelect={toggle} onDialog={showDialog} />
          </div>
        )} />
        {s.downloads.length === 0 && (
          <Card className="flex flex-col items-center px-8 py-14 text-center">
            <ArrowDownToLine className="size-6 text-faint" />
            <p className="mt-3 text-sm text-muted">No downloads yet.</p>
            <p className="mt-1 max-w-sm text-xs leading-relaxed text-faint">One large file goes faster only if the server lets it be downloaded in pieces; most do. Torrents get faster with more peers.</p>
          </Card>
        )}
      </div>
      {dialog && dialogDownload && <DownloadDialogs key={dialog.id} d={dialogDownload} type={dialog.type} links={nets} close={() => setDialog(null)} />}
      <Confirm
        open={bulkRemove}
        onOpenChange={setBulkRemove}
        title={`Remove ${sel.length} download${sel.length === 1 ? '' : 's'}?`}
        body="They leave the list. Unless you tick the box, their files stay where they are."
        confirm={bulkDelete ? 'Remove and delete files' : 'Remove'}
        onConfirm={() => bulk('remove', bulkDelete)}
      >
        <label title="Delete the selected downloads’ files from disk too" className="mt-4 flex items-center gap-2.5 text-sm">
          <Checkbox checked={bulkDelete} onCheckedChange={setBulkDelete} label="Also delete their files" />
          Also delete their downloaded files
        </label>
      </Confirm>
    </>
  )
}

function UsenetHandoff({ close }: { close: () => void }) {
  const [address, setAddress] = useState('http://127.0.0.1:8080/api')
  const [key, setKey] = useState('')
  const [sending, setSending] = useState(false)

  async function send(event: React.FormEvent) {
    event.preventDefault()
    if (sending) return
    setSending(true)
    try {
      if (await handoffNzb(address.trim(), key.trim())) {
        toast.success('NZB added to the SABnzbd queue')
        close()
      }
    } catch (error) {
      toast.error(error instanceof Error ? error.message : 'Could not confirm the NZB handoff')
    } finally {
      setKey('')
      setSending(false)
    }
  }

  return (
    <Dialog open onOpenChange={open => { if (!open) close() }} title="Send NZB to SABnzbd" dismissible={!sending}
      description="SABnzbd runs the download, repairs and unpacking. TwinTunnel’s network rules and queue do not apply.">
      <form className="space-y-3" onSubmit={send} autoComplete="off">
        <label className="block text-sm">
          Local API address
          <input title="Use the HTTP address of SABnzbd on this computer" className={cn(inputCls, 'mt-1')}
            value={address} disabled={sending} onChange={event => setAddress(event.target.value)} />
        </label>
        <label className="block text-sm">
          NZB key
          <input title="Copy the NZB key from SABnzbd’s General settings. It is not saved." type="password"
            className={cn(inputCls, 'mt-1')} value={key} disabled={sending} autoComplete="off"
            onChange={event => setKey(event.target.value)} />
        </label>
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" disabled={sending} onClick={close} tip="Close without sending an NZB">Cancel</Button>
          <Button type="submit" disabled={sending || !address.trim() || key.trim().length !== 32}
            tip="Choose an NZB file to add to your local SABnzbd queue.">{sending ? 'Sending…' : 'Choose NZB and send'}</Button>
        </div>
      </form>
    </Dialog>
  )
}

function DownloadOptionsDialog({ d, links, close }: { d: Download; links: Net[]; close: () => void }) {
  const act = useAction()
  const [networks, setNetworks] = useState(d.networks)
  const [speed, setSpeed] = useState(d.down_limit / 1000)
  const changed = networks.join(',') !== d.networks.join(',')
  return <Dialog open title="Download options" onOpenChange={open => { if (!open) close() }}>
    <div className="space-y-4">
      <label className="block text-sm">Speed limit (KB/s)
        <input type="number" title="Enter zero for unlimited speed" min={0} value={speed} onChange={event => setSpeed(event.target.valueAsNumber)} className={inputCls} />
      </label>
      <NetworkPicker links={links} picked={networks} onChange={setNetworks} />
      <p className="text-xs text-muted">Switching networks on a running file requires the server to support resuming.</p>
      <div className="flex flex-wrap gap-2">
        {['paused', 'done', 'failed'].includes(d.status) && <Button tip="Move the file and any saved progress to another folder" onClick={async () => {
          const dir = await act(() => pickFolder(d.dir))
          if (dir) await act(() => call('move_download', { id: d.id, dir }), 'Download moved')
        }}>Move to folder</Button>}
        <Button variant="primary" disabled={!(speed >= 0)} tip="Save the speed limit and selected networks" onClick={async () => {
          if (await act(() => call('configure_http', { id: d.id, limit: Math.round(speed * 1000), networks: changed ? networks : undefined }))) close()
        }}>Save</Button>
      </div>
    </div>
  </Dialog>
}

function NetworkPicker({ links, picked, onChange, disabled, torrent }: { links: Net[]; picked: string[]; onChange: (p: string[]) => void; disabled?: boolean; torrent?: boolean }) {
  const all = picked.length === 0
  const present = picked.filter(id => links.some(link => link.id === id))
  const label = all ? 'All networks' : picked.length === 1 ? links.find((l) => l.id === picked[0])?.name ?? '1 network' : `${picked.length} networks`
  return (
    <Popover.Root>
      <Tip content={torrent ? 'Torrents choose networks automatically' : 'Choose which networks this link download may use'}>
        <span className="shrink-0">
          <Popover.Trigger asChild>
            <button type="button" disabled={disabled} className="flex h-9 shrink-0 items-center gap-2 whitespace-nowrap rounded-lg bg-white/[0.04] px-3 text-sm text-fg ring-1 ring-inset ring-line transition-colors hover:bg-white/[0.07] disabled:pointer-events-none disabled:opacity-40">
              {torrent ? 'Automatic' : label} <ChevronDown className="size-4 text-faint" />
            </button>
          </Popover.Trigger>
        </span>
      </Tip>
      <Popover.Content align="end" className="w-64">
        <button type="button" title="Let TwinTunnel choose any available network for link downloads" onClick={() => onChange([])} className="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-sm hover:bg-white/[0.06]">
          <span className="grid size-4 place-items-center">{all && <Check className="size-3.5" />}</span> All networks
        </button>
        <div className="my-1 h-px bg-line" />
        {links.length === 0 && <p className="px-2.5 py-2 text-xs text-faint">No network is up.</p>}
        {links.map((l) => {
          const checked = present.includes(l.id)
          const last = checked && present.length === 1
          return (
            <label key={l.id} title={last ? 'Choose All networks to use automatic routing' : checked ? `Remove ${l.name} from the selection` : `Allow this download to use ${l.name}`} className="flex cursor-default items-center gap-2.5 rounded-lg px-2.5 py-2 text-sm hover:bg-white/[0.06]">
              <Checkbox
                checked={checked}
                disabled={last}
                onCheckedChange={(v) => onChange(v ? [...present, l.id] : present.filter((x) => x !== l.id))}
                label={`Use ${l.name}`}
              />
              <span className="size-2 rounded-full" style={{ background: l.color }} />
              <span className="truncate">{l.name}</span>
            </label>
          )
        })}
      </Popover.Content>
    </Popover.Root>
  )
}

const STATUS: Record<Download['status'], { label: string; cls: string; tip: string }> = {
  queued: { label: 'Waiting', cls: 'text-muted', tip: 'Waiting for its turn: only a few downloads run at once (Settings).' },
  seeding: { label: 'Sharing', cls: 'text-sky-300', tip: 'Finished. Still sending pieces to other peers, like any torrent app. Stop it with the square button.' },
  running: { label: 'Downloading', cls: 'text-ok', tip: 'Downloading over your networks.' },
  stopping: { label: 'Stopping', cls: 'text-amber-200', tip: 'Closing peer connections and stopping tracker requests.' },
  paused: { label: 'Paused', cls: 'text-faint', tip: 'Paused. Press play to continue where it stopped.' },
  done: { label: 'Done', cls: 'text-ok', tip: 'Finished and saved.' },
  failed: { label: 'Failed', cls: 'text-bad', tip: 'Stopped with an error. Press play to try again; finished pieces are kept.' },
}

/** What a download is doing, including why a waiting one waits. */
function statusOf(d: Download) {
  if (d.hold === 'files') return { label: 'Choose files', cls: 'text-amber-200', tip: 'Waiting for you to pick which files to download.' }
  if (d.hold === 'folder') return { label: 'Choose folder', cls: 'text-amber-200', tip: 'Waiting for you to pick where to save this download.' }
  if (d.checksum_failed) return { label: 'Checksum failed', cls: 'text-bad', tip: 'Start over to download and verify the file again.' }
  if (d.status === 'failed' && d.needs_link) return { label: 'Link expired', cls: 'text-bad', tip: 'The server refused the link: it probably expired. Replace it with a fresh one, or start the download again from its page in your browser and TwinTunnel will continue this one.' }
  if (d.kind === 'http' && !d.ranges && (d.status === 'paused' || d.status === 'failed')) return { ...STATUS[d.status], tip: 'This server only allows one stream. The file starts over when resumed.' }
  if (d.status !== 'queued') return STATUS[d.status]
  switch (d.wait) {
    case 'network': return { label: 'Waiting for a network', cls: 'text-amber-200', tip: 'None of its networks can carry traffic right now. It continues by itself when one comes back. Finished pieces are kept.' }
    case 'quota': return { label: 'Waiting: data limit', cls: 'text-amber-200', tip: 'Its networks reached their data limits. It continues when a limit resets or you raise it (network settings).' }
    case 'schedule': return { label: 'Waiting for the download window', cls: 'text-muted', tip: 'Outside the download window (Settings → Downloads). Start now runs it anyway.' }
    case 'retry': return { label: d.retry_in != null && d.retry_in > 0 ? `Retrying in ${duration(d.retry_in)}` : 'Retrying', cls: 'text-amber-200', tip: `It hit a problem and tries again by itself (attempt ${d.attempts} of 8, waiting longer each time). Press play to try now.` }
    default: return { label: d.queue_pos ? `In line · #${d.queue_pos}` : 'In line', cls: 'text-muted', tip: 'Waiting for its turn: only a few downloads run at once (Settings). Start now skips the line.' }
  }
}

type Net = Pick<Link, 'id' | 'name' | 'color' | 'usable'>

/** Drawn again only when this download (or what it shows of the networks) changed. */
const DownloadRow = memo(function DownloadRow({ d, links, mpv, selected, selecting, onSelect, onDialog }: { d: Download; links: Net[]; mpv: boolean; selected: boolean; selecting: boolean; onSelect: (id: string, v: boolean) => void; onDialog: (id: string, type: RowDialog) => void }) {
  const act = useAction()
  const choose = useChooseFiles()
  const singleStream = d.kind === 'http' && !d.ranges
  const up = rate(d.up_rate)
  const pct = d.total ? Math.min(100, (d.done / d.total) * 100) : 0
  const r = rate(d.rate)
  const st = statusOf(d)
  const parts = Object.entries(d.per_link).filter(([, n]) => n > 0)
  const partsTotal = parts.reduce((a, [, n]) => a + n, 0)
  const nameOf = (id: string) => links.find((l) => l.id === id)?.name ?? 'Removed network'
  const colorOf = (id: string) => links.find((l) => l.id === id)?.color ?? '#71717a'

  return (
    <Card className={cn('group p-4 transition-shadow', selected && 'ring-line-strong')}>
      <div className="flex items-start gap-3">
        <div className="relative size-9 shrink-0">
          <Tip content={d.kind === 'torrent' ? 'Torrent: its peers are spread across your tunnels.' : d.ranges ? 'File split into pieces over your networks.' : 'This server only allows one stream, so the file comes over one network.'}>
            <div className={cn('grid size-9 place-items-center rounded-xl bg-white/[0.05] text-muted transition-opacity duration-150', (selecting || selected) ? 'opacity-0' : 'group-hover:opacity-0')}>
              {d.kind === 'torrent' ? <Magnet className="size-4" /> : <ArrowDownToLine className="size-4" />}
            </div>
          </Tip>
          <Tip content={selected ? 'Unselect.' : 'Select, to pause, resume or remove several downloads at once.'}>
            <label className={cn('absolute inset-0 grid cursor-pointer place-items-center transition-opacity duration-150', (selecting || selected) ? 'opacity-100' : 'pointer-events-none opacity-0 focus-within:opacity-100 group-hover:pointer-events-auto group-hover:opacity-100')}>
              <Checkbox checked={selected} onCheckedChange={v => onSelect(d.id, v)} label={`Select ${d.name}`} />
            </label>
          </Tip>
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            {d.kind === 'torrent' ? (
              <Tip content="Show its files, peers, trackers and limits.">
                <button type="button" onClick={() => onDialog(d.id, 'details')} className="truncate text-left font-medium hover:underline hover:underline-offset-2">{d.name}</button>
              </Tip>
            ) : (
              <Tip content={d.source}>
                <span className="truncate font-medium">{d.name}</span>
              </Tip>
            )}
          </div>
          <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-faint">
            <Tip content={st.tip}><span className={st.cls}>{st.label}</span></Tip>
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
          {d.status === 'queued' && d.wait !== 'network' && d.wait !== 'quota' && (
            <IconButton tip={d.wait === 'schedule' ? 'Start now, outside the download window.' : d.wait === 'retry' ? 'Try again now.' : 'Start now, without waiting for its turn.'} onClick={() => act(() => call(d.wait === 'retry' ? 'resume_download' : 'force_start', { id: d.id }))}>
              {d.wait === 'retry' ? <RefreshCw className="size-4" /> : <Zap className="size-4" />}
            </IconButton>
          )}
          {d.kind === 'http' && !d.hold && (d.needs_link || d.status === 'failed' || d.status === 'paused') && (
            <IconButton tip={d.checksum_failed ? 'Start over after the checksum failed, with the same link or a new one.' : d.needs_link ? 'Replace the expired link with a fresh one. Finished pieces are kept if it’s provably the same file.' : 'Give this download a new link.'} onClick={() => onDialog(d.id, 'replace')}>
              <Link2 className={cn('size-4', d.needs_link && 'text-amber-200')} />
            </IconButton>
          )}
          {d.hold === 'files' ? (
            <Button size="sm" tip="Pick which files to download." onClick={() => choose(d.id)}>Choose files</Button>
          ) : d.hold === 'folder' ? (
            <Button size="sm" tip="Pick a folder and start this download." onClick={() => act(() => chooseDownloadFolder(d.id))}>Choose folder</Button>
          ) : d.status === 'running' || d.status === 'queued' ? (
            <IconButton tip={singleStream ? 'Pause. This file starts over when you resume.' : 'Pause. Already downloaded pieces are kept.'} onClick={() => act(() => call('pause_download', { id: d.id }))}><Pause className="size-4" /></IconButton>
          ) : d.status === 'seeding' ? (
            <IconButton tip="Stop sharing. The files stay; nothing more is sent to other peers." onClick={() => act(() => call('pause_download', { id: d.id }))}><Square className="size-3.5" /></IconButton>
          ) : d.status === 'done' && d.kind === 'torrent' ? (
            <IconButton disabled={d.ratio_reached} tip={d.ratio_reached ? 'Share ratio reached. Change the limit under Speed & sharing to share again.' : 'Share again: send pieces to other peers.'} onClick={() => act(() => call('resume_download', { id: d.id }))}><ArrowUpFromLine className="size-4" /></IconButton>
          ) : d.status === 'paused' || d.status === 'failed' ? (
            <IconButton tip={d.checksum_failed ? 'Review and start over from the beginning.' : singleStream ? 'Download the file again from the beginning.' : d.status === 'failed' ? 'Try again from where it stopped.' : 'Continue downloading.'} onClick={() => d.checksum_failed ? onDialog(d.id, 'replace') : act(() => call('resume_download', { id: d.id }))}><Play className="size-4" /></IconButton>
          ) : null}
          {d.kind === 'http' && !d.hold && <IconButton tip="Set file speed, change networks or move the file" onClick={() => onDialog(d.id, 'options')}><SlidersHorizontal className="size-4" /></IconButton>}
          {(d.status === 'done' || d.status === 'seeding') && mpv && (d.kind === 'torrent' || /\.(mkv|mp4|webm|mov|avi|m4v|mp3|flac|ogg|wav|m4a)$/i.test(d.name)) &&
            <IconButton tip="Play this completed media file in mpv" onClick={() => act(() => playMedia(d.id, d.kind === 'torrent'))}><Film className="size-4" /></IconButton>}
          {d.kind === 'torrent' && (
            <IconButton tip="Choose files, see peers and trackers, set speed limits." onClick={() => onDialog(d.id, 'details')}><ListTree className="size-4" /></IconButton>
          )}
          <IconButton
            tip="Show the file in its folder."
            onClick={() => act(async () => { const p = await call<{ path: string }>('download_path', { id: d.id }); await reveal(p.path) })}
          >
            <FolderOpen className="size-4" />
          </IconButton>
          <IconButton tip="Remove from the list (you can also delete the file)." onClick={() => onDialog(d.id, 'remove')}><Trash2 className="size-4" /></IconButton>
        </div>
      </div>

      <Tip content={parts.length ? parts.map(([id, n]) => `${nameOf(id)}: ${bytes(n)}`).join(' · ') : 'Progress'}>
        <div className="mt-3 h-1.5 overflow-hidden rounded-full bg-white/[0.06]">
          {parts.length > 0 ? (
            <div className="flex h-full " style={{ width: `${pct}%` }}>
              {parts.map(([id, n]) => (
                <div key={id} className="h-full first:rounded-l-full last:rounded-r-full" style={{ width: `${(n / partsTotal) * 100}%`, background: colorOf(id) }} />
              ))}
            </div>
          ) : (
            <div className="h-full rounded-full bg-fg/70 " style={{ width: `${pct}%` }} />
          )}
        </div>
      </Tip>
      {parts.length > 0 && (
        <div className="mt-2 flex flex-wrap gap-x-4 gap-y-1">
          {parts.map(([id, n]) => (
            <span key={id} className="flex items-center gap-1.5 text-[11px] text-faint">
              <span className="size-1.5 rounded-full" style={{ background: colorOf(id) }} />
              {nameOf(id)} <span className="num">{Math.round((n / partsTotal) * 100)}% · {bytes(n)}</span>
            </span>
          ))}
        </div>
      )}
      {d.error && <p className={cn('mt-2 text-xs', d.status === 'queued' ? 'text-faint' : 'text-bad')}>{d.error}</p>}
    </Card>
  )
})

function DownloadDialogs({ d, type, links, close }: { d: Download; type: RowDialog; links: Net[]; close: () => void }) {
  const act = useAction()
  const [deleteFiles, setDeleteFiles] = useState(false)
  const onOpenChange = (open: boolean) => { if (!open) close() }
  if (type === 'options') return <DownloadOptionsDialog d={d} links={links} close={close} />
  if (type === 'replace') return <ReplaceLink d={d} open onOpenChange={onOpenChange} />
  if (type === 'details') return <TorrentDetails d={d} links={links} open onOpenChange={onOpenChange} />
  return (
    <Confirm
      open
      onOpenChange={onOpenChange}
      title={`Remove "${d.name}"?`}
      body="It leaves the list. Unless you tick the box, the file stays where it is."
      confirm={deleteFiles ? 'Remove and delete' : 'Remove'}
      onConfirm={() => act(() => call('remove_download', { id: d.id, deleteFiles }))}
    >
      <label title="Delete the download’s files from disk too" className="mt-4 flex items-center gap-2.5 text-sm">
        <Checkbox checked={deleteFiles} onCheckedChange={setDeleteFiles} label="Also delete the file" />
        Also delete the downloaded file{d.kind === 'torrent' ? 's' : ''}
      </label>
    </Confirm>
  )
}

/** A new link for a download: kept parts when it's provably the same file, otherwise a choice. */
function ReplaceLink({ d, open, onOpenChange }: { d: Download; open: boolean; onOpenChange: (o: boolean) => void }) {
  const act = useAction()
  const [url, setUrl] = useState('')
  const [sha, setSha] = useState(d.sha256 ?? '')
  const [showSha, setShowSha] = useState(!!d.sha256)
  const [mismatch, setMismatch] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const shaBad = sha.trim() !== '' && !/^[0-9a-fA-F]{64}$/.test(sha.trim())
  const target = url.trim() || (d.checksum_failed ? d.source : '')

  async function go(restart: boolean) {
    setBusy(true)
    const r = await act(() => call<{ match: boolean; reason?: string; kept?: boolean }>('replace_link', { id: d.id, url: target, sha256: sha.trim() || null, restart }))
    setBusy(false)
    if (!r) return
    if (!r.match) {
      setMismatch(r.reason ?? 'It may be a different file.')
      return
    }
    toast.success(r.kept ? 'Continuing with the new link' : 'Starting over with the new link')
    onOpenChange(false)
  }

  return (
    <Dialog open={open} dismissible={!busy} onOpenChange={onOpenChange} title={d.checksum_failed ? 'Start over' : 'Replace the link'} description={d.checksum_failed ? `Verification failed for ${d.name}. Start over to discard the saved progress and download it again.` : `For ${d.name}. Finished pieces are kept only if the new link is provably the same file: same size and the server's validator (ETag), or the SHA-256 you give.`}>
      <div className="space-y-4">
        <div>
          <Label>{d.checksum_failed ? 'New link (optional)' : 'New link'}</Label>
          <input title={d.checksum_failed ? 'Leave empty to use the current link' : 'Enter a replacement link'} className={inputCls} disabled={busy} value={url} onChange={(e) => { setUrl(e.target.value); setMismatch(null) }} placeholder={d.checksum_failed ? 'Use the current link' : 'https://…'} autoFocus />
        </div>
        {showSha ? (
          <div>
            <Label help="The file's SHA-256 checksum, if the site publishes one. It lets TwinTunnel keep the finished pieces even when the server gives no validator, and the whole file is checked against it at the end.">SHA-256 (optional)</Label>
            <input title="Enter the expected SHA-256 checksum" className={cn(inputCls, 'num text-xs')} disabled={busy} value={sha} onChange={(e) => { setSha(e.target.value); setMismatch(null) }} placeholder="64 hexadecimal characters" />
            {shaBad && <p className="mt-1.5 text-xs text-bad">A SHA-256 is 64 characters, 0-9 and a-f.</p>}
          </div>
        ) : (
          <button type="button" title="Show the checksum field" className="text-xs text-muted underline-offset-2 hover:text-fg hover:underline" onClick={() => setShowSha(true)}>I know the file’s SHA-256</button>
        )}
        {mismatch && (
          <div className="rounded-lg bg-amber-300/10 px-3 py-2.5 text-xs leading-relaxed text-amber-100 ring-1 ring-inset ring-amber-300/20">
            Can’t keep the finished pieces: {mismatch}. Starting over downloads the new link from the beginning; the current partial file is replaced.
          </div>
        )}
        <div className="flex justify-end gap-2">
          <Button variant="ghost" disabled={busy} onClick={() => onOpenChange(false)} tip="Close without changing this download">Cancel</Button>
          {mismatch || d.checksum_failed ? (
            <Button variant="primary" disabled={busy || !/^https?:\/\//.test(target) || shaBad} onClick={() => go(true)} tip="Discard saved progress and download from the beginning.">{busy && <Spinner />} Start over</Button>
          ) : (
            <Button variant="primary" disabled={busy || !/^https?:\/\//.test(url.trim()) || shaBad} onClick={() => go(false)} tip="Check the new link through your networks and continue with it.">
              {busy ? <Spinner /> : null} Replace
            </Button>
          )}
        </div>
      </div>
    </Dialog>
  )
}
