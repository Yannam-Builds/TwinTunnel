import { useEffect, useMemo, useState } from 'react'
import { Check, FolderOpen, Pencil, Plus, RefreshCw, Route as RouteIcon, Search, Trash2, TriangleAlert } from 'lucide-react'
import { toast } from 'sonner'
import type { AppRoute, Link, State } from '../lib/api'
import { bytes, call, elevate, inApp, pickFile, pickFolder, rate } from '../lib/api'
import { useAction } from '../lib/store'
import { AdapterIcon } from './NetworkCard'
import { Button, Card, Checkbox, Dialog, IconButton, Label, Spinner, Switch, Tip, cn, inputCls } from './ui'

type Program = { name: string; path: string; online: boolean }
type Draft = Pick<AppRoute, 'id' | 'name' | 'path' | 'networks' | 'fallback' | 'enabled' | 'folder'>
type Saved = { id?: string; needsAdmin?: boolean }

const names = (ids: string[], links: Link[]) => ids.map((id) => links.find((l) => l.id === id)?.name).filter(Boolean) as string[]
const pathKey = (path: string) => path.replaceAll('/', '\\').replace(/\\+$/, '').toLowerCase()

/** Applying a rule takes administrator rights; without them the app restarts with them. */
async function apply(run: () => Promise<Saved>) {
  const r = await run()
  if (r.needsAdmin) {
    toast('Windows will ask for permission. TwinTunnel restarts with administrator rights and starts routing.')
    await elevate()
  }
  return r
}

/** Programs that go through networks of their own, with nothing to set up in them. */
export function AppRoutes({ s }: { s: State }) {
  const act = useAction()
  const [edit, setEdit] = useState<Draft | null>(null)
  const none = s.links.length === 0
  return (
    <Card className="mb-4 p-5">
      <div className="flex items-center gap-2">
        <RouteIcon className="size-4 text-muted" />
        <h2 className="flex-1 text-sm font-semibold">Route a program</h2>
        <Button size="sm" variant={s.apps.length ? 'secondary' : 'primary'} disabled={none} onClick={() => setEdit({ id: '', name: '', path: '', networks: [], fallback: false, enabled: true })} tip={none ? 'Add a network first.' : 'Pick an app or folder and the networks it should use.'}>
          <Plus className="size-3.5" /> Add program
        </Button>
      </div>
      <p className="mt-1.5 max-w-3xl text-xs leading-relaxed text-faint">
        Enabled executable rules take precedence over the deepest matching folder. Folder detection is best effort. Disabling a rule can let a folder rule apply. “Filter applied” means Windows accepted the executable’s firewall filters. Local traffic is exempt. {s.system.on ? 'Whole PC is on, so traffic outside these rules uses the Whole PC route.' : 'With Whole PC off, other programs keep their normal route unless configured to use the local proxy.'}
      </p>
      {s.system.error && s.apps.some((a) => a.enabled) && <p className="mt-3 text-sm text-bad">{s.system.error}</p>}
      {!s.system.error && s.system.warning && s.apps.some((a) => a.enabled) && <p className="mt-3 text-sm text-amber-300">{s.system.warning}</p>}
      {s.apps.length > 0 && (
        <div className="mt-4 divide-y divide-line rounded-xl bg-white/[0.03] ring-1 ring-inset ring-line">
          {s.apps.map((a) => <Row key={a.id} a={a} s={s} onEdit={() => setEdit(a)} act={act} />)}
        </div>
      )}
      {edit && (
        <Dialog open wide onOpenChange={(o) => !o && setEdit(null)} title={edit.id ? `Networks for ${edit.name}` : 'Route a program'}>
          <Form initial={edit} s={s} onDone={() => setEdit(null)} />
        </Dialog>
      )}
    </Card>
  )
}

