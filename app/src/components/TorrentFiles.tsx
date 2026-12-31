// The file list of a torrent, as a folder tree with checkboxes: pick what to download.
import { memo, useDeferredValue, useMemo, useState } from 'react'
import { ChevronDown, ChevronRight, File, FileArchive, FileAudio, FileImage, FileText, FileVideo, Folder, FolderOpen, Search, SlidersHorizontal } from 'lucide-react'
import type { TorrentFile } from '../lib/api'
import { bytes } from '../lib/api'
import { ViewportRows } from './ViewportRows'
import { Checkbox, Menu, Tip, cn, inputCls } from './ui'

export const PRIORITY = [
  { v: 0, label: 'Skip', tip: 'Don’t download this.' },
  { v: 1, label: 'Normal', tip: 'Download in the usual order.' },
  { v: 2, label: 'High', tip: 'Download before normal files.' },
  { v: 3, label: 'Maximum', tip: 'Download before everything else.' },
]

type Node = { name: string; path: string; files: number[]; size: number; children: Map<string, Node>; file?: TorrentFile }

function build(files: TorrentFile[]): Node {
  const root: Node = { name: '', path: '', files: [], size: 0, children: new Map() }
  for (const f of files) {
    const parts = f.path.split('/')
    let n = root
    n.files.push(f.index)
    parts.forEach((p, i) => {
      const path = parts.slice(0, i + 1).join('/')
      let c = n.children.get(p)
      if (!c) {
        c = { name: p, path, files: [], size: 0, children: new Map() }
        n.children.set(p, c)
      }
      c.files.push(f.index)
      c.size += f.size
      if (i === parts.length - 1) c.file = f
      n = c
    })
  }
  return root
}

const fileOrder = new Intl.Collator(undefined, { numeric: true })

function sorted(n: Node): Node[] {
  // folders first, then files, each by name
  return [...n.children.values()].sort((a, b) => (a.file ? 1 : 0) - (b.file ? 1 : 0) || fileOrder.compare(a.name, b.name))
}

const EXT: [RegExp, typeof File][] = [
  [/\.(mkv|mp4|avi|mov|webm|m4v|ts|wmv)$/i, FileVideo],
  [/\.(mp3|flac|aac|ogg|wav|m4a|opus)$/i, FileAudio],
  [/\.(jpe?g|png|gif|webp|bmp)$/i, FileImage],
  [/\.(zip|rar|7z|tar|gz|iso|bin)$/i, FileArchive],
  [/\.(txt|nfo|srt|ass|pdf|md|sub)$/i, FileText],
]
const iconOf = (name: string) => EXT.find(([r]) => r.test(name))?.[1] ?? File

