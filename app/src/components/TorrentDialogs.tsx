// Picking a torrent's files before it starts, and the details of a torrent (files, peers,
// trackers, pieces, limits).
import { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react'
import { motion } from 'motion/react'
import { Gauge, Grid3x3, ListTree, Radio, Users } from 'lucide-react'
import { toast } from 'sonner'
import type { Download, Link, TorrentDetail } from '../lib/api'
import { bytes, call, rate } from '../lib/api'
import { useAction, useStore } from '../lib/store'
import { Button, Dialog, Label, Select, Spinner, Tip, cn, inputCls } from './ui'
import { TorrentFiles } from './TorrentFiles'
import { SaveButton } from '../pages/Settings'

/** Sends changed priorities, raising before skipping so there's never a moment with nothing picked. */
async function applyPriorities(id: string, before: number[], after: number[]) {
  const groups = new Map<number, number[]>()
  after.forEach((p, i) => {
    if (p !== before[i]) groups.set(p, [...(groups.get(p) ?? []), i])
  })
  const order = [...groups.keys()].sort((a, b) => b - a)
  for (const p of order) await call('set_file_priority', { id, files: groups.get(p), priority: p })
}

// ---- the picker shown when a torrent is added ----

const ChooserCtx = createContext<(id: string) => void>(() => {})
export const useChooseFiles = () => useContext(ChooserCtx)

export function ChooseFilesProvider({ children }: { children: React.ReactNode }) {
  const [id, setId] = useState<string | null>(null)
  return (
    <ChooserCtx.Provider value={setId}>
      {children}
      {id && <ChooseFilesDialog key={id} id={id} onClose={() => setId(null)} />}
    </ChooserCtx.Provider>
  )
}

function ChooseFilesDialog({ id, onClose }: { id: string; onClose: () => void }) {
  const { s, refresh } = useStore()
  const [det, setDet] = useState<TorrentDetail | null>(null)
  const [prio, setPrio] = useState<number[]>([])
  const [busy, setBusy] = useState(false)
  const start = useRef<number[]>([])
  const d = s?.downloads.find((x) => x.id === id)

  useEffect(() => {
    call<TorrentDetail>('torrent_detail', { id })
      .then((r) => {
        setDet(r)
        const p = r.files.map((f) => f.priority)
        start.current = p
        setPrio(p)
      })
      .catch((e) => toast.error((e as Error).message))
  }, [id])

  const change = (idx: number[], v: number) => setPrio((p) => p.map((x, i) => (idx.includes(i) ? v : x)))
  const none = prio.length > 0 && prio.every((p) => p === 0)

  async function finish(run: boolean) {
    setBusy(true)
    try {
      await applyPriorities(id, start.current, prio)
      if (run) await call('resume_download', { id })
      await refresh()
      toast.success(run ? `Downloading ${d?.name ?? 'torrent'}` : `Added ${d?.name ?? 'torrent'}, paused`)
      onClose()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setBusy(false)
    }
  }

  async function discard() {
    await call('remove_download', { id, deleteFiles: true }).catch(() => {})
    await refresh()
    onClose()
  }

  return (
    <Dialog
      open
      onOpenChange={(o) => { if (!o && !busy) finish(false) }}
      title={d?.name ?? 'Torrent'}
      description={`Tick what to download. Saving to ${d?.dir ?? 'your download folder'}.`}
      xl
    >
      {det ? (
        <TorrentFiles files={det.files} prio={prio} onChange={change} />
      ) : (
        <div className="grid h-40 place-items-center text-sm text-muted"><Spinner /></div>
      )}
      <div className="mt-5 flex items-center justify-between gap-2">
        <Button variant="ghost" onClick={discard} disabled={busy} tip="Don’t add this torrent. Nothing has been downloaded yet.">Don’t add</Button>
        <div className="flex gap-2">
          <Button onClick={() => finish(false)} disabled={busy || none || !det} tip="Add it to the list paused, with these files picked. Press play when you want it.">Add paused</Button>
          <Button variant="primary" onClick={() => finish(true)} disabled={busy || none || !det} tip={none ? 'Tick at least one file first.' : 'Start downloading the ticked files.'}>
            {busy && <Spinner />} Start download
          </Button>
        </div>
      </div>
    </Dialog>
  )
}

// ---- details ----

type Tab = 'files' | 'peers' | 'trackers' | 'pieces' | 'options'

export function TorrentDetails({ d, links, open, onOpenChange, initialTab = 'files' }: { d: Download; links: Link[]; open: boolean; onOpenChange: (o: boolean) => void; initialTab?: Tab }) {
  const [tab, setTab] = useState<Tab>(initialTab)
  const [det, setDet] = useState<TorrentDetail | null>(null)
  // priorities changed here but not yet confirmed by the engine
  const [pending, setPending] = useState<Map<number, number>>(new Map())
  const act = useAction()

  const load = useCallback(() => {
    call<TorrentDetail>('torrent_detail', { id: d.id }).then(setDet).catch(() => {})
  }, [d.id])
  useEffect(() => {
    if (!open) return
    load()
    const t = setInterval(load, 1000)
    return () => clearInterval(t)
  }, [open, load])

  const prio = det ? det.files.map((f) => pending.get(f.index) ?? f.priority) : []
  async function change(idx: number[], v: number) {
    setPending((m) => { const x = new Map(m); idx.forEach((i) => x.set(i, v)); return x })
    await act(() => call('set_file_priority', { id: d.id, files: idx, priority: v }))
    load()
    setPending((m) => { const x = new Map(m); idx.forEach((i) => x.delete(i)); return x })
  }

  const tabs: { id: Tab; label: string; icon: typeof ListTree; tip: string; count?: number }[] = [
    { id: 'files', label: 'Files', icon: ListTree, tip: 'Pick which files download, and which come first.', count: det?.files.length },
    { id: 'peers', label: 'Peers', icon: Users, tip: 'Who you’re trading pieces with, and which of your networks each one is on.', count: det?.peers.length },
    { id: 'trackers', label: 'Trackers', icon: Radio, tip: 'The servers that tell you about other peers.', count: det?.trackers.length },
    { id: 'pieces', label: 'Pieces', icon: Grid3x3, tip: 'Which parts of the torrent are on your disk.' },
    { id: 'options', label: 'Speed & sharing', icon: Gauge, tip: 'Speed limits for this torrent, and when it stops sharing.' },
  ]

  return (
    <Dialog open={open} onOpenChange={onOpenChange} title={d.name} description={det?.infoHash ? `Info hash ${det.infoHash}` : undefined} xl>
      <div className="-mt-1 mb-4 flex gap-1 border-b border-line">
        {tabs.map((t) => (
          <Tip key={t.id} content={t.tip} side="bottom">
            <button
              type="button"
              onClick={() => setTab(t.id)}
              className={cn('relative flex items-center gap-1.5 px-3 pb-2.5 pt-1 text-[13px] transition-colors', tab === t.id ? 'text-fg' : 'text-muted hover:text-fg')}
            >
              <t.icon className="size-3.5" /> {t.label}
              {t.count != null && <span className="num rounded bg-white/[0.06] px-1 text-[10.5px] text-faint">{t.count}</span>}
              {tab === t.id && <motion.span layoutId="ttab" className="absolute inset-x-2 -bottom-px h-0.5 rounded-full bg-fg" transition={{ duration: 0.18, ease: [0.23, 1, 0.32, 1] }} />}
            </button>
          </Tip>
        ))}
      </div>

      <div className="min-h-[420px]">
      {!det ? (
        <div className="grid h-48 place-items-center"><Spinner /></div>
      ) : tab === 'files' ? (
        <TorrentFiles files={det.files} prio={prio} onChange={change} showProgress maxHeight="max-h-[52vh]" />
      ) : tab === 'peers' ? (
        <Peers det={det} links={links} running={d.status === 'running' || d.status === 'seeding'} />
      ) : tab === 'trackers' ? (
        <Trackers det={det} links={links} />
      ) : tab === 'pieces' ? (
        <Pieces det={det} running={d.status === 'running' || d.status === 'seeding'} />
      ) : (
        <Options d={d} />
      )}
      </div>
    </Dialog>
  )
}

function Dot({ name, links }: { name: string | null; links: Link[] }) {
  if (!name) return <span className="text-faint">–</span>
  const c = links.find((l) => l.name === name)?.color ?? '#71717a'
  return (
    <span className="flex items-center gap-1.5">
      <span className="size-1.5 rounded-full" style={{ background: c }} /> {name}
    </span>
  )
}

const th = 'px-3 py-2 text-left text-[11px] font-medium uppercase tracking-wide text-faint'
const td = 'px-3 py-2 text-[13px]'

function Peers({ det, links, running }: { det: TorrentDetail; links: Link[]; running: boolean }) {
  if (!running) return <Empty text="Start the torrent to see its peers." />
  if (det.peers.length === 0) return <Empty text="No peers connected yet. They show up as the trackers answer." />
  const perNet = new Map<string, number>()
  det.peers.forEach((p) => p.via && perNet.set(p.via, (perNet.get(p.via) ?? 0) + 1))
  return (
    <>
      {perNet.size > 0 && (
        <p className="mb-3 flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted">
          {[...perNet].map(([n, c]) => (
            <Tip key={n} content={`${c} peer${c === 1 ? '' : 's'} connected through ${n}'s tunnel`}>
              <span className="flex items-center gap-1.5"><Dot name={n} links={links} /> <span className="num text-faint">{c}</span></span>
            </Tip>
          ))}
        </p>
      )}
      <div className="max-h-[50vh] overflow-y-auto rounded-xl ring-1 ring-inset ring-line">
        <table className="w-full">
          <thead className="sticky top-0 bg-surface">
            <tr>
              <th className={th}>Address</th><th className={th}>Client</th>
              <th className={th}><Tip content="Which of your networks this peer is reached through."><span>Network</span></Tip></th>
              <th className={cn(th, 'text-right')}>Down</th><th className={cn(th, 'text-right')}>Up</th>
              <th className={cn(th, 'text-right')}><Tip content="Total received from this peer since it connected."><span>Received</span></Tip></th>
            </tr>
          </thead>
          <tbody>
            {det.peers.map((p) => {
              const dn = rate(p.down), up = rate(p.up)
              return (
                <tr key={p.addr} className="border-t border-line">
                  <td className={cn(td, 'num text-xs')}>{p.addr}</td>
                  <td className={cn(td, 'max-w-40 truncate text-muted')}>{p.client ?? '–'}</td>
                  <td className={td}><Dot name={p.via} links={links} /></td>
                  <td className={cn(td, 'num text-right')}>{p.down ? `${dn.v} ${dn.u}` : '–'}</td>
                  <td className={cn(td, 'num text-right text-muted')}>{p.up ? `${up.v} ${up.u}` : '–'}</td>
                  <td className={cn(td, 'num text-right text-muted')}>{bytes(p.downloaded)}</td>
                </tr>
              )
            })}
          </tbody>
        </table>
      </div>
    </>
  )
}

function Trackers({ det, links }: { det: TorrentDetail; links: Link[] }) {
  if (det.trackers.length === 0) return <Empty text="This torrent names no trackers. It can only find peers that other trackers or peers point to." />
  return (
    <div className="max-h-[50vh] overflow-y-auto rounded-xl ring-1 ring-inset ring-line">
      <table className="w-full">
        <thead className="sticky top-0 bg-surface">
          <tr><th className={th}>Tracker</th><th className={th}>Status</th><th className={th}>Via</th><th className={cn(th, 'text-right')}>Peers</th></tr>
        </thead>
        <tbody>
          {det.trackers.map((t) => (
            <tr key={t.url} className="border-t border-line">
              <td className={cn(td, 'num max-w-72 truncate text-xs')}><Tip content={t.url}><span>{t.url}</span></Tip></td>
              <td className={cn(td, t.status === 'Working' ? 'text-ok' : t.status.startsWith('Error') ? 'text-bad' : 'text-muted')}>
                <Tip content={t.at ? `Last answer ${new Date(t.at).toLocaleTimeString()}` : t.status}><span className="line-clamp-1">{t.status}</span></Tip>
              </td>
              <td className={td}><Dot name={t.via} links={links} /></td>
              <td className={cn(td, 'num text-right')}>{t.peers ?? '–'}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}

function Pieces({ det, running }: { det: TorrentDetail; running: boolean }) {
  if (!det.pieces) return <Empty text={running ? 'Checking the files on disk…' : 'Start the torrent to see its pieces.'} />
  const have = det.pieces.reduce((a, x) => a + x, 0) / det.pieces.length
  return (
    <div>
      <div className="grid gap-[3px]" style={{ gridTemplateColumns: 'repeat(40, minmax(0, 1fr))' }}>
        {det.pieces.map((x, i) => (
          <div key={i} className="aspect-square rounded-[2px]" style={{ background: x >= 1 ? 'var(--color-fg)' : x > 0 ? `color-mix(in oklab, var(--color-fg) ${Math.round(20 + x * 60)}%, transparent)` : 'rgba(255,255,255,0.06)' }} />
        ))}
      </div>
      <p className="mt-3 text-xs text-faint">
        <span className="num text-muted">{det.pieceCount}</span> pieces{det.pieceSize ? <> of <span className="num">{bytes(det.pieceSize)}</span></> : null} ·{' '}
        <span className="num text-muted">{Math.floor(have * 100)}%</span> on disk. Each square is a stretch of the torrent; brighter means more of it is here.
      </p>
    </div>
  )
}

function Empty({ text }: { text: string }) {
  return <p className="grid h-40 place-items-center px-6 text-center text-sm text-muted">{text}</p>
}

const kbps = (b: number) => (b ? String(Math.round(b / 1024)) : '')

function Options({ d }: { d: Download }) {
  const act = useAction()
  const { s } = useStore()
  const [down, setDown] = useState(kbps(d.down_limit))
  const [up, setUp] = useState(kbps(d.up_limit))
  const [mode, setMode] = useState(d.ratio_limit == null ? 'global' : d.ratio_limit < 0 ? 'never' : 'at')
  const [ratio, setRatio] = useState(d.ratio_limit != null && d.ratio_limit >= 0 ? String(d.ratio_limit) : '1')
  const g = s?.settings.seedRatio
  const want = (m = mode) => ({
    down: (parseInt(down) || 0) * 1024,
    up: (parseInt(up) || 0) * 1024,
    ratio: m === 'global' ? null : m === 'never' ? -1 : Math.max(0, parseFloat(ratio) || 0),
  })
  const cur = { down: d.down_limit, up: d.up_limit, ratio: d.ratio_limit }
  const dirty = JSON.stringify(want()) !== JSON.stringify(cur)
  const save = (m = mode) => {
    const w = want(m)
    if (JSON.stringify(w) === JSON.stringify(cur)) return
    act(() => call('set_torrent_limits', { id: d.id, ...w }), 'Saved')
  }
  return (
    <div className="grid gap-5 sm:grid-cols-2">
      <div>
        <Label help="Only this torrent. Leave empty for no limit. The limit for all torrents together is in Settings.">Download limit</Label>
        <div className="relative"><input className={cn(inputCls, 'num pr-14')} inputMode="numeric" value={down} onChange={(e) => setDown(e.target.value.replace(/\D/g, ''))} onBlur={() => save()} onKeyDown={(e) => e.key === 'Enter' && save()} placeholder="No limit" /><span className="absolute right-3 top-1/2 -translate-y-1/2 text-xs text-faint">KB/s</span></div>
      </div>
      <div>
        <Label help="How fast this torrent may send to other peers. Leave empty for no limit.">Upload limit</Label>
        <div className="relative"><input className={cn(inputCls, 'num pr-14')} inputMode="numeric" value={up} onChange={(e) => setUp(e.target.value.replace(/\D/g, ''))} onBlur={() => save()} onKeyDown={(e) => e.key === 'Enter' && save()} placeholder="No limit" /><span className="absolute right-3 top-1/2 -translate-y-1/2 text-xs text-faint">KB/s</span></div>
      </div>
      <div>
        <Label help="After it finishes, a torrent keeps sending pieces to others (sharing). The ratio is uploaded ÷ size: 1 means you gave back as much as you took.">Stop sharing</Label>
        <Select
          value={mode}
          onValueChange={(m) => { setMode(m); save(m) }}
          placeholder="Choose"
          tip="When this torrent stops sharing after it finishes."
          items={[
            { value: 'global', label: 'Like the Settings page', hint: g ? `at ${g}` : 'never' },
            { value: 'at', label: 'At a ratio of…' },
            { value: 'never', label: 'Never, keep sharing' },
          ]}
        />
      </div>
      <div className={cn(mode !== 'at' && 'pointer-events-none opacity-40')}>
        <Label help="For example 1.0 stops once you uploaded as much as the torrent’s size; 0 stops as soon as it finishes.">Ratio</Label>
        <input className={cn(inputCls, 'num')} inputMode="decimal" value={ratio} onChange={(e) => setRatio(e.target.value.replace(/[^\d.]/g, ''))} onBlur={() => save()} onKeyDown={(e) => e.key === 'Enter' && save()} />
      </div>
      <p className="text-xs text-faint sm:col-span-2">
        Shared so far: <span className="num text-muted">{bytes(d.uploaded)}</span>, ratio <span className="num text-muted">{d.ratio.toFixed(2)}</span>. Peers can't connect to you through the tunnels, so sharing only reaches peers you connect to.
      </p>
      <div className="flex justify-end sm:col-span-2">
        <SaveButton dirty={dirty} onClick={() => save()} tip="Apply these limits to this torrent now. They also save by themselves when you leave a box." />
      </div>
    </div>
  )
}
