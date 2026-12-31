
import { spawn } from 'node:child_process'
import { createServer } from 'node:http'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { extname, join, resolve, sep } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'

const dist = resolve(process.argv[2] ?? 'app/dist')
const chrome = process.env.TT_CHROME ?? 'C:/Program Files/Google/Chrome/Application/chrome.exe'
const scripts = ['fixture.js', 'actions.js']
const preload = (await Promise.all(scripts.map(path => readFile(new URL(path, import.meta.url), 'utf8')))).join('\n;\n')
const mime = { '.js': 'application/javascript', '.css': 'text/css', '.html': 'text/html', '.woff2': 'font/woff2' }
const server = createServer(async (req, res) => {
  const name = new URL(req.url, 'http://127.0.0.1').pathname
  const path = resolve(dist, '.' + (name === '/' ? '/index.html' : name))
  if (!path.startsWith(dist + sep)) return res.writeHead(403).end()
  try {
    res.writeHead(200, {
      'Content-Type': mime[extname(path)] ?? 'application/octet-stream',
      'Content-Security-Policy': "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'none'"
    }).end(await readFile(path))
  } catch { res.destroy() }
})
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
const origin = 'http://127.0.0.1:' + server.address().port
const profile = await mkdtemp(join(tmpdir(), 'twintunnel-ui-'))
const browser = spawn(chrome, ['--headless', '--disable-background-networking', '--disable-component-update',
  '--disable-sync', '--no-first-run', '--no-default-browser-check', '--remote-debugging-pipe',
  '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1', '--window-size=1280,860', '--user-data-dir=' + profile, 'about:blank'],
  { stdio: ['ignore', 'ignore', 'ignore', 'pipe', 'pipe'], windowsHide: true })
const waiting = new Map()
browser.on('error', error => { for (const { reject } of waiting.values()) reject(error) })
let buffer = '', id = 0
browser.stdio[4].setEncoding('utf8').on('data', chunk => {
  buffer += chunk
  for (;;) {
    const end = buffer.indexOf('\0')
    if (end < 0) break
    const reply = JSON.parse(buffer.slice(0, end))
    buffer = buffer.slice(end + 1)
    if (reply.method === 'Runtime.exceptionThrown') console.error(reply.params.exceptionDetails.exception?.description ?? reply.params.exceptionDetails.text)
    const request = waiting.get(reply.id)
    if (!request) continue
    waiting.delete(reply.id)
    if (reply.error) request.reject(new Error(JSON.stringify(reply.error)))
    else request.resolve(reply.result)
  }
})
function send(method, params = {}, sessionId) {
  const requestId = ++id
  return new Promise((resolve, reject) => {
    const timeout = setTimeout(() => { waiting.delete(requestId); reject(new Error('CDP timeout: ' + method)) }, 30000)
    waiting.set(requestId, {
      resolve: value => { clearTimeout(timeout); resolve(value) },
      reject: error => { clearTimeout(timeout); reject(error) }
    })
    browser.stdio[3].write(JSON.stringify({ id: requestId, method, params, sessionId }) + '\0')
  })
}
try {
  const { targetInfos } = await send('Target.getTargets')
  const { sessionId } = await send('Target.attachToTarget', { targetId: targetInfos.find(t => t.type === 'page').targetId, flatten: true })
  const cdp = (method, params) => send(method, params, sessionId)
  await cdp('Page.enable')
  await cdp('Runtime.enable')
  const cpu = Number(process.env.TT_UI_CPU_RATE ?? 1)
  if (cpu > 1) await cdp('Emulation.setCPUThrottlingRate', { rate: cpu })
  await cdp('Emulation.setDeviceMetricsOverride', { width: 1240, height: 820, deviceScaleFactor: 1, mobile: false })
  await cdp('Page.addScriptToEvaluateOnNewDocument', { source: preload
    + '\n;\nconst originalFetch = window.fetch; window.fetch = async (input, config) => {\n'
    + '  const match = typeof input === "string" && input.match(/^\\/api\\/(\\w+)$/);\n'
    + '  if (!match) return originalFetch(input, config);\n'
    + '  try { return Response.json(await window.__ttFixture.call(match[1], JSON.parse(config.body))); }\n'
    + '  catch (error) { return Response.json({ error: error.message }, { status: 400 }); }\n};'
  })
  const evaluate = async expression => {
    const { result, exceptionDetails } = await cdp('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true })
    if (exceptionDetails) throw new Error(result.description ?? exceptionDetails.text)
    return result.value
  }
  const scenarios = process.argv.slice(3)
  for (const scenario of scenarios.length ? scenarios : ['navigation', 'downloads', 'torrent', 'search', 'networks', 'slow_state']) {
    await cdp('Page.navigate', { url: origin })
    await sleep(600)
    const result = await evaluate('window.__ttUi.stress(' + JSON.stringify(scenario) + ')').catch(async error => { console.error(await evaluate('({ ui: window.__ttUi?.snapshot(), body: document.body.innerText.slice(0, 400) })')); throw error })
    console.log(JSON.stringify(result))
  }
} finally {
  await send('Browser.close').catch(() => browser.kill())
  await new Promise(resolve => server.close(resolve))
  await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }).catch(() => {})
}
