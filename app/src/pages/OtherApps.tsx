import { useState } from 'react'
import { Check, Copy } from 'lucide-react'
import { toast } from 'sonner'
import { useStore } from '../lib/store'
import { Card, IconButton, Tip } from '../components/ui'
import { PageHeader } from '../components/PageHeader'

export function OtherApps() {
  const { s } = useStore()
  if (!s) return null
  const at = s.settings.listen.lastIndexOf(':')
  const host = s.settings.listen.slice(0, at)
  const port = s.settings.listen.slice(at + 1)

  return (
    <>
      <PageHeader title="Other apps" sub="Any app with a SOCKS5 proxy setting can use your networks and tunnels without Whole PC mode. Each of its connections goes to the least busy network." />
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
    </>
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
