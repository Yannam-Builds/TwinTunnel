import { useEffect, useState } from 'react'
import { bytes, call, pickFolder, type Link } from '../lib/api'
import { useAction } from '../lib/store'
import { Button, Dialog, inputCls } from './ui'

const recentKey = 'tt.download.folders'
export function recentFolders(): string[] {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(recentKey) ?? '[]')
    return Array.isArray(value) ? value.filter((dir): dir is string => typeof dir === 'string').slice(0, 5) : []
  } catch { return [] }
}

type Preview = { name: string; dir?: string; size: number | null; duplicate: boolean; routes: string[]; ranges: boolean }
export type DownloadOptions = { dir?: string; name?: string }

export function NewDownload({ sources, initialDir, organize, links, networks, close, submit }: {
  sources: string[]; initialDir: string; organize: boolean; links: Link[]; networks: string[]; close: () => void
  submit: (options: DownloadOptions) => Promise<boolean>
}) {
  const act = useAction()
  const [dir, setDir] = useState(initialDir)
  const [folderChosen, setFolderChosen] = useState(false)
  const [filename, setFilename] = useState('')
  const [preview, setPreview] = useState<Preview>()
  const [checking, setChecking] = useState(false)
  const [free, setFree] = useState<number | null>(null)
  const [busy, setBusy] = useState(false)
  const singleHttp = sources.length === 1 && /^https?:\/\//i.test(sources[0])
  const hasTorrent = sources.some(source => source.startsWith('magnet:') || source.endsWith('.torrent') && !source.startsWith('http'))
  const routes = links.filter(link => preview?.routes.includes(link.id))
  const changeDir = (next: string) => {
    setFolderChosen(true)
    if (dir === next) return
    setFree(null)
    setPreview(undefined)
    setDir(next)
  }
  useEffect(() => {
    let active = true
    if (!singleHttp || !dir.trim()) { setChecking(false); return }
    setPreview(undefined)
    setChecking(true)
    const timer = setTimeout(() => {
      call<Preview>('download_preview', { source: sources[0], dir: folderChosen ? dir.trim() : undefined, name: filename.trim() || undefined, networks })
        .then(result => { if (active) setPreview(result) })
        .catch(() => {})
        .finally(() => { if (active) setChecking(false) })
    }, 250)
    return () => { active = false; clearTimeout(timer) }
  }, [singleHttp, sources, dir, folderChosen, filename, networks])
  useEffect(() => {
    let active = true
    const timer = setTimeout(() => {
      call<number | null>('folder_space', { dir: dir.trim() }).then(value => { if (active) setFree(value) }).catch(() => { if (active) setFree(null) })
    }, 250)
    return () => { active = false; clearTimeout(timer) }
  }, [dir])
  const size = preview?.size
  const estimate = size == null || !routes.length ? null : size / routes.length
  const capped = routes.filter(link => link.budget?.limit != null)
  const lowDisk = size != null && free != null && size > free

  return <Dialog open onOpenChange={open => { if (!open && !busy) close() }} title={sources.length > 1 ? 'New downloads' : 'New download'}>
    <div className="space-y-3">
      {singleHttp && <label className="block text-sm">Filename
        <input title="Rename this download before it starts" className={inputCls} placeholder={preview?.name ?? 'Automatic filename'} value={filename} onChange={event => setFilename(event.target.value)} />
      </label>}
      <label className="block text-sm">Save to
        <div className="flex gap-2">
          <input title="Folder for these downloads" className={inputCls} value={dir} onChange={event => changeDir(event.target.value)} />
          <Button type="button" onClick={async () => { const path = await act(() => pickFolder(dir)); if (path) changeDir(path) }} tip="Choose the destination folder">Browse</Button>
        </div>
      </label>
      {organize && !folderChosen && preview?.dir && preview.dir !== initialDir && <p className="text-xs text-muted">Files of this type go to {preview.dir}.</p>}
      {organize && !folderChosen && sources.length > 1 && <p className="text-xs text-muted">Direct downloads use folders based on their file type.</p>}
      {recentFolders().length > 0 && <select aria-label="Recent folders" title="Choose a recently used folder" className={inputCls} value="" onChange={event => { if (event.target.value) changeDir(event.target.value) }}>
        <option value="">Recent folders</option>
        {recentFolders().map(folder => <option key={folder}>{folder}</option>)}
      </select>}
      <p className="text-xs text-muted">{checking ? 'Checking file size…' : size == null ? 'Size unknown' : bytes(size)} · {free == null ? 'Free space unknown' : bytes(free) + ' free'}</p>
      {hasTorrent && <p className="text-xs text-muted">Torrents choose networks automatically.</p>}
      {!!routes.length && <ul className="text-xs text-muted">{routes.map(link => <li key={link.id}>{link.name}{estimate != null && ' · about ' + bytes(estimate) + (preview?.ranges && routes.length > 1 ? ' at an even split' : '')}</li>)}</ul>}
      {capped.some(link => estimate != null && estimate > Math.max(0, link.budget!.limit! - link.budget!.used)) && <p className="text-sm text-amber-300">This download could hit a network’s data limit. Actual usage depends on speed and availability.</p>}
      {lowDisk && <p className="text-sm text-amber-300">This file is larger than the available space.</p>}
      {preview?.duplicate && <p className="text-sm text-amber-300">This download is already in your list.</p>}
      <div className="flex justify-end gap-2">
        <Button onClick={close} disabled={busy} tip="Close without downloading">Cancel</Button>
        <Button variant="primary" disabled={busy || lowDisk || !dir.trim()} tip="Add downloads using this folder" onClick={async () => {
          setBusy(true)
          const folder = dir.trim()
          try {
            if (await submit({ dir: folderChosen ? folder : undefined, name: filename.trim() || undefined })) {
              localStorage.setItem(recentKey, JSON.stringify([folder, ...recentFolders().filter(path => path !== folder)].slice(0, 5)))
              close()
            }
          } finally { setBusy(false) }
        }}>{preview?.duplicate ? 'Download anyway' : 'Download'}</Button>
      </div>
    </div>
  </Dialog>
}