function Row({ a, s, onEdit, act }: { a: AppRoute; s: State; onEdit: () => void; act: ReturnType<typeof useAction> }) {
  const [busy, setBusy] = useState(false)
  const through = names(a.networks, s.links)
  const down = rate(a.down)
  const up = rate(a.up)
  const applied = a.enabled && a.running && !a.folder && !a.fallback && a.protection === 'protected'
  const verified = applied && !a.error && !s.system.error && !s.system.warning
  const protection = !a.enabled ? 'Off'
    : applied ? 'Filter applied'
    : a.protection === 'best_effort' ? 'Best effort'
    : a.protection === 'fallback' ? 'Fallback allowed'
    : a.protection === 'requested' ? 'Protection requested'
    : 'Protection unavailable'
  const status = !a.enabled ? 'This rule is off. A covering folder rule can still apply.'
    : !s.system.admin ? 'Waiting for administrator rights.'
      : !a.running ? 'Not routing right now.'
        : a.error ?? (a.active ? `${a.active} open connection${a.active === 1 ? '' : 's'}. ${bytes(a.total)} since routing started.` : 'No open connections right now.')
  const on = Object.entries(a.by).filter(([, n]) => n > 0).map(([id, n]) => `${id ? names([id], s.links)[0] ?? 'removed network' : 'normal connection'}: ${n}`).join(', ')
  return (
    <div className={cn('flex items-center gap-3 px-3.5 py-2.5', !a.enabled && 'opacity-60')}>
      <Tip content={`${protection}. ${status}${on ? ` ${on}.` : ''}`}>
        <span className={cn('size-1.5 shrink-0 rounded-full', !a.enabled ? 'bg-white/20' : verified ? 'bg-ok' : 'bg-amber-300')} />
      </Tip>
      <div className="min-w-0 flex-1">
        <Tip content={a.folder ? `Executables in ${a.path} and its subfolders` : a.path}><div className="w-fit max-w-full truncate text-sm">{a.name}{a.folder && <span className="ml-2 text-xs text-faint">Folder</span>}</div></Tip>
        <div className={cn('truncate text-xs', a.enabled && a.error ? 'text-amber-300' : 'text-faint')}>
          {protection} · {a.enabled && a.error ? a.error : <>{through.length ? through.join(' + ') : 'Its networks were removed'}{a.fallback && (s.system.on ? ', Whole PC if unavailable' : ', normal route if unavailable')}</>}
        </div>
      </div>
      {a.enabled && a.active > 0 && (
        <Tip content="Down and up right now, through this rule.">
          <span className="num shrink-0 text-xs text-muted">↓ {down.v} {down.u} · ↑ {up.v} {up.u}</span>
        </Tip>
      )}
      {busy && <Spinner className="text-muted" />}
      <Switch
        checked={a.enabled}
        disabled={busy}
        label={`Route ${a.name}`}
        tip={a.enabled ? 'Disable this routing rule.' : 'Enable this routing rule.'}
        onCheckedChange={async (on) => { setBusy(true); await act(() => apply(() => call<Saved>('enable_app_rule', { id: a.id, on }))); setBusy(false) }}
      />
      <IconButton tip="Change its networks." className="size-7" onClick={onEdit}><Pencil className="size-3.5" /></IconButton>
      <IconButton tip="Remove this routing rule." className="size-7" disabled={busy} onClick={async () => { setBusy(true); await act(() => call('remove_app_rule', { id: a.id })); setBusy(false) }}><Trash2 className="size-3.5" /></IconButton>
    </div>
  )
}

