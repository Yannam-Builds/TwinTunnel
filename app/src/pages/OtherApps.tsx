import { useState } from 'react'
import { AppWindow, Check, Copy, Globe2, Pencil, Plus, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import type { Link, Profile, Route, Rule } from '../lib/api'
import { call } from '../lib/api'
import { useAction, useStore } from '../lib/store'
import { Button, Card, Checkbox, Dialog, IconButton, Label, Select, Tip, cn, inputCls } from '../components/ui'
import { AppRoutes } from '../components/AppRoutes'
import { PageHeader } from '../components/PageHeader'

export function OtherApps() {
  const { s } = useStore()
  if (!s) return null
  const at = s.settings.listen.lastIndexOf(':')
  const host = s.settings.listen.slice(0, at)
  const port = s.settings.listen.slice(at + 1)

  return (
    <>
      <PageHeader title="Other apps" sub="Choose which networks a program uses. Programs with a SOCKS5 proxy setting can also be pointed at TwinTunnel themselves." />
      {s.system.platform !== 'android' && <AppRoutes s={s} />}
      {s.proxyError && <p className="mb-4 rounded-lg bg-bad/10 px-4 py-3 text-sm text-bad ring-1 ring-inset ring-bad/20">{s.proxyError}</p>}
      <div className="grid gap-4 lg:grid-cols-[340px_1fr]">
        <Card className="p-5">
          <h2 className="text-sm font-semibold">Proxy details</h2>
          <dl className="mt-4 divide-y divide-line rounded-xl bg-white/[0.03] ring-1 ring-inset ring-line">
            <Row k="Type" v="SOCKS5" tip="The proxy kind to pick in the app's settings." />
            <Row k="Host" v={host} copy tip="Only programs on this PC can use it." />
            <Row k="Port" v={port} copy tip="Change it in Settings if another program already uses it." />
            <Row k="Login" v="none" tip="No username or password." />
          </dl>
        </Card>
        <Card className="p-5">
          <h2 className="text-sm font-semibold">qBittorrent</h2>
          <ol className="mt-3 space-y-3 text-sm leading-relaxed text-muted">
            <Step n={1}>Tools → Options → Connection → Proxy server: type <b className="font-medium text-fg">SOCKS5</b>, host <b className="num font-medium text-fg">{host}</b>, port <b className="num font-medium text-fg">{port}</b>.</Step>
            <Step n={2}>Tick <b className="font-medium text-fg">Use proxy for peer connections</b>, <b className="font-medium text-fg">Use proxy for BitTorrent purposes</b> and <b className="font-medium text-fg">Perform hostname lookup via proxy</b>.</Step>
            <Step n={3}>Options → BitTorrent → peer connection protocol <b className="font-medium text-fg">TCP</b>. TCP peers are spread over all networks; µTP and DHT ride one tunnel at a time.</Step>
            <Step n={4}>Raise the connection limits (global about 500, per torrent about 150). More peers means a more even split.</Step>
          </ol>
          <p className="mt-4 text-xs leading-relaxed text-faint">
            Or skip all of this: TwinTunnel's own Downloads page handles torrents and does the setup for you, including announcing to UDP trackers through the tunnels.
          </p>
        </Card>
      </div>
      <div className="mt-4 grid gap-4 lg:grid-cols-2">
        <Profiles profiles={s.profiles} links={s.links} />
        <SiteRules rules={s.rules} links={s.links} />
      </div>
    </>
  )
}

const PROFILE_DRAFT = 'tt.profile.draft'
const RULE_DRAFT = 'tt.site.draft'

function readDraft<T>(key: string): T | null {
  try { return JSON.parse(localStorage.getItem(key) ?? 'null') as T | null } catch { return null }
}

export function hasRouteDraft() {
  return !!(readDraft(PROFILE_DRAFT) || readDraft(RULE_DRAFT))
}

function useDraft<T>(key: string) {
  const [draft, setDraft] = useState<T | null>(() => readDraft(key))
  const save = (next: T | null) => {
    setDraft(next)
    try {
      if (next === null) localStorage.removeItem(key)
      else localStorage.setItem(key, JSON.stringify(next))
    } catch { /* the editor still works when local storage is unavailable */ }
  }
  return [draft, save] as const
}

const routeMissing = (route: Route, links: Link[]) =>
  route.kind === 'link' && !links.some(l => l.id === route.id)

/** "Phone", "Phone, others if it can't", "Balanced", "Same exit". */
function routeText(r: Route, links: Link[]) {
  if (r.kind === 'auto') return 'Balanced'
  if (r.kind === 'same') return 'Same exit'
  const name = links.find((l) => l.id === r.id)?.name ?? 'Removed network'
  return r.fallback ? `${name}, others if it can’t` : `${name} only`
}

function RouteFields({ value, onChange, links, allow }: { value: Route; onChange: (r: Route) => void; links: Link[]; allow: 'auto' | 'same' }) {
  const missing = routeMissing(value, links)
  const sel = value.kind === 'link' ? (missing ? '' : value.id) : value.kind
  const items = [
    allow === 'auto'
      ? { value: 'auto', label: 'Balanced', hint: 'like the main proxy' }
      : { value: 'same', label: 'Same exit', hint: 'for up to 30 minutes idle' },
    ...links.map((l) => ({ value: l.id, label: l.name, icon: <span className="size-2 rounded-full" style={{ background: l.color }} /> })),
  ]
  return (
    <div className="space-y-3">
      <Select
        value={sel}
        onValueChange={(v) => onChange(v === 'auto' ? { kind: 'auto' } : v === 'same' ? { kind: 'same' } : { kind: 'link', id: v, fallback: value.kind === 'link' ? value.fallback : false })}
        placeholder={missing ? 'Removed network' : 'Pick a route'}
        tip={allow === 'same' ? 'Same exit keeps using one available network and forgets it after 30 minutes idle.' : 'The network this profile’s apps use, or Balanced to share them out like the main proxy.'}
        items={items}
      />
      {missing && <p className="text-xs text-bad">Pick another route.</p>}
      {value.kind === 'link' && !missing && (
        <Tip content="Allow another network to carry traffic if this one can't.">
          <label className="flex items-center gap-2.5 text-sm text-muted">
            <Checkbox checked={!!value.fallback} onCheckedChange={(v) => onChange({ ...value, fallback: v })} label="Use other networks when it can't" />
            Use the other networks while it can't carry traffic
          </label>
        </Tip>
      )}
      {value.kind === 'link' && !missing && !value.fallback && <p className="text-xs text-faint">While that network is paused, down or at its data limit, these connections fail instead of going elsewhere.</p>}
    </div>
  )
}

type ProfileDraft = { id?: string; name: string; route: Route; port: string }

function Profiles({ profiles, links }: { profiles: Profile[]; links: Link[] }) {
  const act = useAction()
  const [edit, setEdit] = useDraft<ProfileDraft>(PROFILE_DRAFT)
  return (
    <Card className="p-5">
      <div className="flex items-center gap-2">
        <AppWindow className="size-4 text-muted" />
        <h2 className="flex-1 text-sm font-semibold">App profiles</h2>
        <Button size="sm" onClick={() => setEdit({ name: '', route: { kind: 'link', id: links[0]?.id ?? '' }, port: '' })} disabled={links.length === 0 || profiles.length >= 8} tip={profiles.length >= 8 ? 'Up to 8 profiles.' : 'A second proxy port with its own route. Point an app at it, for example a game at one network only.'}>
          <Plus className="size-3.5" /> Add
        </Button>
      </div>
      <p className="mt-1.5 text-xs leading-relaxed text-faint">Each profile is its own SOCKS5 port on this PC. Apps you point at it follow its route, whatever the rest are doing.</p>
      {profiles.length > 0 && (
        <div className="mt-4 divide-y divide-line rounded-xl bg-white/[0.03] ring-1 ring-inset ring-line">
          {profiles.map((p) => (
            <div key={p.id} className="flex items-center gap-3 px-3.5 py-2.5">
              <Tip content={p.listening ? `Listening on 127.0.0.1:${p.port}.${p.error ? ` Last problem: ${p.error}` : ''}` : p.error ?? 'Not listening.'}>
                <span className={cn('size-1.5 shrink-0 rounded-full', p.listening ? (p.error ? 'bg-amber-300' : 'bg-ok') : 'bg-bad')} />
              </Tip>
              <div className="min-w-0 flex-1">
                <div className="truncate text-sm">{p.name}</div>
                <div className="truncate text-xs text-faint">{routeText(p.route, links)}</div>
              </div>
              <CopyPort port={p.port} />
              <IconButton tip="Change this profile." className="size-7" onClick={() => setEdit({ id: p.id, name: p.name, route: p.route, port: String(p.port) })}><Pencil className="size-3.5" /></IconButton>
              <IconButton tip="Remove this profile and close its port." className="size-7" onClick={() => act(() => call('remove_profile', { id: p.id }))}><Trash2 className="size-3.5" /></IconButton>
            </div>
          ))}
        </div>
      )}
      {edit && (
        <Dialog open onOpenChange={(o) => !o && setEdit(null)} title={edit.id ? 'Change profile' : 'New app profile'}>
          <ProfileForm draft={edit} links={links} onChange={setEdit} onDone={() => setEdit(null)} />
        </Dialog>
      )}
    </Card>
  )
}

function ProfileForm({ draft, links, onChange, onDone }: { draft: ProfileDraft; links: Link[]; onChange: (draft: ProfileDraft) => void; onDone: () => void }) {
  const act = useAction()
  const { id, name, route, port } = draft
  const portNumber = port === '' ? null : Number(port)
  const badPort = portNumber !== null && (!/^\d+$/.test(port) || portNumber < 1024 || portNumber > 65535)
  const longName = [...name.trim()].length > 40
  const bad = !name.trim() || longName || badPort || routeMissing(route, links)
  return (
    <form
      className="space-y-4"
      onSubmit={async (e) => {
        e.preventDefault()
        if (bad) return
        await act(async () => {
          await call('save_profile', { id, name: name.trim(), port: portNumber, route })
          onDone()
        }, 'Profile saved')
      }}
    >
      <div>
        <Label>Name</Label>
        <Tip content="Name the app profile. Use up to 40 characters.">
          <input className={inputCls} value={name} onChange={(e) => onChange({ ...draft, name: e.target.value })} placeholder="Game, Work browser…" aria-label="Profile name" aria-invalid={longName} autoFocus />
        </Tip>
        {longName && <p className="mt-1 text-xs text-bad">Use up to 40 characters.</p>}
      </div>
      <div>
        <Label>Route</Label>
        <RouteFields value={route} onChange={route => onChange({ ...draft, route })} links={links} allow="auto" />
      </div>
      <div>
        <Label help="Leave empty to pick a free one from 1081 up.">Port</Label>
        <Tip content="Enter a port from 1024 to 65535, or leave it empty to pick one automatically.">
          <input className={cn(inputCls, 'num')} inputMode="numeric" value={port} onChange={(e) => onChange({ ...draft, port: e.target.value })} placeholder="Automatic" aria-label="Profile port" aria-invalid={badPort} />
        </Tip>
        {badPort && <p className="mt-1 text-xs text-bad">Use a port from 1024 to 65535.</p>}
      </div>
      <div className="flex justify-end gap-2">
        <Button type="button" variant="ghost" onClick={onDone} tip="Discard these profile changes.">Cancel</Button>
        <Button type="submit" variant="primary" disabled={bad} tip="Save this app profile.">Save</Button>
      </div>
    </form>
  )
}

function CopyPort({ port }: { port: number }) {
  const [done, setDone] = useState(false)
  return (
    <Tip content="Copy 127.0.0.1 and this port, to paste into an app's proxy settings.">
      <button
        className="num flex items-center gap-1.5 rounded-md px-1.5 py-0.5 text-xs text-muted transition-colors hover:bg-white/[0.06] hover:text-fg"
        onClick={async () => {
          try {
            await navigator.clipboard.writeText(`127.0.0.1:${port}`)
            setDone(true)
            setTimeout(() => setDone(false), 1200)
          } catch {
            toast.error('Copying was blocked')
          }
        }}
      >
        {port} {done ? <Check className="size-3 text-ok" /> : <Copy className="size-3" />}
      </button>
    </Tip>
  )
}

type RuleDraft = { id?: string; host: string; route: Route }

function SiteRules({ rules, links }: { rules: Rule[]; links: Link[] }) {
  const act = useAction()
  const [edit, setEdit] = useDraft<RuleDraft>(RULE_DRAFT)
  return (
    <Card className="p-5">
      <div className="flex items-center gap-2">
        <Globe2 className="size-4 text-muted" />
        <h2 className="flex-1 text-sm font-semibold">Site rules</h2>
        <Button size="sm" onClick={() => setEdit({ host: '', route: { kind: 'same' } })} disabled={links.length === 0 || rules.length >= 200} tip={rules.length >= 200 ? 'Up to 200 site rules.' : 'Send a site and its subdomains through one network, or keep it on the same exit.'}>
          <Plus className="size-3.5" /> Add
        </Button>
      </div>
      <p className="mt-1.5 text-xs leading-relaxed text-faint">
        For TCP connections through the proxy. Pinning also applies to TwinTunnel's link downloads. In Whole PC mode, apps look up names first, so only IP address rules match.
      </p>
      {rules.length > 0 && (
        <div className="mt-4 divide-y divide-line rounded-xl bg-white/[0.03] ring-1 ring-inset ring-line">
          {rules.map((r) => (
            <div key={r.id} className="flex items-center gap-3 px-3.5 py-2.5">
              <div className="min-w-0 flex-1">
                <div className="num truncate text-sm">{r.host}</div>
                <div className="truncate text-xs text-faint">{routeText(r.route, links)}</div>
              </div>
              <IconButton tip="Change this rule." className="size-7" onClick={() => setEdit(r)}><Pencil className="size-3.5" /></IconButton>
              <IconButton tip="Remove this rule." className="size-7" onClick={() => act(() => call('remove_rule', { id: r.id }))}><Trash2 className="size-3.5" /></IconButton>
            </div>
          ))}
        </div>
      )}
      {edit && (
        <Dialog open onOpenChange={(o) => !o && setEdit(null)} title={edit.id ? 'Change site rule' : 'New site rule'}>
          <RuleForm draft={edit} links={links} onChange={setEdit} onDone={() => setEdit(null)} />
        </Dialog>
      )}
    </Card>
  )
}

function RuleForm({ draft, links, onChange, onDone }: { draft: RuleDraft; links: Link[]; onChange: (draft: RuleDraft) => void; onDone: () => void }) {
  const act = useAction()
  const { id, host, route } = draft
  const bad = !host.trim() || routeMissing(route, links)
  return (
    <form
      className="space-y-4"
      onSubmit={async (e) => {
        e.preventDefault()
        if (bad) return
        await act(async () => {
          await call('save_rule', { id, host: host.trim(), route })
          onDone()
        }, 'Rule saved')
      }}
    >
      <div>
        <Label help="example.com also covers www.example.com and every other name ending in .example.com. An IP address matches only itself.">Site</Label>
        <Tip content="Enter a domain name or an IP address for this rule.">
          <input className={cn(inputCls, 'num')} value={host} onChange={(e) => onChange({ ...draft, host: e.target.value })} placeholder="example.com" aria-label="Site" autoFocus />
        </Tip>
      </div>
      <div>
        <Label>Route</Label>
        <RouteFields value={route} onChange={route => onChange({ ...draft, route })} links={links} allow="same" />
      </div>
      <div className="flex justify-end gap-2">
        <Button type="button" variant="ghost" onClick={onDone} tip="Discard these site rule changes.">Cancel</Button>
        <Button type="submit" variant="primary" disabled={bad} tip="Save this site rule.">Save</Button>
      </div>
    </form>
  )
}

function Row({ k, v, copy, tip }: { k: string; v: string; copy?: boolean; tip: string }) {
  const [done, setDone] = useState(false)
  return (
    <div className="flex items-center justify-between px-3.5 py-2">
      <Tip content={tip} side="left">
        <dt className="cursor-default text-xs text-faint underline decoration-dotted underline-offset-4">{k}</dt>
      </Tip>
        <dd className="flex items-center gap-1.5">
          <span className="num text-sm">{v}</span>
          {copy && (
            <IconButton
              tip={`Copy the ${k.toLowerCase()}`}
              className="size-7"
              onClick={async () => {
                try {
                  await navigator.clipboard.writeText(v)
                  setDone(true)
                  setTimeout(() => setDone(false), 1200)
                } catch {
                  toast.error('Copying was blocked')
                }
              }}
            >
              {done ? <Check className="size-3.5 text-ok" /> : <Copy className="size-3.5" />}
            </IconButton>
          )}
        </dd>
    </div>
  )
}

function Step({ n, children }: { n: number; children: React.ReactNode }) {
  return (
    <li className="flex gap-3">
      <span className="num mt-0.5 grid size-5 shrink-0 place-items-center rounded-full bg-white/[0.06] text-[10px] text-fg">{n}</span>
      <span>{children}</span>
    </li>
  )
}
