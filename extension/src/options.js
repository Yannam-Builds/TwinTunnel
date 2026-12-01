/* global api, loadSettings, saveSettings, siteOf */
const $ = (id) => document.getElementById(id)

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
