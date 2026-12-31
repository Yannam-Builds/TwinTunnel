// Picking a torrent's files before it starts, and the details of a torrent (files, peers,
// trackers, pieces, limits).
import { createContext, useContext, useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { motion } from 'motion/react'
import { Gauge, Grid3x3, ListTree, Radio, Users } from 'lucide-react'
import { toast } from 'sonner'
import type { Download, Link, TorrentDetail } from '../lib/api'

type Net = Pick<Link, 'id' | 'name' | 'color'>
import { bytes, call, rate } from '../lib/api'
import { share, useAction, useStore } from '../lib/store'
import { Button, Dialog, Label, Select, Spinner, Tip, cn, inputCls } from './ui'
import { TorrentFiles } from './TorrentFiles'
import { ViewportRows } from './ViewportRows'
import { SaveButton } from '../pages/Settings'

// ---- the picker shown when a torrent is added ----

const ChooserCtx = createContext<(id: string) => void>(() => {})
export const useChooseFiles = () => useContext(ChooserCtx)
const chooserKey = 'tt.torrent.chooser'
type Choice = { id: string; draft?: number[] }

function savedChoices(): Choice[] {
  try {
    const list: unknown = JSON.parse(localStorage.getItem(chooserKey) ?? '[]')
    if (!Array.isArray(list)) return []
    return list.filter((item): item is Choice => typeof item?.id === 'string' &&
      (item.draft === undefined || Array.isArray(item.draft) && item.draft.every((p: unknown) => p === 0 || p === 1 || p === 2 || p === 3)))
  } catch { return [] }
}

export function ChooseFilesProvider({ children }: { children: React.ReactNode }) {
  const { s } = useStore()
  const [queue, setQueue] = useState(savedChoices)
  const current = useRef(queue)
  const choice = queue[0]
  const update = useCallback((change: (queue: Choice[]) => Choice[]) => {
    current.current = change(current.current)
    if (current.current.length) localStorage.setItem(chooserKey, JSON.stringify(current.current))
    else localStorage.removeItem(chooserKey)
    setQueue(current.current)
  }, [])
  const enqueue = useCallback((id: string) => update(queue => queue.some(entry => entry.id === id) ? queue : [...queue, { id }]), [update])
  const draft = useCallback((id: string, draft: number[]) => update(queue => queue.map(entry => entry.id === id ? { id, draft } : entry)), [update])
  const close = useCallback((id: string) => update(queue => queue.filter(entry => entry.id !== id)), [update])
  return (
    <ChooserCtx.Provider value={enqueue}>
      {children}
      {choice && !s?.restartRequired && <ChooseFilesDialog key={choice.id} choice={choice} onDraft={draft} onClose={close} />}
    </ChooserCtx.Provider>
  )
}

function ChooseFilesDialog({ choice, onDraft, onClose }: { choice: Choice; onDraft: (id: string, draft: number[]) => void; onClose: (id: string) => void }) {
  const { id } = choice
  const { s, refresh } = useStore()
  const [det, setDet] = useState<TorrentDetail | null>(null)
  const [error, setError] = useState<string>()
  const [attempt, retry] = useState(0)
  const [busy, setBusy] = useState(false)
  const prio = choice.draft?.length === det?.files.length ? choice.draft ?? [] : det?.files.map(f => f.priority) ?? []
  const d = s?.downloads.find((x) => x.id === id)

  useEffect(() => {
    let active = true
    setError(undefined)
    call<TorrentDetail>('torrent_detail', { id })
      .then((r) => {
        if (!active) return
        if (!r.files.length) throw new Error('The torrent file list is unavailable.')
        setDet(r)
      })
      .catch((e) => {
        if (!active) return
        if ((e as Error).message === 'no such download') onClose(id)
        else setError((e as Error).message)
      })
    return () => { active = false }
  }, [id, attempt, onClose])

  const change = (idx: number[], v: number) => {
    if (busy) return
    const next = [...prio]
    for (const i of idx) next[i] = v
    onDraft(id, next)
  }
  const none = useMemo(() => prio.length > 0 && prio.every((p) => p === 0), [prio])
  const picked = useMemo(() => det ? det.files.reduce((a, f, i) => a + ((prio[i] ?? 1) > 0 ? f.size - f.done : 0), 0) : 0, [det, prio])
  const free = det?.freeSpace ?? null
  const tooBig = free !== null && picked > free

  async function finish(run: boolean) {
    if (busy || !det || none || (run && tooBig)) return
    setBusy(true)
    try {
      await call('confirm_torrent', { id, priorities: prio, start: run })
      onClose(id)
      await refresh()
      toast.success(run ? `Downloading ${d?.name ?? 'torrent'}` : `Added ${d?.name ?? 'torrent'}, paused`)
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setBusy(false)
    }
  }

  async function discard() {
    if (busy) return
    setBusy(true)
    try {
      await call('remove_download', { id, deleteFiles: false })
      onClose(id)
      await refresh()
    } catch (e) {
      toast.error((e as Error).message)
    } finally { setBusy(false) }
  }

  return (
    <Dialog
      open
      dismissible={false}
      onOpenChange={() => {}}
      title={d?.name ?? 'Torrent'}
      description={`Tick what to download. Saving to ${det?.savePath ?? d?.dir ?? 'your download folder'}.`}
      xl
    >
      {det ? (
        <TorrentFiles files={det.files} prio={prio} onChange={change} />
      ) : error ? (
        <DetailError message={error} retry={() => retry(n => n + 1)} />
      ) : (
        <div className="grid h-40 place-items-center text-sm text-muted"><Spinner /></div>
      )}
      {det && free !== null && <SpaceLine need={picked} free={free} />}
      <div className="mt-5 flex items-center justify-between gap-2">
        <div className="flex gap-1">
          <Button variant="ghost" onClick={discard} disabled={busy} tip="Remove this torrent from Downloads">Don’t add</Button>
          <Button variant="ghost" onClick={() => onClose(id)} disabled={busy} tip="Close this for now. It waits in Downloads until you press Choose files.">Decide later</Button>
        </div>
        <div className="flex gap-2">
          <Button onClick={() => finish(false)} disabled={busy || none || !det} tip="Add it to the list paused, with these files picked. Press play when you want it.">Add paused</Button>
          <Button variant="primary" onClick={() => finish(true)} disabled={busy || none || !det || tooBig} tip={none ? 'Tick at least one file first.' : tooBig ? 'The ticked files don’t fit on this drive. Untick some, or free up space.' : 'Start downloading the ticked files.'}>
            {busy && <Spinner />} Start download
          </Button>
        </div>
      </div>
    </Dialog>
  )
}

function DetailError({ message, retry }: { message: string; retry: () => void }) {
  return <div className="flex min-h-40 flex-col items-center justify-center gap-3 text-sm text-muted">
    <p>{message}</p>
    <Button size="sm" onClick={retry} tip="Try loading the torrent details again">Retry</Button>
  </div>
}

/** How much the ticked files need against what's free on the drive. */
export function SpaceLine({ need, free }: { need: number; free: number }) {
  const over = need > free
  const frac = free > 0 ? Math.min(1, need / free) : 1
  return (
    <div className="mt-4">
      <div className="flex items-baseline justify-between text-xs">
        <span className={cn('num', over ? 'text-bad' : 'text-muted')}>
          {over ? `Needs ${bytes(need)}, ${bytes(need - free)} more than is free` : `Needs ${bytes(need)}`}
        </span>
        <span className="num text-faint">{bytes(free)} free on this drive</span>
      </div>
      <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-white/[0.06]">
        <div className={cn('h-full rounded-full transition-[width] duration-200', over ? 'bg-bad' : frac > 0.8 ? 'bg-amber-300' : 'bg-fg/70')} style={{ width: `${frac * 100}%` }} />
      </div>
    </div>
  )
}

// ---- details ----

type Tab = 'files' | 'peers' | 'trackers' | 'pieces' | 'options'

export function TorrentDetails({ d, links, open, onOpenChange, initialTab = 'files' }: { d: Download; links: Net[]; open: boolean; onOpenChange: (o: boolean) => void; initialTab?: Tab }) {
  const [tab, setTab] = useState<Tab>(initialTab)
  const [det, setDet] = useState<TorrentDetail | null>(null)
  const [loaded, setLoaded] = useState<Tab>()
  const [error, setError] = useState<{ tab: Tab; message: string }>()
  // priorities changed here but not yet confirmed by the engine
  const [pending, setPending] = useState<Map<number, number>>(new Map())
  const act = useAction()

  const reload = useRef<() => Promise<void>>(async () => {})
  useEffect(() => {
    if (!open) return
    let disposed = false
    let timer: ReturnType<typeof setTimeout> | undefined
    let pending: Promise<void> | null = null
    const load = () => {
      if (pending) return pending
      pending = call<TorrentDetail>('torrent_detail', { id: d.id, section: tab }).then(detail => {
        if (disposed) return
        setLoaded(tab)
        setError(undefined)
        setDet(previous => previous ? share(previous, {
          ...detail,
          files: tab === 'files' ? detail.files : previous.files,
          peers: tab === 'peers' ? detail.peers : previous.peers,
          trackers: tab === 'trackers' ? detail.trackers : previous.trackers,
          pieces: tab === 'pieces' ? detail.pieces : previous.pieces,
          pieceCount: tab === 'pieces' ? detail.pieceCount : previous.pieceCount,
        }) : detail)
      }).catch(e => { if (!disposed) setError({ tab, message: (e as Error).message }) }).finally(() => { pending = null })
      return pending
    }
    const tick = async () => {
      if (document.visibilityState !== 'hidden' || window.__ttFixture) await load()
      if (!disposed && tab !== 'options') timer = setTimeout(tick, 1000)
    }
    reload.current = async () => {
      if (pending) await pending
      if (!disposed) await load()
    }
    void tick()
    return () => {
      disposed = true
      clearTimeout(timer)
    }
  }, [d.id, open, tab])

  const files = det?.files
  const prio = useMemo(() => files ? files.map((f) => pending.get(f.index) ?? f.priority) : [], [files, pending])
  const change = useCallback(async (idx: number[], v: number) => {
    setPending((m) => { const x = new Map(m); idx.forEach((i) => x.set(i, v)); return x })
    await act(() => call('set_file_priority', { id: d.id, files: idx, priority: v }))
    await reload.current()
    setPending((m) => { const x = new Map(m); idx.forEach((i) => x.delete(i)); return x })
  }, [act, d.id])

  const tabs: { id: Tab; label: string; icon: typeof ListTree; tip: string; count?: number }[] = [
    { id: 'files', label: 'Files', icon: ListTree, tip: 'Pick which files download, and which come first.', count: loaded === 'files' && tab === 'files' ? det?.files.length : undefined },
    { id: 'peers', label: 'Peers', icon: Users, tip: 'Who you’re trading pieces with, and which of your networks each one is on.', count: loaded === 'peers' && tab === 'peers' ? det?.peers.length : undefined },
    { id: 'trackers', label: 'Trackers', icon: Radio, tip: 'The servers that tell you about other peers.', count: loaded === 'trackers' && tab === 'trackers' ? det?.trackers.length : undefined },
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
              onClick={() => { if (t.id !== tab) { setLoaded(undefined); setTab(t.id) } }}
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
      {error?.tab === tab ? (
        <DetailError message={error.message} retry={() => { setError(undefined); void reload.current() }} />
      ) : !det || loaded !== tab ? (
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

function Dot({ name, links }: { name: string | null; links: Net[] }) {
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

const peerColumns = 'grid min-w-[640px] grid-cols-[1.25fr_1fr_1fr_0.85fr_0.85fr_0.85fr]'

function Peers({ det, links, running }: { det: TorrentDetail; links: Net[]; running: boolean }) {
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
      <div data-viewport-scroll role="table" aria-label="Torrent peers" aria-rowcount={det.peers.length + 1} className="max-h-[50vh] overflow-y-auto rounded-xl ring-1 ring-inset ring-line">
        <div role="row" className={cn(peerColumns, 'sticky top-0 z-10 bg-surface')}>
          <div role="columnheader" className={th}>Address</div><div role="columnheader" className={th}>Client</div>
          <div role="columnheader" className={th}><Tip content="Which of your networks this peer is reached through."><span>Network</span></Tip></div>
          <div role="columnheader" className={cn(th, 'text-right')}>Down</div><div role="columnheader" className={cn(th, 'text-right')}>Up</div>
          <div role="columnheader" className={cn(th, 'text-right')}><Tip content="Total received from this peer since it connected."><span>Received</span></Tip></div>
        </div>
        <ViewportRows items={det.peers} rowHeight={36} itemKey={p => p.addr} render={p => {
          const dn = rate(p.down), up = rate(p.up)
          return (
            <div role="row" className={cn(peerColumns, 'h-9 items-center border-t border-line')}>
              <div role="cell" className={cn(td, 'num truncate text-xs')} title={p.addr}>{p.addr}</div>
              <div role="cell" className={cn(td, 'truncate text-muted')}>{p.client ?? '–'}</div>
              <div role="cell" className={cn(td, 'truncate')}><Dot name={p.via} links={links} /></div>
              <div role="cell" className={cn(td, 'num truncate text-right')}>{p.down ? `${dn.v} ${dn.u}` : '–'}</div>
              <div role="cell" className={cn(td, 'num truncate text-right text-muted')}>{p.up ? `${up.v} ${up.u}` : '–'}</div>
              <div role="cell" className={cn(td, 'num truncate text-right text-muted')}>{bytes(p.downloaded)}</div>
            </div>
          )
        }} />
      </div>
    </>
  )
}

function Trackers({ det, links }: { det: TorrentDetail; links: Net[] }) {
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

const kbps = (b: number) => (b ? String(b / 1024) : '')

function decimal(text: string) {
  const value = text.trim()
  return /^(?:\d+(?:[.,]\d+)?|[.,]\d+)$/.test(value) ? Number(value.replace(',', '.')) : NaN
}

function Options({ d }: { d: Download }) {
  const act = useAction()
  const { s } = useStore()
  const [down, setDown] = useState(kbps(d.down_limit))
  const [up, setUp] = useState(kbps(d.up_limit))
  const [mode, setMode] = useState(d.ratio_limit == null ? 'global' : d.ratio_limit < 0 ? 'never' : 'at')
  const [ratio, setRatio] = useState(d.ratio_limit != null && d.ratio_limit >= 0 ? String(d.ratio_limit) : '1')
  const g = s?.settings.seedRatio
  const want = (m = mode) => ({
    down: down.trim() ? Math.round(decimal(down) * 1024) : 0,
    up: up.trim() ? Math.round(decimal(up) * 1024) : 0,
    ratio: m === 'global' ? null : m === 'never' ? -1 : decimal(ratio),
  })
  const valid = (w: ReturnType<typeof want>) => Number.isSafeInteger(w.down) && Number.isSafeInteger(w.up) &&
    (w.ratio === null || Number.isFinite(w.ratio))
  const cur = { down: d.down_limit, up: d.up_limit, ratio: d.ratio_limit }
  const w = want()
  const dirty = valid(w) && JSON.stringify(w) !== JSON.stringify(cur)
  const save = (m = mode) => {
    const w = want(m)
    if (!valid(w) || JSON.stringify(w) === JSON.stringify(cur)) return
    act(() => call('set_torrent_limits', { id: d.id, ...w }), 'Saved')
  }
  return (
    <div className="grid gap-5 sm:grid-cols-2">
      <div>
        <Label help="Only this torrent. Leave empty for no limit. The limit for all torrents together is in Settings.">Download limit</Label>
        <div className="relative"><input title="Set the download limit in KB/s" className={cn(inputCls, 'num pr-14')} inputMode="decimal" value={down} onChange={(e) => setDown(e.target.value)} onBlur={() => save()} onKeyDown={(e) => e.key === 'Enter' && save()} placeholder="No limit" /><span className="absolute right-3 top-1/2 -translate-y-1/2 text-xs text-faint">KB/s</span></div>
      </div>
      <div>
        <Label help="How fast this torrent may send to other peers. Leave empty for no limit.">Upload limit</Label>
        <div className="relative"><input title="Set the upload limit in KB/s" className={cn(inputCls, 'num pr-14')} inputMode="decimal" value={up} onChange={(e) => setUp(e.target.value)} onBlur={() => save()} onKeyDown={(e) => e.key === 'Enter' && save()} placeholder="No limit" /><span className="absolute right-3 top-1/2 -translate-y-1/2 text-xs text-faint">KB/s</span></div>
      </div>
      <div>
        <Label help="After it finishes, a torrent keeps sending pieces to others (sharing). The ratio is uploaded ÷ size: 1 means you gave back as much as you took.">Stop sharing</Label>
        <Select
          value={mode}
          onValueChange={(m) => { setMode(m); save(m) }}
          placeholder="Choose"
          tip="When this torrent stops sharing after it finishes."
          items={[
            { value: 'global', label: 'Like the Settings page', hint: g != null ? `at ${g}` : 'never' },
            { value: 'at', label: 'At a ratio of…' },
            { value: 'never', label: 'Never, keep sharing' },
          ]}
        />
      </div>
      <div className={cn(mode !== 'at' && 'opacity-40')}>
        <Label help="For example 1.0 stops once you uploaded as much as the torrent’s size; 0 stops as soon as it finishes.">Ratio</Label>
        <input title="Set the ratio at which this torrent stops sharing" disabled={mode !== 'at'} className={cn(inputCls, 'num')} inputMode="decimal" value={ratio} onChange={(e) => setRatio(e.target.value)} onBlur={() => save()} onKeyDown={(e) => e.key === 'Enter' && save()} />
      </div>
      {!valid(w) && <p className="text-xs text-bad sm:col-span-2">Enter a valid non-negative number. Use a dot or comma for decimals.</p>}
      <p className="text-xs text-faint sm:col-span-2">
        Shared so far: <span className="num text-muted">{bytes(d.uploaded)}</span>, ratio <span className="num text-muted">{d.ratio.toFixed(2)}</span>. Peers can't connect to you through the tunnels, so sharing only reaches peers you connect to.
      </p>
      <div className="flex justify-end sm:col-span-2">
        <SaveButton dirty={dirty} onClick={() => save()} tip="Apply these limits to this torrent now. They also save by themselves when you leave a box." />
      </div>
    </div>
  )
}