export const TorrentFiles = memo(function TorrentFiles({
  files, prio, onChange, showProgress = false, maxHeight = 'max-h-[46vh]',
}: {
  files: TorrentFile[]
  /** priority per file index (0 = skip) */
  prio: number[]
  onChange: (indexes: number[], priority: number) => void
  showProgress?: boolean
  maxHeight?: string
}) {
  const [q, setQ] = useState('')
  const tree = useMemo(() => build(files), [files])
  // the top folder (usually the torrent's name) starts open, deeper ones closed
  const [open, setOpen] = useState<Set<string>>(() => {
    const s = new Set<string>()
    let n = tree
    while (n.children.size === 1) {
      const c = [...n.children.values()][0]
      if (c.file) break
      s.add(c.path)
      n = c
    }
    for (const c of n.children.values()) if (!c.file && n === tree) s.add(c.path)
    return s
  })

  const { count, selBytes, allBytes } = useMemo(() => {
    let count = 0, selBytes = 0, allBytes = 0
    for (const f of files) {
      allBytes += f.size
      if ((prio[f.index] ?? 1) > 0) { count++; selBytes += f.size }
    }
    return { count, selBytes, allBytes }
  }, [files, prio])
  const all = useMemo(() => files.map((f) => f.index), [files])
  const query = useDeferredValue(q.trim().toLowerCase())
  const matches = useMemo(() => query ? files.filter(f => f.path.toLowerCase().includes(query)) : null, [files, query])
  const pickedMatches = matches?.filter(f => (prio[f.index] ?? 1) > 0).length ?? 0
  const rows = useMemo(() => {
    type Row = { node?: Node; file?: TorrentFile; depth: number; key: string }
    if (matches) return matches.map<Row>(file => ({ file, depth: 0, key: 'match:' + file.index }))
    const result: Row[] = []
    function visit(parent: Node, depth: number) {
      for (const node of sorted(parent)) {
        result.push({ node, file: node.file, depth, key: node.path })
        if (!node.file && open.has(node.path)) visit(node, depth + 1)
      }
    }
    visit(tree, 0)
    return result
  }, [matches, tree, open])

  const stateOf = (idx: number[]): boolean | 'indeterminate' => {
    const first = (prio[idx[0]] ?? 1) > 0
    return idx.some((i) => ((prio[i] ?? 1) > 0) !== first) ? 'indeterminate' : first
  }
  const toggle = (idx: number[], on: boolean) => {
    if (on) {
      // re-selected files go back to normal, but keep High/Maximum where it was set
      const off = idx.filter((i) => (prio[i] ?? 1) === 0)
      if (off.length) onChange(off, 1)
    } else onChange(idx, 0)
  }

  // plain functions, not components: they'd remount (and close open menus) on every refresh
  function prioMenu(idx: number[], label: string) {
    const ps = new Set(idx.map((i) => prio[i] ?? 1))
    const cur = ps.size === 1 ? [...ps][0] : null
    const chip = cur === 2 ? 'High' : cur === 3 ? 'Max' : null
    return (
      <Menu.Root>
        <Tip content={`Priority for ${label}: what downloads first.`}>
          <Menu.Trigger asChild>
            <button
              type="button"
              aria-label={`Priority for ${label}`}
              className={cn(
                'flex h-6 items-center gap-1 rounded-md px-1.5 text-[11px] transition-colors hover:bg-white/[0.08]',
                chip ? 'bg-white/[0.06] text-fg' : 'text-faint opacity-0 focus-visible:opacity-100 group-hover:opacity-100',
              )}
            >
              {chip ?? <SlidersHorizontal className="size-3" />}
              <ChevronDown className="size-3" />
            </button>
          </Menu.Trigger>
        </Tip>
        <Menu.Content>
          <Menu.Label>Priority</Menu.Label>
          {PRIORITY.map((p) => (
            <Menu.Item key={p.v} tip={p.tip} onSelect={() => onChange(idx, p.v)} className={cur === p.v ? 'text-fg' : 'text-muted'}>
              <span className="w-3">{cur === p.v ? '•' : ''}</span> {p.label}
            </Menu.Item>
          ))}
        </Menu.Content>
      </Menu.Root>
    )
  }

  function fileRow(f: TorrentFile, depth: number, showPath?: boolean) {
    const Icon = iconOf(f.path)
    const name = showPath ? f.path : f.path.split('/').pop()!
    const on = (prio[f.index] ?? 1) > 0
    const pct = f.size ? Math.min(100, (f.done / f.size) * 100) : 100
    return (
      <div className="group flex h-9 items-center gap-2.5 rounded-lg pr-2 hover:bg-white/[0.04]" style={{ paddingLeft: 10 + depth * 18 }}>
        <span className="w-4" />
        <Tip content={on ? 'Ticked: this file downloads. Untick to skip it.' : 'Skipped. Tick to download this file.'}>
          <span className="flex"><Checkbox checked={on} onCheckedChange={(v) => toggle([f.index], v)} label={`Download ${name}`} /></span>
        </Tip>
        <Icon className={cn('size-4 shrink-0', on ? 'text-muted' : 'text-faint/60')} />
        <Tip content={f.path}>
          <span className={cn('min-w-0 flex-1 truncate text-[13px]', on ? 'text-fg' : 'text-faint line-through decoration-white/20')}>{name}</span>
        </Tip>
        {showProgress && on && (
          <Tip content={`${bytes(f.done)} of ${bytes(f.size)} downloaded`}>
            <span className="flex w-24 items-center gap-2">
              <span className="h-1 flex-1 overflow-hidden rounded-full bg-white/[0.07]">
                <span className="block h-full rounded-full bg-fg/70" style={{ width: `${pct}%` }} />
              </span>
              <span className="num w-8 text-right text-[11px] text-faint">{Math.floor(pct)}%</span>
            </span>
          </Tip>
        )}
        <span className="num w-[72px] shrink-0 text-right text-xs text-faint">{bytes(f.size)}</span>
        {on ? prioMenu([f.index], name) : <span className="w-[42px]" />}
      </div>
    )
  }

  function folderRow(n: Node, depth: number): React.ReactNode {
    const isOpen = open.has(n.path)
    const st = stateOf(n.files)
    const flip = () => setOpen((s) => { const x = new Set(s); if (x.has(n.path)) x.delete(n.path); else x.add(n.path); return x })
    return (
      <>
        <div className="group flex h-9 items-center gap-2.5 rounded-lg pr-2 hover:bg-white/[0.04]" style={{ paddingLeft: 10 + depth * 18 }}>
          <Tip content={isOpen ? 'Hide what’s in this folder' : 'Show what’s in this folder'}>
            <button type="button" onClick={flip} aria-label={isOpen ? `Collapse ${n.name}` : `Expand ${n.name}`} className="grid size-4 place-items-center text-faint hover:text-fg">
              {isOpen ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
            </button>
          </Tip>
          <Tip content={st === true ? 'Everything in this folder downloads. Untick to skip it all.' : st === false ? 'Nothing in this folder downloads. Tick to get all of it.' : 'Some files in here are ticked. Tick to get all of them.'}>
            <span className="flex"><Checkbox checked={st} onCheckedChange={(v) => toggle(n.files, v)} label={`Download everything in ${n.name}`} /></span>
          </Tip>
          {isOpen ? <FolderOpen className="size-4 shrink-0 text-muted" /> : <Folder className="size-4 shrink-0 text-muted" />}
          <button type="button" title={isOpen ? 'Collapse this folder' : 'Expand this folder'} onClick={flip} className="min-w-0 flex-1 truncate text-left text-[13px] font-medium">
            {n.name} <span className="num ml-1 text-[11px] font-normal text-faint">{n.files.length} file{n.files.length === 1 ? '' : 's'}</span>
          </button>
          <span className="num w-[72px] shrink-0 text-right text-xs text-faint">{bytes(n.size)}</span>
          {st !== false ? prioMenu(n.files, `everything in ${n.name}`) : <span className="w-[42px]" />}
        </div>

      </>
    )
  }

  return (
    <div>
      <div className="mb-2 flex items-center gap-2">
        <div className="relative min-w-0 flex-1">
          <Search className="pointer-events-none absolute left-3 top-1/2 size-3.5 -translate-y-1/2 text-faint" />
          <input title="Filter files by name or extension" className={cn(inputCls, 'h-8 py-1 pl-8 text-[13px]')} value={q} onChange={(e) => setQ(e.target.value)} placeholder="Find files (e.g. .mkv, 1080p, S01E03)" aria-label="Find files" />
        </div>
        <Tip content={matches ? 'Tick every file that matches the search.' : 'Tick every file.'}>
          <button type="button" className="h-8 rounded-lg px-2.5 text-xs text-muted ring-1 ring-inset ring-line hover:bg-white/[0.05] hover:text-fg" onClick={() => toggle(matches ? matches.map((f) => f.index) : all, true)}>
            {matches ? 'Tick matches' : 'All'}
          </button>
        </Tip>
        {(!showProgress || (pickedMatches > 0 && pickedMatches < count)) && (
          <Tip content={matches ? 'Untick every file that matches the search.' : 'Untick every file, then tick just the ones you want.'}>
            <button type="button" className="h-8 rounded-lg px-2.5 text-xs text-muted ring-1 ring-inset ring-line hover:bg-white/[0.05] hover:text-fg" onClick={() => toggle(matches ? matches.map((f) => f.index) : all, false)}>
              {matches ? 'Untick matches' : 'None'}
            </button>
          </Tip>
        )}
      </div>

      <div data-viewport-scroll className={cn('overflow-y-auto rounded-xl bg-black/20 p-1 ring-1 ring-inset ring-line', maxHeight)}>
        {files.length === 0 && <p className="px-3 py-6 text-center text-xs text-faint">No file list yet.</p>}
        {matches?.length === 0 && <p className="px-3 py-6 text-center text-xs text-faint">No file matches “{query}”.</p>}
        <ViewportRows items={rows} rowHeight={36} itemKey={r => r.key} render={r => (
          r.file ? fileRow(r.file, r.depth, !!matches) : r.node && folderRow(r.node, r.depth)
        )} />
      </div>

      <p className={cn('mt-2 text-xs', count === 0 ? 'text-amber-300' : 'text-faint')}>
        {count === 0 ? (
          'Nothing ticked. Tick at least one file.'
        ) : (
          <>
            <span className="num text-muted">{count}</span> of <span className="num">{files.length}</span> files ·{' '}
            <span className="num text-muted">{bytes(selBytes)}</span> of <span className="num">{bytes(allBytes)}</span>
          </>
        )}
      </p>
    </div>
  )
})
