import { useEffect, useMemo, useState, useSyncExternalStore } from 'react'

import { toast } from 'sonner'
import { ArrowDownToLine, ArrowUpRight, Bookmark, Copy, FileDown, FileUp, History, Plus, Search as SearchIcon, SlidersHorizontal, Trash2, TriangleAlert, X } from 'lucide-react'
import type { Page } from '../App'
import { bytes, call, openUrl, pickFolder, pickText, saveText } from '../lib/api'
import { useAction, useStore } from '../lib/store'
import { Button, Card, Dialog, IconButton, Label, Select, Spinner, Switch, Tip, cn, inputCls } from '../components/ui'
import { PageHeader } from '../components/PageHeader'
import { ViewportRows } from '../components/ViewportRows'
import { useChooseFiles } from '../components/TorrentDialogs'

export type Hit = {
  provider: string; providerId: string; name: string; magnet: string; magnetPage: string | null; infoHash: string
  size: number | null; seeders: number | null; peers: number | null; uploaded: number | null
  category: string; details: string | null; magnetPageKey?: string; warning?: string
}
type Outcome = { hits: Hit[]; errors: { provider: string; message: string; challenged: boolean }[]; asked: string[] }
type Provider = { id: string; name: string; url: string; categories: string[]; defaultOn: boolean; note: string | null; nsfw: boolean; cloudflare: boolean; on: boolean }
type Indexer = { id: string; name: string; url: string; categories: string[]; on: boolean; local: boolean }
type Settings = {
  providers: Provider[]; safe: boolean; doh: string | null; dohServers: { id: string; name: string }[]
  indexers: Indexer[]; history: string[]; keepHistory: boolean; bookmarks: Hit[]
}

const CATEGORIES = [
  { value: 'all', label: 'Everything' },
  { value: 'movies', label: 'Movies' },
  { value: 'series', label: 'TV' },
  { value: 'anime', label: 'Anime' },
  { value: 'music', label: 'Music' },
  { value: 'apps', label: 'Apps' },
  { value: 'games', label: 'Games' },
  { value: 'books', label: 'Books' },
  { value: 'other', label: 'Other' },
  { value: 'porn', label: 'Adult' },
]
const catLabel = (c: string) => CATEGORIES.find((x) => x.value === c)?.label ?? c

const SORTS = [
  { value: 'seeders', label: 'Most seeded' },
  { value: 'newest', label: 'Newest' },
  { value: 'largest', label: 'Largest' },
  { value: 'smallest', label: 'Smallest' },
  { value: 'name', label: 'Name' },
]

function sortHits(hits: Hit[], by: string) {
  const s = [...hits]
  if (by === 'newest') s.sort((a, b) => (b.uploaded ?? 0) - (a.uploaded ?? 0))
  else if (by === 'largest') s.sort((a, b) => (b.size ?? 0) - (a.size ?? 0))
  else if (by === 'smallest') s.sort((a, b) => (a.size ?? Infinity) - (b.size ?? Infinity))
  else if (by === 'name') s.sort((a, b) => a.name.localeCompare(b.name))
  else s.sort((a, b) => (b.seeders ?? -1) - (a.seeders ?? -1))
  return s
}

function age(unix: number | null) {
  if (!unix) return null
  const d = Math.max(0, Date.now() / 1000 - unix) / 86400
  if (d < 1) return 'today'
  if (d < 30) return `${Math.floor(d)}d ago`
  if (d < 365) return `${Math.floor(d / 30)}mo ago`
  return `${Math.floor(d / 365)}y ago`
}

const keyOf = (h: Hit) => {
  if (h.infoHash || !h.magnetPage) return h.infoHash || h.name
  try {
    const url = new URL(h.magnetPage)
    url.username = ''
    url.password = ''
    for (const key of [...url.searchParams.keys()]) {
      if (['apikey', 'jackett_apikey', 'api_key'].includes(key.toLowerCase())) url.searchParams.delete(key)
    }
    url.search = url.searchParams.toString()
    return url.href
  } catch { return h.magnetPage }
}

