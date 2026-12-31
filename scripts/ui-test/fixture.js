
(() => {
  const size = 800
  const colors = ['#60a5fa', '#f472b6', '#34d399', '#fbbf24', '#a78bfa', '#fb923c']
  const links = Array.from({ length: 8 }, (_, i) => ({
    id: 'net-' + i, name: 'Test network ' + (i + 1), adapter: 'Adapter ' + i,
    adapterKind: i % 2 ? 'wifi' : 'ethernet', adapterIp: null, vpn: true, provider: 'WireGuard',
    color: colors[i % colors.length], weight: 1, enabled: true, state: { kind: 'up' }, usable: true,
    active: i + 1, total: i * 95, failures: 0, down: 0, up: 0, downTotal: 0, upTotal: 0,
    endpoint: null, handshakeAgeSec: null, priority: 'balanced', downMbps: null, upMbps: null,
    hotspot: false, budget: null
  }))
  const downloads = Array.from({ length: size }, (_, i) => ({
    id: 'job-' + i, kind: i % 3 === 0 ? 'torrent' : 'http',
    name: 'Fixture download ' + String(i).padStart(4, '0'), source: 'https://fixture.invalid/' + i,
    dir: 'C:/Fixture', status: i < 30 ? 'running' : i % 4 === 0 ? 'paused' : 'done',
    error: null, total: 250000000, done: i < 30 ? 10000000 : 250000000, rate: 0, peers: 8,
    eta_sec: 120, networks: [], per_link: i < 30 ? { 'net-0': 7000000, 'net-1': 3000000 } : {},
    ranges: true, added: 100000 + i, up_rate: 0, uploaded: 0, ratio: 0, down_limit: 0,
    up_limit: 0, ratio_limit: null, queue_pos: null, wait: null, retry_in: null, attempts: 0,
    needs_link: false, sha256: null
  }))
  const files = Array.from({ length: 3200 }, (_, i) => ({
    index: i, path: 'Folder ' + (i % 48) + '/Fixture file ' + i + '.bin',
    size: 800000, done: i * 120, priority: 1
  }))
  const peers = Array.from({ length: 3000 }, (_, i) => ({
    addr: '192.0.2.' + (i % 250 + 1) + ':' + (6000 + i), client: 'Fixture peer',
    via: links[i % links.length].name, down: 0, up: 0, downloaded: i * 120000, uploaded: 0, pieces: 20
  }))
  const settings = {
    listen: '127.0.0.1:1080', allowDirect: false, downloadDir: 'C:/Fixture', organizeDownloads: true, systemWide: false,
    torrentDownLimit: 0, torrentUpLimit: 0, maxActiveTorrents: 3, seedRatio: null, maxActiveHttp: 3,
    schedule: { enabled: false, days: Array(7).fill(true), start: 0, end: 0 },
    slowMode: false, slowLimit: 5, protectRealtime: false
  }
  let tick = 0
  let delay = 0
  let concurrent = 0
  const counts = { stateCalls: 0, peakConcurrent: 0 }
  function state() {
    const next = ++tick
    const history = Array.from({ length: 120 }, (_, i) => ({
      t: next + i,
      down: Object.fromEntries(links.map((link, j) => [link.id, 1800000 + ((i + j + next) % 18) * 95000])),
      up: {}
    }))
    return {
      links: links.map((link, i) => ({ ...link, down: (next + i) * 135000, up: (next + i) * 5400 })),
      adapters: [], settings, backupInUse: false, profiles: [], rules: [], apps: [], proxyError: null, events: [],
      history, system: { on: false, admin: true, error: null, platform: 'windows' },
      downloads: downloads.map((row, i) => row.status === 'running'
        ? { ...row, rate: 3500000 + i * 35000 + next * 1000, done: Math.min(row.total, row.done + next * 35000) }
        : row)
    }
  }
  async function call(command, args) {
    if (command === 'state') {
      counts.stateCalls++
      counts.peakConcurrent = Math.max(counts.peakConcurrent, ++concurrent)
      try {
        if (delay) await new Promise(resolve => setTimeout(resolve, delay))
        return state()
      } finally { concurrent-- }
    }
    if (command === 'download_preview') return { name: 'fixture.iso', dir: args.dir ?? 'C:/Fixture/Software', size: 8192, duplicate: true, routes: [links[0].id], ranges: true }
    if (command === 'folder_space') return 10 ** 9
    if (command === 'set_ask_download_folder') { settings.askDownloadFolder = Boolean(args.on); return { ok: true } }
    if (command === 'add_download') { counts.lastDownload = { ...args }; return { id: 'offline-fixture' } }
    if (command === 'torrent_detail') {
      const sample = counts.peerSamples = (counts.peerSamples || 0) + Number(args.section === 'peers')
      return {
        files: !args.section || args.section === 'files' ? files : [],
        peers: args.section === 'peers' ? peers.map((peer, i) => ({ ...peer, down: i * 200 + sample * 300, up: i * 30 + sample })) : [],
        trackers: [], pieces: null, pieceCount: 0, infoHash: 'fixture'
      }
    }
    if (command === 'set_download_settings') {
      if (args.schedule) counts.scheduleWrites = (counts.scheduleWrites || 0) + 1
      await new Promise(resolve => setTimeout(resolve, 300))
      if (args.schedule) {
        settings.schedule = args.schedule
        counts.savedSchedule = args.schedule
      }
      return { ok: true }
    }
    if (command === 'startup_status') return { enabled: false, admin: true, viaTask: false }
    if (command === 'extension_info') return { path: '', firefox: '', chromeExists: false, firefoxExists: false }
    if (command === 'admin_status') return { admin: true, askOnce: false, optedOut: false }
    if (command === 'speedtest_status') return { phase: 'idle', running: false, links: [], samples: [] }
    // @personal-begin
    if (command === 'search_settings') return { providers: [{ id: 'fixture', name: 'Local fixture', on: true, nsfw: false, categories: [] }], indexers: [], bookmarks: [], history: [], dohServers: [], safe: true, keepHistory: false, doh: null }
    if (command === 'search') return {
      hits: Array.from({ length: 600 }, (_, i) => ({
        name: 'Search fixture result ' + i, provider: 'Local fixture', providerId: 'fixture',
        infoHash: 'fixture-' + i, magnet: 'magnet:?xt=urn:btih:' + String(i).padStart(40, '0'),
        magnetPage: null, size: 400000, seeders: 620 - i, peers: 3, uploaded: null, category: 'other', details: null
      })),
      errors: [], asked: ['Local fixture']
    }
    if (command === 'search_history' || command === 'search_saved') return []
    // @personal-end
    if (command === 'get_log') return { text: '' }
    if (command === 'get_autostart') return false
    if (command === 'set_ui_language') {
      if (!['en', 'es'].includes(args.language)) throw new Error('Choose English or Spanish.')
      settings.uiLanguage = args.language
      return { ok: true }
    }
    if (command === 'set_slow_mode') { settings.slowMode = Boolean(args.on); return { ok: true } }
    throw new Error('Unavailable in the offline UI fixture: ' + command)
  }
  window.__ttFixture = { call, counts, setDelay: (value) => { delay = value } }
})()
