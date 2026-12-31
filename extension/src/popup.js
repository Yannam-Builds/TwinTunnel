/* global api, loadSettings, saveSettings, reach, excluded, siteOf, NOTICES */
const $ = (id) => document.getElementById(id)

async function currentHost() {
  const [tab] = await api.tabs.query({ active: true, currentWindow: true })
  try {
    const u = new URL(tab?.url ?? '')
    return /^https?:$/.test(u.protocol) ? u.hostname : null
  } catch {
    return null
  }
}

async function render() {
  const [settings, reached, host, granted, { notice }] = await Promise.all([
    loadSettings(),
    reach(),
    currentHost(),
    api.permissions.contains({ origins: ['<all_urls>'] }).catch(() => true),
    api.storage.local.get('notice')
  ])
  $('trouble').hidden = !notice
  $('trouble-text').textContent = NOTICES[notice] ?? ''
  $('capture').checked = settings.capture
  $('capture-hint').textContent = settings.capture && reached === 'ok' ? 'Downloads open in TwinTunnel' : 'The browser keeps its downloads'
  $('dot').className = 'dot ' + (reached === 'ok' ? 'on' : 'bad')
  $('state').textContent = reached === 'ok' ? 'connected' : reached === 'update' ? 'update the app' : reached === 'pair' ? 'pairing needed' : 'app closed'
  $('closed').hidden = reached !== 'closed'
  $('pairing').hidden = reached !== 'pair'
  $('access').hidden = granted
  $('site-row').hidden = !host
  if (host) {
    const off = excluded(settings.sites, [`https://${host}`])
    $('site-host').textContent = host
    $('site').checked = !off
    $('site-hint').textContent = off ? 'Downloads from here stay in the browser' : 'Captured on this site'
  }
}

$('capture').addEventListener('change', async (e) => {
  await saveSettings({ capture: e.target.checked })
  void render()
})
$('site').addEventListener('change', async (e) => {
  const host = siteOf($('site-host').textContent)
  if (!host) return
  const { sites } = await loadSettings()
  const rest = sites.filter((s) => s !== host)
  await saveSettings({ sites: e.target.checked ? rest : [...rest, host].sort() })
  void render()
})
$('dismiss').addEventListener('click', async () => {
  await api.storage.local.remove('notice')
  void render()
})
$('grant').addEventListener('click', async () => {
  await api.permissions.request({ origins: ['<all_urls>'] })
  void render()
})
$('open-app').addEventListener('click', () => {
  $('open-app').disabled = true
  api.runtime.sendMessage({ wake: true })
  setTimeout(() => {
    $('open-app').disabled = false
    void render()
  }, 11000)
})
function openOptions() {
  void api.runtime.openOptionsPage()
  window.close()
}
$('options').addEventListener('click', openOptions)
$('open-pairing').addEventListener('click', openOptions)
void render()
