// Adding a magnet never holds the window up: its file list can take a while to arrive from peers,
// so that happens in the background with a note on screen, and the picker opens when it's here.
import { useCallback, useRef } from 'react'
import { toast } from 'sonner'
import { useChooseFiles } from '../components/TorrentDialogs'
import { call } from './api'
import { useRefresh } from './store'

const nameOf = (magnet: string) => {
  try { return new URL(magnet).searchParams.get('dn') ?? 'torrent' } catch { return 'torrent' }
}
const inFlight = new Set<string>()

export function useAddMagnet() {
  const choose = useChooseFiles()
  const refresh = useRefresh()
  const again = useRef<(source: string, args?: Record<string, unknown>) => Promise<boolean>>(async () => false)
  const add = useCallback(async (source: string, args: Record<string, unknown> = {}): Promise<boolean> => {
    const key = /btih:([^&]+)/i.exec(source)?.[1].toLowerCase() ?? source
    if (inFlight.has(key)) return true
    inFlight.add(key)
    const t = toast.loading(`Getting the file list of ${nameOf(source)}`, { description: 'You can keep using the app.' })
    try {
      const { id } = await call<{ id: string }>('add_download', { ...args, source, chooseFiles: true })
      toast.dismiss(t)
      choose(id)
      void refresh()
      return true
    } catch (e) {
      toast.error((e as Error).message, {
        id: t, description: nameOf(source), duration: 20_000,
        action: { label: 'Try again', onClick: () => { void again.current(source, args) } },
      })
      return false
    } finally {
      inFlight.delete(key)
    }
  }, [choose, refresh])
  again.current = add
  return add
}
