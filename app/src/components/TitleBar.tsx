// Window controls drawn into the app itself (the Windows title bar is off), plus the strip you
// drag the window by. Double-clicking the strip maximizes, like a normal title bar.
import { useEffect, useState } from 'react'
import { Copy, Minus, Square, X } from 'lucide-react'
import { inApp } from '../lib/api'
import { Tip, cn } from './ui'

async function win() {
  const { getCurrentWindow } = await import('@tauri-apps/api/window')
  return getCurrentWindow()
}

export function TitleBar() {
  const [max, setMax] = useState(false)
  useEffect(() => {
    if (!inApp) return
    let off = () => {}
    win().then(async (w) => {
      setMax(await w.isMaximized())
      off = await w.onResized(async () => setMax(await w.isMaximized()))
    })
    return () => off()
  }, [])
  if (!inApp) return null
  const btn = 'grid h-9 w-11 place-items-center text-muted transition-colors duration-100 hover:bg-white/[0.07] hover:text-fg'
  return (
    <div data-tauri-drag-region className="fixed inset-x-0 top-0 z-30 flex h-9 justify-end">
      <Tip content="Minimize" side="bottom">
        <button type="button" aria-label="Minimize" className={btn} onClick={() => win().then((w) => w.minimize())}>
          <Minus className="size-4" />
        </button>
      </Tip>
      <Tip content={max ? 'Restore down' : 'Maximize'} side="bottom">
        <button type="button" aria-label={max ? 'Restore down' : 'Maximize'} className={btn} onClick={() => win().then((w) => w.toggleMaximize())}>
          {max ? <Copy className="size-3.5 -scale-x-100" /> : <Square className="size-3.5" />}
        </button>
      </Tip>
      <Tip content="Close to the tray. The tunnels and downloads keep running; quit from the tray icon." side="bottom">
        <button type="button" aria-label="Close" className={cn(btn, 'hover:bg-[#c42b1c] hover:text-white')} onClick={() => win().then((w) => w.close())}>
          <X className="size-4" />
        </button>
      </Tip>
    </div>
  )
}
