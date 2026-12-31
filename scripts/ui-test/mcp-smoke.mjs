
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { createInterface } from 'node:readline'
import { resolve } from 'node:path'

const [, , binary = 'target/release/twintunnel-ui-mcp.exe', ...scenarios] = process.argv
const child = spawn(resolve(binary), [], { stdio: ['pipe', 'pipe', 'inherit'], windowsHide: true })
const lines = createInterface({ input: child.stdout })
const messages = lines[Symbol.asyncIterator]()
let id = 0

async function request(method, params) {
  child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: ++id, method, params }) + '\n')
  const timer = setTimeout(() => child.kill(), 30000)
  try {
    const next = await messages.next()
    assert(!next.done, 'MCP connection closed before ' + method)
    const reply = JSON.parse(next.value)
    assert.equal(reply.id, id)
    assert(!reply.error, JSON.stringify(reply.error))
    return reply.result
  } finally { clearTimeout(timer) }
}

async function tool(name, args = {}) {
  const result = await request('tools/call', { name, arguments: args })
  assert(!result.isError, result.content[0].text)
  return JSON.parse(result.content[0].text)
}

try {
  const init = await request('initialize', { protocolVersion: '2025-11-25', capabilities: {}, clientInfo: { name: 'twintunnel-test', version: '1' } })
  assert.equal(init.protocolVersion, '2025-11-25')
  child.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
  const { tools } = await request('tools/list')
  for (const name of ['ui_snapshot', 'ui_navigate', 'ui_click', 'ui_scroll', 'ui_type', 'ui_stress']) assert(tools.some(tool => tool.name === name))
  await tool('ui_navigate', { page: 'Other apps' })
  const { savedSchedule, scheduleWrites } = await tool('ui_stress', { scenario: 'schedule' })
  assert.equal(scheduleWrites, 2)
  assert.deepEqual(savedSchedule?.days, [false, false, false, false, false, false, true])
  await tool('ui_navigate', { page: 'Downloads' })
  const downloads = await tool('ui_snapshot')
  assert.equal(downloads.page, 'Downloads')
  assert(downloads.buttons.some(name => name === 'Fixture download 0000'))
  assert(downloads.fixture.stateCalls > 0)
  await tool('ui_type', { label: 'Download links', text: 'https://example.invalid/synthetic.iso' })
  await tool('ui_click', { label: 'Review' })
  for (let attempt = 0; attempt < 15; attempt++) {
    const view = await tool('ui_snapshot')
    if (view.buttons.includes('Download anyway')) break
    await new Promise(resolve => setTimeout(resolve, 30))
  }
  await tool('ui_click', { label: 'Cancel' })
  assert.equal((await tool('ui_snapshot')).fixture.lastDownload, undefined)
  await tool('ui_click', { label: 'Review' })
  for (let attempt = 0; attempt < 15; attempt++) {
    if ((await tool('ui_snapshot')).buttons.includes('Download anyway')) break
    await new Promise(resolve => setTimeout(resolve, 30))
  }
  await tool('ui_click', { label: 'Download anyway' })
  const chosen = (await tool('ui_snapshot')).fixture.lastDownload
  assert.equal(chosen?.source, 'https://example.invalid/synthetic.iso')
  assert.equal(chosen?.dir, undefined, 'The untouched default should use file-type folders')
  await tool('ui_type', { label: 'Download links', text: 'https://example.invalid/another.iso' })
  await tool('ui_click', { label: 'Review' })
  await tool('ui_type', { label: 'Save to', text: 'C:/Explicit' })
  for (let attempt = 0; attempt < 15; attempt++) {
    if ((await tool('ui_snapshot')).buttons.includes('Download anyway')) break
    await new Promise(resolve => setTimeout(resolve, 30))
  }
  await tool('ui_click', { label: 'Download anyway' })
  assert.equal((await tool('ui_snapshot')).fixture.lastDownload?.dir, 'C:/Explicit')
  const bottom = await tool('ui_scroll', { position: 'bottom' })
  assert(bottom.top > 10000)
  const top = await tool('ui_scroll', { position: 'top' })
  assert.equal(top.top, 0)
  for (let attempt = 0; attempt < 30; attempt++) {
    if ((await tool('ui_snapshot')).buttons.includes('Fixture download 0000')) break
    await new Promise(resolve => setTimeout(resolve, 30))
  }
  await tool('ui_click', { label: 'Fixture download 0000' })
  await tool('ui_type', { label: 'Find files', text: 'Fixture file 58.bin' })
  const firstPeers = (await tool('ui_snapshot')).buttons.find(name => name.startsWith('Peers'))
  await tool('ui_click', { label: firstPeers || 'Peers' })
  let peers
  for (let attempt = 0; attempt < 75; attempt++) {
    peers = await tool('ui_snapshot')
    if (peers.fixture.peerSamples >= 2 && peers.peerRows > 1) break
    await new Promise(resolve => setTimeout(resolve, 30))
  }
  assert(peers.fixture.peerSamples >= 2)
  assert.equal(peers.peerCount, 3000)
  assert(peers.peerRows > 1 && peers.peerRows < 200)
  const bad = await request('tools/call', { name: 'ui_navigate', arguments: { page: 'invalid' } })
  assert.equal(bad.isError, true)
  console.log('Windows WebView2 MCP discovery, folder confirmation, duplicate warning, cancellation, navigation and invalid input passed.')
  for (const scenario of scenarios) {
    await tool('ui_navigate', { page: 'Overview' })
    console.log(JSON.stringify(await tool('ui_stress', { scenario })))
  }
} finally {
  child.stdin.end()
  const timer = setTimeout(() => child.kill(), 3000)
  await new Promise(resolve => {
    if (child.exitCode != null || child.signalCode != null) resolve()
    else child.once('close', resolve)
  })
  clearTimeout(timer)
}
