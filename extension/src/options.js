/* global api, connection, loadSettings, saveSettings, siteOf, pairBridge, unpairBridge, forgetPairing, reach */
const $ = (id) => document.getElementById(id)
const say = (text) => { $('pair-status').textContent = text }

const UNPAIRED = {
  ok: 'Unpaired. TwinTunnel deleted its key for this browser and refuses it from now on.',
  closed: 'Not unpaired: TwinTunnel isn’t open. Open it and try again, or forget the pairing in this browser only.',
  update: 'Not unpaired: update TwinTunnel and try again, or forget the pairing in this browser only.',
  pair: 'The TwinTunnel that is open doesn’t know this pairing, so it had nothing to remove. You can forget it in this browser.',
  unknown: 'TwinTunnel didn’t confirm the removal, so this browser kept the pairing. Try again. If it keeps failing, update TwinTunnel or forget the pairing in this browser only.'
}

async function renderPairing() {
  const [{ pairing }, state] = await Promise.all([api.storage.local.get('pairing'), reach()])
  // A pairing the app doesn't know (it was reset, say) can be replaced.
  $('pair').hidden = $('consent-row').hidden = Boolean(pairing) && state !== 'pair'
  $('unpair').hidden = !pairing
  if (!pairing) $('forget').hidden = true
  if (pairing && !$('pair-status').textContent) {
    say(pairing.contextConsent !== true
      ? 'Review sharing before using your previous pairing. Your saved capture choice still applies.'
      : state === 'ok'
      ? 'Paired with TwinTunnel.'
      : state === 'pair'
        ? 'The TwinTunnel that is open doesn’t know this pairing. Pair again to use it.'
        : 'Paired, but TwinTunnel isn’t answering right now.')
  }
}

$('consent').addEventListener('change', () => { $('pair').disabled = !$('consent').checked })
$('pair').addEventListener('click', async () => {
  if (!$('consent').checked) return
  $('pair').disabled = $('consent').disabled = $('unpair').disabled = true
  say('Starting pairing…')
  try {
    const { pairing } = await api.storage.local.get('pairing')
    const previous = pairing && pairing.contextConsent !== true && await connection(true)
    if (previous && typeof previous !== 'string') {
      await api.storage.local.set({ pairing: { ...pairing, contextConsent: true } })
    } else {
      await pairBridge((code) => say('Pairing code ' + code))
    }
    $('consent').checked = false // asked again for the next pairing
    $('forget').hidden = true
    say('Paired with TwinTunnel.')
  } catch (e) {
    say(e instanceof Error ? e.message : 'Pairing failed.')
  } finally {
    $('consent').disabled = $('unpair').disabled = false
    $('pair').disabled = !$('consent').checked
    void renderPairing()
  }
})
$('unpair').addEventListener('click', async () => {
  $('unpair').disabled = $('forget').disabled = true
  say('Unpairing…')
  const result = await unpairBridge().catch(() => 'unknown')
  $('unpair').disabled = $('forget').disabled = false
  $('forget').hidden = result === 'ok'
  say(UNPAIRED[result])
  void renderPairing()
})
$('forget').addEventListener('click', async () => {
  try {
    await forgetPairing()
    say('Forgotten in this browser only. TwinTunnel may still have its key, but this browser can’t use it any more.')
  } catch {
    say('The browser couldn’t delete the pairing. Try again.')
  }
  void renderPairing()
})
void renderPairing()

async function render() {
  const s = await loadSettings()
  $('capture').checked = s.capture
  $('skip').checked = s.skipSmall
  $('min').value = String(s.minMegabytes)
  const list = $('sites')
  list.replaceChildren(
    ...s.sites.map((site) => {
      const li = document.createElement('li')
      const name = document.createElement('span')
      name.textContent = site
      const rm = document.createElement('button')
      rm.className = 'ghost'
      rm.textContent = 'Remove'
      rm.title = `Capture downloads from ${site} again`
      rm.addEventListener('click', async () => {
        await saveSettings({ sites: (await loadSettings()).sites.filter((x) => x !== site) })
        void render()
      })
      li.append(name, rm)
      return li
    })
  )
}

$('capture').addEventListener('change', (e) => saveSettings({ capture: e.target.checked }))
$('skip').addEventListener('change', (e) => saveSettings({ skipSmall: e.target.checked }))
$('min').addEventListener('change', (e) => {
  const n = Math.min(10000, Math.max(1, Math.round(Number(e.target.value)) || 1))
  e.target.value = String(n)
  void saveSettings({ minMegabytes: n })
})
$('add').addEventListener('submit', async (e) => {
  e.preventDefault()
  const site = siteOf($('site').value)
  if (!site) {
    $('site').setCustomValidity('Enter a site like example.com')
    $('site').reportValidity()
    $('site').setCustomValidity('')
    return
  }
  const { sites } = await loadSettings()
  await saveSettings({ sites: [...new Set([...sites, site])].sort() })
  $('site').value = ''
  void render()
})
api.storage.onChanged.addListener(() => void render())
void render()