function Form({ initial, s, onDone }: { initial: Draft; s: State; onDone: () => void }) {
  const act = useAction()
  const [target, setTarget] = useState({ path: initial.path, name: initial.name, folder: !!initial.folder })
  // one that was removed since can't be picked again
  const [networks, setNetworks] = useState(() => initial.networks.filter((id) => s.links.some((l) => l.id === id)))
  const [fallback, setFallback] = useState(initial.fallback)
  const [busy, setBusy] = useState(false)
  const [selecting, setSelecting] = useState(false)
  const { path, name, folder } = target
  const picked = s.links.filter((l) => networks.includes(l.id))
  const plain = picked.filter((l) => !l.vpn)
  const duplicate = s.apps.some((a) => a.id !== initial.id && !!a.folder === folder && pathKey(a.path) === pathKey(path))
  const missing = !path ? 'Pick an app or folder first.' : duplicate ? 'This app or folder already has a rule.' : picked.length === 0 ? 'Pick at least one network.' : undefined

  async function browse(folder: boolean) {
    setSelecting(true)
    try {
      const path = await act(() => folder ? pickFolder() : pickFile('Program', ['exe']))
      if (!path) return
      const label = path.split(/[\\/]/).filter(Boolean).at(-1) ?? path
      const r = folder ? null : await act(() => call<{ name: string }>('program_name', { path }))
      setTarget({ path, name: r?.name || label, folder })
    } finally {
      setSelecting(false)
    }
  }

  return (
    <form
      className="space-y-5"
      onSubmit={async (e) => {
        e.preventDefault()
        if (missing || busy || selecting) return
        setBusy(true)
        const rule = { id: initial.id, name, path, folder, networks: picked.map((l) => l.id), fallback, children: false, enabled: initial.id ? initial.enabled : true }
        const r = await act(() => apply(() => call<Saved>('save_app_rule', { rule })), rule.enabled ? `${name || 'The program'} now uses ${picked.map((l) => l.name).join(' + ')}` : 'Disabled program rule saved')
        setBusy(false)
        if (r) onDone()
      }}
    >
      <div>
        <Label help="Choose one executable or a folder whose executables should all use this rule.">Program or folder</Label>
        {path ? (
          <div className="flex items-center gap-3 rounded-xl bg-white/[0.03] px-3.5 py-2.5 ring-1 ring-inset ring-line">
            <div className="min-w-0 flex-1">
              <div className="truncate text-sm">{name || path}{folder && <span className="ml-2 text-xs text-faint">Folder and subfolders</span>}</div>
              <Tip content={path}><div className="truncate text-xs text-faint">{path}</div></Tip>
            </div>
            {!initial.id && <Button type="button" size="sm" variant="ghost" onClick={() => setTarget({ path: '', name: '', folder: false })} tip="Choose a different app or folder.">Change</Button>}
          </div>
        ) : (
          <Picker taken={s.apps} onPick={(p) => setTarget({ path: p.path, name: p.name, folder: false })} onBrowse={inApp ? browse : undefined} selecting={selecting} />
        )}
      </div>
      <div>
          <Label hint={picked.length > 1 ? 'its connections are spread over these' : undefined} help="Ethernet and Wi-Fi are the underlying adapters. A VPN-enabled network carries traffic out through its tunnel. A network without a VPN exposes your normal public address.">Networks</Label>
        <div className="grid gap-2 sm:grid-cols-2">
          {s.links.map((l) => {
            const on = networks.includes(l.id)
            return (
              <Tip key={l.id} content={`${l.vpn ? 'Goes out through its VPN tunnel.' : 'No VPN: goes out with your real address on that network.'}${l.usable || !l.vpn ? '' : ' It isn’t up right now.'}`}>
                <button
                  type="button"
                  role="checkbox"
                  aria-checked={on}
                  onClick={() => setNetworks(on ? networks.filter((x) => x !== l.id) : [...networks, l.id])}
                  className={cn('flex items-center gap-3 rounded-xl px-3 py-2.5 text-left ring-1 ring-inset transition-colors', on ? 'bg-white/[0.08] ring-line-strong' : 'ring-line hover:bg-white/[0.04]')}
                >
                  <span className={cn('grid size-4 shrink-0 place-items-center rounded-[5px] ring-1 ring-inset', on ? 'bg-fg ring-fg' : 'ring-line-strong')}>{on && <Check className="size-3 text-bg" strokeWidth={3} />}</span>
                  <span className="min-w-0 flex-1">
                    <span className="flex items-center gap-2 text-sm"><span className="size-2 shrink-0 rounded-full" style={{ background: l.color }} /><span className="truncate">{l.name}</span></span>
                    <span className="block truncate text-xs text-faint">{l.vpn ? l.provider : 'no VPN'}{!l.enabled ? ' · paused' : l.state.kind === 'no_adapter' ? ' · not connected' : ''}</span>
                  </span>
                  <AdapterIcon kind={l.adapterKind} className="size-4 text-faint" />
                </button>
              </Tip>
            )
          })}
        </div>
        {plain.length > 0 && (
          <p className="mt-2 flex gap-2 text-xs leading-relaxed text-amber-300"><TriangleAlert className="mt-0.5 size-3.5 shrink-0" />{plain.map((l) => l.name).join(' and ')} {plain.length === 1 ? 'has' : 'have'} no VPN, so this program will show your real address there.</p>
        )}
      </div>
      <div className="space-y-3">
        <Tip content="Turn this off to request blocking when the selected networks are unavailable. Check the filter status after saving.">
          <label className="flex w-fit items-center gap-2.5 text-sm text-muted">
            <Checkbox checked={fallback} onCheckedChange={setFallback} label="Allow another route when the selected networks are unavailable" />
            Use {s.system.on ? 'the Whole PC route' : 'the normal connection'} when the selected networks are unavailable
          </label>
        </Tip>
      </div>
      <p className="text-xs leading-relaxed text-faint">
        {s.system.on ? '' : 'Windows itself looks up website names for every program, so those lookups still use your normal connection. '}
        The program’s open connections are dropped once so they start again on the right network.
      </p>
      <div className="flex justify-end gap-2">
        <Button type="button" variant="ghost" onClick={onDone} tip="Close the rule without saving.">Cancel</Button>
        <Button type="submit" variant="primary" disabled={!!missing || busy || selecting} tip={missing ?? 'Save this routing rule.'}>{busy ? <><Spinner /> Starting…</> : 'Save'}</Button>
      </div>
    </form>
  )
}

