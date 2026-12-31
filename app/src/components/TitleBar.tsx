// Window controls drawn into the app itself (the Windows title bar is off), plus the strip you
// drag the window by. Double-clicking the strip maximizes, like a normal title bar.
import { useEffect, useState } from 'react'
import { Copy, Minus, Square, X } from 'lucide-react'
import { toast } from 'sonner'
import { inApp } from '../lib/api'
import { Tip, cn } from './ui'

async function win() {
  const { getCurrentWindow } = await import('@tauri-apps/api/window')
  return getCurrentWindow()
}

function windowCommand(action: 'minimize' | 'toggleMaximize' | 'close') {
  const label = action === 'toggleMaximize' ? 'resize' : action
  void win().then(w => w[action]()).catch(e => toast.error(`Could not ${label} the window: ${e}`))
}

export function TitleBar() {
  const [max, setMax] = useState(false)
  useEffect(() => {
    if (!inApp) return
    let disposed = false
    let off = () => {}
    win().then(async (w) => {
      const update = () => w.isMaximized().then(value => { if (!disposed) setMax(value) })
        .catch(e => { if (!disposed) toast.error(`Could not read the window size: ${e}`) })
      await update()
      const unlisten = await w.onResized(() => { void update() })
      if (disposed) unlisten()
      else off = unlisten
    }).catch(e => { if (!disposed) toast.error(`Could not set up the window controls: ${e}`) })
    return () => { disposed = true; off() }
  }, [])
  if (!inApp) return null
  const btn = 'grid h-9 w-11 place-items-center text-muted transition-colors duration-100 hover:bg-white/[0.07] hover:text-fg'
  return (
    <div data-tauri-drag-region className="fixed inset-x-0 top-0 z-30 flex h-9 justify-end">
      <Tip content="Minimize" side="bottom">
        <button type="button" aria-label="Minimize" className={btn} onClick={() => windowCommand('minimize')}>
          <Minus className="size-4" />
        </button>
      </Tip>
      <Tip content={max ? 'Restore down' : 'Maximize'} side="bottom">
        <button type="button" aria-label={max ? 'Restore down' : 'Maximize'} className={btn} onClick={() => windowCommand('toggleMaximize')}>
          {max ? <Copy className="size-3.5 -scale-x-100" /> : <Square className="size-3.5" />}
        </button>
      </Tip>
      <Tip content="Close to the tray. The tunnels and downloads keep running; quit from the tray icon." side="bottom">
        <button type="button" aria-label="Close" className={cn(btn, 'hover:bg-[#c42b1c] hover:text-white')} onClick={() => windowCommand('close')}>
          <X className="size-4" />
        </button>
      </Tip>
    </div>
  )
}