function safeHit(h: Hit, cfg: Settings | null) {
  return h.category !== 'porn' && !cfg?.providers.some(p => p.id === h.providerId && p.nsfw)
}

// A search or bookmark change can finish while the page is away.
type Session = { query: string; category: string; out: Outcome | null; sort: string; view: 'results' | 'saved'; busy: boolean; cfg: Settings | null }
let last: Session = { query: '', category: 'all', out: null, sort: 'seeders', view: 'results', busy: false, cfg: null }
const listeners = new Set<() => void>()
const subscribe = (fn: () => void) => { listeners.add(fn); return () => { listeners.delete(fn) } }
const session = () => last
let searchId = 0
let settingsVersion = 0
function update(patch: Partial<Session>) {
  last = { ...last, ...patch }
  listeners.forEach(fn => fn())
}
function setCfg(cfg: Settings) {
  settingsVersion++
  if (cfg.safe && last.cfg?.safe === false) {
    searchId++
    update({ cfg, busy: false, category: last.category === 'porn' ? 'all' : last.category })
  } else {
    update({ cfg })
  }
}

export function Search({ go }: { go: (p: Page) => void }) {
  const { s, refresh } = useStore()
  const act = useAction()
  const choose = useChooseFiles()
  const { query, category, out, sort, view, busy, cfg } = useSyncExternalStore(subscribe, session)
  const [adding, setAdding] = useState<string | null>(null)
  const [settingsOpen, setSettingsOpen] = useState(false)
  const [settingsError, setSettingsError] = useState<string>()
  const [loadingSettings, setLoadingSettings] = useState(false)
  const [historyOpen, setHistoryOpen] = useState(false)

  async function loadSettings() {
    const version = settingsVersion
    setLoadingSettings(true)
    try {
      const settings = await call<Settings>('search_settings')
      if (version === settingsVersion) setCfg(settings)
      setSettingsError(undefined)
    } catch (e) {
      setSettingsError((e as Error).message)
    } finally { setLoadingSettings(false) }
  }
  useEffect(() => { if (!last.cfg) void loadSettings() }, [])

  const usable = s?.links.filter((l) => l.usable).length ?? 0
  const safe = cfg?.safe ?? true
  const on = (cfg?.providers.filter((p) => p.on && !(safe && p.nsfw)).length ?? 0) + (cfg?.indexers.filter((i) => i.on).length ?? 0)
  const saved = useMemo(() => new Set((cfg?.bookmarks ?? []).map(keyOf)), [cfg])
  const cats = CATEGORIES.filter((c) => !(safe && c.value === 'porn'))
  async function run(q = query) {
    if (!q.trim() || last.busy || !on) return
    const id = ++searchId
    update({ query: q, view: 'results', busy: true })
    setHistoryOpen(false)
    const r = await act(() => call<Outcome>('search', { query: q.trim(), category }))
    if (id !== searchId) return
    update({ busy: false, ...(r ? { out: r } : {}) })
    await loadSettings()
  }

  async function download(h: Hit) {
    setAdding(keyOf(h))
    let t: ReturnType<typeof toast.loading> | undefined
    try {
      const dir = s?.settings.askDownloadFolder ? await pickFolder(s.settings.downloadDir) : undefined
      if (dir === null || (last.cfg?.safe !== false && !safeHit(h, last.cfg))) return
      if (h.warning) toast.warning(h.warning)
      t = toast.loading(h.magnet ? 'Getting the torrent’s file list…' : `Getting the magnet from ${h.provider}…`)
      // added paused, so the file picker comes up first, same as a pasted magnet
      const r = await call<{ id: string }>('download_hit', { magnet: h.magnet, page: h.magnetPage, providerId: h.providerId, pageKey: h.magnetPageKey, name: h.name, dir })
      await refresh()
      go('downloads')
      choose(r.id)
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      if (t !== undefined) toast.dismiss(t)
      setAdding(null)
    }
  }

  async function bookmark(h: Hit, v: boolean) {
    const r = await act(() => call<Settings>('bookmark', { hit: h, on: v }))
    if (r) setCfg(r)
  }

  const allowed = (hits: Hit[]) => safe ? hits.filter(h => safeHit(h, cfg)) : hits
  const results = allowed(out?.hits ?? [])
  const bookmarks = allowed(cfg?.bookmarks ?? [])
  const shown = sortHits(view === 'saved' ? bookmarks : results, sort)
  const errors = out?.errors ?? []

  return (
    <>
      <PageHeader title="Search" sub="Search the providers you enable. Add your own Torznab indexer in Search settings to get started." />

      <Card className="p-4">
        <form onSubmit={(e) => { e.preventDefault(); run() }} className="flex items-center gap-2">
          <div className="relative min-w-0 flex-1" onBlur={e => { if (!e.currentTarget.contains(e.relatedTarget)) setHistoryOpen(false) }}>
            <SearchIcon className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-faint" />
            <input
              autoFocus
              className={cn(inputCls, 'pl-9')}
              value={query}
              onChange={(e) => update({ query: e.target.value })}
              onFocus={() => setHistoryOpen(true)}
              onKeyDown={(e) => { if (e.key === 'Escape') setHistoryOpen(false) }}
              placeholder="Search torrents"
              title="Enter words to find torrents"
            />
            {historyOpen && !!cfg?.history.length && (
              <div className="absolute inset-x-0 top-[calc(100%+6px)] z-20 overflow-hidden rounded-xl bg-surface-2 p-1 shadow-2xl ring-1 ring-line-strong">
                {cfg.history.filter((h) => !query || h.toLowerCase().includes(query.toLowerCase())).slice(0, 8).map((h) => (
                  <div key={h} className="group flex items-center rounded-lg hover:bg-white/[0.05]">
                    <button type="button" title="Search for these words again" onMouseDown={(e) => e.preventDefault()} onClick={() => run(h)} className="flex min-w-0 flex-1 items-center gap-2.5 px-2.5 py-1.5 text-left text-sm">
                      <History className="size-3.5 shrink-0 text-faint" /> <span className="truncate">{h}</span>
                    </button>
                    <button type="button" title="Remove this search from history" aria-label="Forget this search" onMouseDown={(e) => e.preventDefault()} onClick={async () => {
                      const r = await act(() => call<Settings>('forget_search', { query: h }))
                      if (r) setCfg(r)
                    }} className="mr-1 grid size-6 place-items-center rounded-md text-faint opacity-0 transition hover:text-fg focus-visible:opacity-100 group-hover:opacity-100">
                      <X className="size-3.5" />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
          <div className="w-36">
            <Select value={category} onValueChange={category => update({ category })} placeholder="Category" items={cats} tip="Only ask the sites that have this kind of torrent." />
          </div>
          <Button type="button" disabled={!cfg && loadingSettings} onClick={() => { setSettingsOpen(true); if (!cfg) void loadSettings() }} tip={cfg ? 'Sites, your own indexers, safe mode and DNS.' : 'Load search settings.'}>
            <SlidersHorizontal className="size-4" /> {on ? <><span className="num">{on}</span> sources</> : "Add a source"}
          </Button>
          <Button type="submit" variant="primary" disabled={!query.trim() || busy || on === 0} tip={on === 0 ? 'Add or enable at least one search source.' : usable === 0 ? 'No network is up, so the search may not get out.' : 'Ask every site you switched on, all at once.'}>
            {busy ? <Spinner /> : <SearchIcon className="size-4" />} Search
          </Button>
        </form>
        {settingsError && <p className="mt-3 text-xs text-bad">
          Couldn’t load search settings. {settingsError} <Button size="sm" onClick={loadSettings} disabled={loadingSettings} tip="Try loading search settings again">Retry</Button>
        </p>}
        {usable === 0 && (
          <p className="mt-3 text-xs text-amber-300">
            No network is up. <button title="Open Networks" className="underline underline-offset-2" onClick={() => go('networks')}>Switch one on</button> so the search can get out.
          </p>
        )}
        {out && view === 'results' && (
          <p className="mt-3 text-xs text-faint">
            <span className="num">{results.length}</span> result{results.length === 1 ? '' : 's'} from {out.asked.length - errors.length} of {out.asked.length} sites
            {errors.length > 0 && (
              <Tip content={<div className="space-y-1">{errors.map((e) => <div key={e.provider}><span className="text-fg">{e.provider}</span>: {e.message}</div>)}</div>}>
                <span className="ml-1 cursor-default text-amber-300 underline decoration-dotted underline-offset-2">
                  · {errors.length === 1 ? `${errors[0].provider} didn’t answer` : `${errors.length} didn’t answer`}
                </span>
              </Tip>
            )}
          </p>
        )}
      </Card>

      <div className="mt-6 flex items-center gap-2">
        <div className="flex rounded-lg bg-white/[0.04] p-0.5 ring-1 ring-inset ring-line">
          {(['results', 'saved'] as const).map((v) => (
            <button key={v} title={v === 'results' ? 'Show search results' : 'Show saved bookmarks'} onClick={() => update({ view: v })} className={cn('rounded-md px-3 py-1 text-[13px] transition-colors', view === v ? 'bg-white/[0.09] text-fg' : 'text-muted hover:text-fg')}>
              {v === 'results' ? 'Results' : <>Saved <span className="num text-faint">{bookmarks.length}</span></>}
            </button>
          ))}
        </div>
        {view === 'saved' && <BookmarkFiles onChange={setCfg} />}
        <div className="ml-auto w-40">
          <Select value={sort} onValueChange={sort => update({ sort })} placeholder="Sort" items={SORTS} tip="Order the list." />
        </div>
      </div>

      <div className="mt-3 space-y-2">
        <ViewportRows items={shown} rowHeight={72} itemKey={keyOf} render={h => (
          <div className="pb-2">
            <Card className="flex items-center gap-1.5 px-4 py-3">
              <div className="mr-2 min-w-0 flex-1">
                <div className="truncate text-sm" title={h.name}>{h.name}</div>
                <div className="num mt-1 flex flex-wrap items-center gap-x-3 gap-y-0.5 text-xs text-faint">
                  <span className={cn((h.seeders ?? 0) > 0 ? 'text-ok' : 'text-faint')}>{h.seeders ?? '–'} seeding</span>
                  {h.peers != null && <span>{h.peers} downloading</span>}
                  {h.size != null && <span className="text-muted">{bytes(h.size)}</span>}
                  {age(h.uploaded) && <span>{age(h.uploaded)}</span>}
                  {h.category !== 'other' && h.category !== 'all' && <span>{catLabel(h.category)}</span>}
                  <span>{h.provider}</span>
                </div>
              </div>
              <IconButton tip={saved.has(keyOf(h)) ? 'Remove from Saved.' : 'Save it for later.'} onClick={() => bookmark(h, !saved.has(keyOf(h)))}>
                <Bookmark className={cn('size-4', saved.has(keyOf(h)) && 'fill-fg text-fg')} />
              </IconButton>
              {/* fixed slots, so the buttons line up from row to row */}
              {h.magnet ? (
                <IconButton tip="Copy the magnet link." onClick={() => act(() => navigator.clipboard.writeText(h.magnet), 'Magnet copied')}>
                  <Copy className="size-4" />
                </IconButton>
              ) : <span className="size-8 shrink-0" aria-hidden />}
              {h.details ? (
                <IconButton tip="Open the torrent’s page on the site." onClick={() => act(() => openUrl(h.details!))}>
                  <ArrowUpRight className="size-4" />
                </IconButton>
              ) : <span className="size-8 shrink-0" aria-hidden />}
              <Button size="sm" className="ml-1.5" onClick={() => download(h)} disabled={adding !== null} tip={h.magnet ? 'Fetch the file list, then pick what to download.' : 'This site lists the magnet on the torrent’s page: it’s fetched first, then you pick the files.'}>
                {adding === keyOf(h) ? <Spinner /> : <ArrowDownToLine className="size-3.5" />} Download
              </Button>
            </Card>
          </div>
        )} />
        {view === 'results' && out && results.length === 0 && !busy && (
          <Card className="px-6 py-12 text-center text-sm text-muted">Nothing found. Try fewer words, another category, or more sites.</Card>
        )}
        {view === 'saved' && !bookmarks.length && (
          <Card className="px-6 py-12 text-center text-sm text-muted">Nothing saved yet. Use the bookmark on a result to keep it here.</Card>
        )}
        {!out && view === 'results' && (
          <div className="px-6 py-16 text-center text-sm text-faint">Results show up here, most seeded first.</div>
        )}
      </div>

      {cfg && <SearchSettings open={settingsOpen} onOpenChange={setSettingsOpen} cfg={cfg} onChange={setCfg} />}
    </>
  )
}

function BookmarkFiles({ onChange }: { onChange: (s: Settings) => void }) {
  const act = useAction()
  async function exportIt() {
    const saved = await act(async () => {
      const data = await call('export_bookmarks')
      const name = `twintunnel-bookmarks-${new Date().toISOString().slice(0, 10)}.json`
      return saveText(name, 'Bookmarks', 'json', JSON.stringify(data, null, 2))
    })
    if (saved) toast.success('Bookmarks exported')
  }
  async function importIt() {
    const r = await act(async () => {
      const data = await pickText('Bookmarks', 'json')
      if (data == null) return
      return call<{ added: number; duplicates: number; invalid: number; settings: Settings }>('import_bookmarks', { data })
    })
    if (r) {
      onChange(r.settings)
      const counts = [
        r.added && `Added ${r.added}`,
        r.duplicates && `${r.duplicates} already saved`,
        r.invalid && `${r.invalid} invalid`,
      ].filter(Boolean)
      toast.success(counts.join(' · ') || 'No bookmarks in this file')
    }
  }
  return (
    <>
      <Button size="sm" variant="ghost" onClick={exportIt} tip="Save your bookmarks to a file."><FileDown className="size-3.5" /> Export</Button>
      <Button size="sm" variant="ghost" onClick={importIt} tip="Add bookmarks from an exported file."><FileUp className="size-3.5" /> Import</Button>
    </>
  )
}

const GROUPS: { title: string; test: (p: Provider) => boolean }[] = [
  { title: 'General', test: (p) => !p.nsfw && !(p.categories.length === 1 && p.categories[0] === 'anime') && !['nyaa', 'anirena', 'dmhy'].includes(p.id) },
  { title: 'Anime', test: (p) => !p.nsfw && ((p.categories.length === 1 && p.categories[0] === 'anime') || ['nyaa', 'anirena', 'dmhy'].includes(p.id)) },
  { title: 'Adult', test: (p) => p.nsfw },
]

function SearchSettings({ open, onOpenChange, cfg, onChange }: { open: boolean; onOpenChange: (o: boolean) => void; cfg: Settings; onChange: (s: Settings) => void }) {
  const act = useAction()
  const [adding, setAdding] = useState<Indexer | 'new' | null>(null)
  const set = async (cmd: string, args: Record<string, unknown>) => {
    const r = await act(() => call<Settings>(cmd, args))
    if (r) onChange(r)
  }
  return (
    <Dialog open={open} onOpenChange={onOpenChange} title="Search settings" description="Choose which providers receive your searches. Local indexers connect directly." wide>
      <div className="space-y-6">
        <section>
          <Label help="Jackett, Prowlarr or any Torznab indexer. One on this PC or your local network is reached directly; others go through the tunnels.">Your indexers</Label>
          <div className="divide-y divide-line rounded-xl ring-1 ring-inset ring-line">
            {cfg.indexers.map((ix) => (
              <div key={ix.id} className="flex items-center gap-3 px-3 py-2">
                <button title="Edit this indexer" className="min-w-0 flex-1 text-left" onClick={() => setAdding(ix)}>
                  <div className="text-sm">{ix.name}</div>
                  <div className="num truncate text-xs text-faint">{ix.url}{ix.local ? ' · local network' : ''}</div>
                </button>
                <IconButton tip="Remove this indexer." onClick={() => set('remove_indexer', { id: ix.id })}><Trash2 className="size-4" /></IconButton>
                <Switch checked={ix.on} onCheckedChange={(v) => set('set_indexer_on', { id: ix.id, on: v })} label={`Search ${ix.name}`} tip={`${ix.on ? 'Stop searching' : 'Include'} ${ix.name}`} />
              </div>
            ))}
            <button title="Set up another search indexer" onClick={() => setAdding('new')} className="flex w-full items-center gap-2 px-3 py-2.5 text-sm text-muted transition-colors hover:text-fg">
              <Plus className="size-4" /> Add a Torznab indexer
            </button>
          </div>
          <ProviderZip onChange={onChange} canExport={cfg.indexers.length > 0 || cfg.providers.length > 0} />
        </section>

        <section className="space-y-3">
          <div className="flex items-center justify-between gap-4">
            <div>
              <div className="text-sm">Safe mode</div>
              <div className="text-xs text-faint">Hides adult sites and results.</div>
            </div>
            <Switch checked={cfg.safe} onCheckedChange={(v) => set('set_search_options', { safe: v })} label="Safe mode" tip={cfg.safe ? 'Allow adult sites and results' : 'Hide adult sites and results'} />
          </div>
          <div className="flex items-center justify-between gap-4">
            <div>
              <div className="text-sm">Remember searches</div>
              <div className="text-xs text-faint">Recent searches show under the box. Turning this off forgets them.</div>
            </div>
            <Switch checked={cfg.keepHistory} onCheckedChange={(v) => set('set_search_options', { keepHistory: v })} label="Remember searches" tip={cfg.keepHistory ? 'Stop remembering searches and clear history' : 'Remember recent searches'} />
          </div>
          <div className="flex items-center justify-between gap-4">
            <div>
              <div className="text-sm">DNS for searches</div>
              <div className="text-xs text-faint">Encrypted DNS gets past sites blocked by name. The tunnel’s DNS is usually enough.</div>
            </div>
            <div className="w-48 shrink-0">
              <Select
                value={cfg.doh ?? 'off'}
                onValueChange={(v) => set('set_search_options', { doh: v })}
                placeholder="DNS"
                tip="Choose which DNS server looks up search sites"
                items={[{ value: 'off', label: 'Through the tunnel' }, ...cfg.dohServers.map((d) => ({ value: d.id, label: d.name }))]}
              />
            </div>
          </div>
        </section>
        {GROUPS.filter(g => !(cfg.safe && g.title === 'Adult') && cfg.providers.some(g.test)).map((g) => (
          <section key={g.title}>
            <Label>{g.title}</Label>
            <div className="divide-y divide-line rounded-xl ring-1 ring-inset ring-line">
              {cfg.providers.filter(g.test).map((p) => (
                <div key={p.id} className="flex items-center gap-3 px-3 py-2">
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-1.5 text-sm">
                      {p.name}
                      {p.note && !p.id.startsWith("site:") && <Tip content={p.note}><TriangleAlert className="size-3.5 text-amber-300" /></Tip>}
                    </div>
                    <div className="truncate text-xs text-faint">{[...p.categories.map(catLabel), p.url.replace(/^https:\/\//, '')].join(' · ')}</div>
                  </div>
                  <Switch checked={p.on} onCheckedChange={(v) => set('set_search_provider', { id: p.id, on: v })} label={`Search ${p.name}`} tip={`${p.on ? 'Stop searching' : 'Include'} ${p.name}`} />
                </div>
              ))}
            </div>
          </section>
        ))}
      </div>
      {adding && <IndexerDialog ix={adding === 'new' ? null : adding} onClose={() => setAdding(null)} onSaved={onChange} />}
    </Dialog>
  )
}

function IndexerDialog({ ix, onClose, onSaved }: { ix: Indexer | null; onClose: () => void; onSaved: (s: Settings) => void }) {
  const [name, setName] = useState(ix?.name ?? '')
  const [url, setUrl] = useState(ix?.url ?? '')
  const [key, setKey] = useState('')
  const [busy, setBusy] = useState(false)
  async function save() {
    setBusy(true)
    try {
      const r = await call<Settings>('save_indexer', { id: ix?.id, name, url, apiKey: key })
      onSaved(r)
      toast.success(`${name} is connected`)
      onClose()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setBusy(false)
    }
  }
  return (
    <Dialog open dismissible={!busy} onOpenChange={(o) => !o && !busy && onClose()} title={ix ? `Edit ${ix.name}` : 'Add a Torznab indexer'} description="Copy the Torznab feed address and the API key from Jackett or Prowlarr. It’s checked before it’s saved.">
      <div className="space-y-4">
        <div>
          <Label>Name</Label>
          <input title="Name shown for this indexer" disabled={busy} className={inputCls} value={name} onChange={(e) => setName(e.target.value)} placeholder="Jackett" />
        </div>
        <div>
          <Label>Torznab address</Label>
          <input title="Torznab feed address" disabled={busy} className={cn(inputCls, 'num')} value={url} onChange={(e) => setUrl(e.target.value)} placeholder="http://192.168.1.10:9117/api/v2.0/indexers/all/results/torznab" />
        </div>
        <div>
          <Label hint={ix ? 'Leave empty to keep the key for the same site' : undefined}>API key</Label>
          <input title="API key for this indexer" disabled={busy} className={cn(inputCls, 'num')} value={key} onChange={(e) => setKey(e.target.value)} type="password" autoComplete="off" />
        </div>
        <div className="flex justify-end gap-2 pt-1">
          <Button variant="ghost" onClick={onClose} disabled={busy} tip={busy ? 'Wait for the check to finish' : 'Close without saving the indexer'}>Cancel</Button>
          <Button variant="primary" onClick={save} disabled={busy || !name.trim() || !url.trim() || (!ix && !key.trim())} tip="Check the connection and save the indexer">{busy && <Spinner />} Check and save</Button>
        </div>
      </div>
    </Dialog>
  )
}

function ProviderZip({ onChange, canExport }: { onChange: (settings: Settings) => void; canExport: boolean }) {
  const act = useAction()
  const importZip = () => {
    const input = document.createElement('input')
    input.type = 'file'
    input.accept = '.zip,.json,application/zip,application/json'
    input.onchange = () => {
      const file = input.files?.[0]
      if (!file) return
      void act(async () => {
        if (file.size > 128 * 1024) throw Error('Provider file is too large.')
        const bytes = new Uint8Array(await file.arrayBuffer())
        const data = btoa(Array.from(bytes, byte => String.fromCharCode(byte)).join(''))
        const result = await call<{ added: number; settings: Settings }>('import_indexers_zip', { data })
        onChange(result.settings)
        toast.success(result.added ? 'Providers added. Review them before enabling.' : 'These providers are already listed.')
      })
    }
    input.click()
  }
  const exportPack = (json: boolean) => act(async () => {
    const { data } = await call<{ data: string }>('export_indexers_zip', { json })
    const bytes = Uint8Array.from(atob(data), byte => byte.charCodeAt(0))
    const download = document.createElement('a')
    download.href = URL.createObjectURL(new Blob([bytes], { type: json ? 'application/json' : 'application/zip' }))
    download.download = json ? 'twintunnel-providers.json' : 'twintunnel-providers.zip'
    download.click()
    window.setTimeout(() => URL.revokeObjectURL(download.href), 5000)
  })
  return (
    <div className="mt-3 flex flex-wrap gap-2">
      <Button onClick={importZip} tip="Open a provider ZIP or JSON file. Imported providers start disabled.">Import ZIP or JSON</Button>
      <Button disabled={!canExport} onClick={() => exportPack(false)} tip="Download provider addresses without API keys or settings.">Export ZIP</Button>
      <Button disabled={!canExport} onClick={() => exportPack(true)} tip="Save provider definitions as JSON without keys or history.">Export JSON</Button>
    </div>
  )
}