function Picker({ taken, onPick, onBrowse, selecting }: { taken: AppRoute[]; onPick: (p: Program) => void; onBrowse?: (folder: boolean) => void; selecting: boolean }) {
  const [list, setList] = useState<Program[] | null>(null)
  const [error, setError] = useState('')
  const [q, setQ] = useState('')
  const [revision, setRevision] = useState(0)
  useEffect(() => {
    let live = true
    void call<Program[]>('programs').then((apps) => {
      const unique = new Map<string, Program>()
      for (const app of apps) {
        const key = pathKey(app.path)
        const previous = unique.get(key)
        if (!previous || app.online && !previous.online) unique.set(key, app)
      }
      if (live) { setList([...unique.values()].sort((a, b) => a.name.localeCompare(b.name))); setError('') }
    }, (e) => { if (live) setError((e as Error).message) })
    return () => { live = false }
  }, [revision])
  const has = useMemo(() => new Set(taken.filter((a) => !a.folder).map((a) => pathKey(a.path))), [taken])
  const shown = (list ?? []).filter((p) => !q || `${p.name} ${p.path}`.toLowerCase().includes(q.toLowerCase()))
  return (
    <div className="space-y-2">
      <div className="flex flex-wrap gap-2">
        <div className="relative min-w-0 flex-1">
          <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-faint" />
          <Tip content="Filter the list of apps by name or executable path."><input className={cn(inputCls, 'pl-9')} value={q} onChange={(e) => setQ(e.target.value)} placeholder="Find an app" aria-label="Find an app" autoFocus /></Tip>
        </div>
        <Button type="button" disabled={selecting} onClick={() => { setList(null); setError(''); setRevision((n) => n + 1) }} tip="Refresh the list of running apps."><RefreshCw className="size-4" /> Refresh</Button>
        {onBrowse && <>
          <Button type="button" disabled={selecting} onClick={() => onBrowse(false)} tip="Pick an .exe file for any app, including one that is closed."><FolderOpen className="size-4" /> Browse EXE</Button>
          <Button type="button" disabled={selecting} onClick={() => onBrowse(true)} tip="Route every executable in the selected folder and its subfolders."><FolderOpen className="size-4" /> Choose folder</Button>
        </>}
      </div>
      <div className="h-52 overflow-y-auto rounded-xl ring-1 ring-inset ring-line">
        {error ? <p className="p-4 text-sm text-bad">{error}</p>
          : !list ? <div className="grid h-full place-items-center text-muted"><Spinner /></div>
            : shown.length === 0 ? <p className="p-4 text-sm text-faint">{q ? 'No app matches. Browse for its executable or refresh after opening it.' : 'No running apps found.'}</p>
              : shown.map((p) => {
                const used = has.has(pathKey(p.path))
                return (
                  <button key={pathKey(p.path)} type="button" disabled={used || selecting} title={used ? 'This executable already has a rule.' : `Route ${p.name} (${p.path}).`} onClick={() => onPick(p)} className="flex w-full items-center gap-3 px-3.5 py-2 text-left transition-colors hover:bg-white/[0.05] disabled:opacity-50">
                    <span className="min-w-0 flex-1">
                      <span className="block truncate text-sm">{p.name}</span>
                      <span className="block truncate text-xs text-faint">{p.path}</span>
                    </span>
                    {used ? <span className="shrink-0 text-xs text-faint">already added</span> : p.online && <span className="shrink-0 text-xs text-ok">using the network</span>}
                  </button>
                )
              })}
      </div>
    </div>
  )
}
