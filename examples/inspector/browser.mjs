// Run with Playwright and its Chromium browser installed, from the repository root.
import { strict as assert } from 'node:assert'
import { execFileSync } from 'node:child_process'
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'

const { chromium } = createRequire(import.meta.url)('playwright')
const dir = mkdtempSync('examples/inspector/.browser-')
const shellId = 'svelte-v0'
const calls = []
const fixtures = {
  'server/discover': { serverInfo: { name: 'Fixture' }, effectivePermissions: {
    operations: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15], skillResources: true
  }, capabilities: {
    events: {}, prompts: {}, tools: {}, resources: { subscribe: true }, extensions: { 'io.modelcontextprotocol/skills': {} }
  } },
  'tools/list': { tools: [{ name: 'execute', inputSchema: { oneOf: [{
    required: ['action', 'input'],
    properties: { action: { const: 'item.update' }, input: { allOf: [{ properties: { id: { type: 'integer' } }, required: ['id'] }] } }
  }] } }] },
  'resources/templates/list': { resourceTemplates: [{ name: 'Items', uriTemplate: 'demo://items/{id}' }] },
  'resources/read': { contents: [{ text: 'Item contents' }, { mimeType: 'image/gif', blob: 'R0lGODlhAQABAAD/ACwAAAAAAQABAAACADs=' }] },
  'events/list': { events: [{ name: 'item.changed', inputSchema: { type: 'object' } }] },
  'skills/list': { skills: [{ uri: 'skill://demo/SKILL.md', frontmatter: { name: 'Demo skill' } }] },
  'skills/get': { skill: { resources: [{ uri: 'skill://demo/references/page.md' }] } },
  'prompts/list': { prompts: [{ name: 'review', arguments: [{ name: 'topic', required: true }] }] },
  'prompts/get': { messages: [{ role: 'user', content: { text: 'Review this' } }] }
}

let browser
try {
  cpSync('examples/inspector/src', `${dir}/modules/root`, { recursive: true })
  cpSync('examples/feedback/src', `${dir}/modules/feedback`, { recursive: true })
  writeFileSync(`${dir}/input.json`, JSON.stringify({ shellId, root: 'root', modules: {
    root: { shellId, entry: 'App.svelte', imports: { feedback: 'feedback' }, exports: {} },
    feedback: { shellId, entry: 'index.js', imports: {}, exports: {} }
  } }))
  execFileSync(process.execPath, ['builder/compile.mjs', dir, 'shells'])
  browser = await chromium.launch()
  const page = await browser.newPage({ viewport: { width: 1140, height: 900 }, hasTouch: true, reducedMotion: 'reduce' })
  const errors = []
  const ping = Promise.withResolvers()
  page.on('pageerror', error => { errors.push(error); console.error(error) })
  page.setDefaultTimeout(4000)
  await page.route('**/*', route => {
    const path = new URL(route.request().url()).pathname
    if (path === '/') return route.fulfill({ contentType: 'text/html', body: readFileSync(`${dir}/dist/index.html`, 'utf8')
      .replace('<head>', '<head><script id="artifact-context" type="application/json">{}</script><script>window.__artifactsPwa=true;window.__installable=false</script>') })
    if (path.startsWith('/assets/')) return route.fulfill({ path: `${dir}/dist${path}` })
    if (path === '/_pwa/session') return route.fulfill({ json: { servers: ['fixture', 'limited', 'dep.feedback.ui'] } })
    if (!['/_pwa/call', '/_pwa/stream'].includes(path)) return route.abort()
    const { alias, method, paramsJson } = route.request().postDataJSON()
    calls.push({ alias, method, params: JSON.parse(paramsJson) })
    if (method === 'tools/call') return route.fulfill({ status: 504, json: { error: 'Timed out' } })
    if (alias === 'limited' && method === 'ping') return ping.promise.then(() =>
      route.fulfill({ json: { resultJson: JSON.stringify({ stale: true }) } }))
    if (alias === 'limited' && method !== 'server/discover') return route.fulfill({ status: 403, json: { error: 'BINDING_DENIED' } })
    if (alias === 'limited') return route.fulfill({ json: { resultJson: JSON.stringify({
      capabilities: { tools: {}, prompts: {} }, effectivePermissions: { operations: [1, 2, 13] }
    }) } })
    if (method === 'events/stream') return route.fulfill({ body: JSON.stringify({ method: 'notifications/events/active',
      paramsJson: JSON.stringify({ cursor: 'checkpoint', truncated: true }) }) })
    return route.fulfill({ json: { resultJson: JSON.stringify(fixtures[method] ?? {}) } })
  })
  const button = name => page.getByRole('button', { name, exact: typeof name === 'string' })
  const click = name => button(name).click()
  const choose = async (key, item) => {
    await click(new RegExp(`^${key}`))
    await click(new RegExp(`^${item}`))
  }
  await page.goto('https://fixture.invalid/')
  await page.getByText('Negotiated capabilities').waitFor()
  assert.equal(await page.locator('header option').count(), 2)
  await button('Overview').focus()
  await page.keyboard.press('ArrowDown')
  assert.equal(await button(/^Tools/).evaluate(node => node === document.activeElement), true)
  await choose('Tools', 'execute')
  await page.getByRole('combobox', { name: 'Action' }).selectOption('item.update')
  await page.getByLabel('input.id').fill('472')
  await click('Edit JSON')
  assert.deepEqual(JSON.parse(await page.getByLabel('Arguments JSON').inputValue()), { action: 'item.update', input: { id: 472 } })
  await click('Use form')
  await click('Save redacted template')
  await click('Review tool call')
  await page.getByRole('dialog').waitFor()
  await page.keyboard.press('Escape')
  assert.equal(calls.filter(call => call.method === 'tools/call').length, 0)
  await click('Review tool call')
  await click('Confirm and send')
  await page.getByText(/Check for changes before calling again/).waitFor()
  assert.deepEqual(calls.filter(call => call.method === 'tools/call').map(call => call.params),
    [{ name: 'execute', arguments: { action: 'item.update', input: { id: 472 } } }])
  await page.locator('.entries summary').first().click()
  assert.equal(await button('Replay read').count(), 0)
  await page.locator('.entries summary').first().click()
  await click('Load template')
  assert.equal((await page.getByLabel('Arguments JSON').inputValue()).includes('472'), false)
  await choose('Templates', 'Items')
  await page.getByLabel('id *').fill('a/b')
  await click('Expand URI')
  assert.equal(await page.getByLabel('Resource URI', { exact: true }).inputValue(), 'demo://items/a%2Fb')
  await click('Read resource')
  await page.getByText('Item contents', { exact: true }).waitFor()
  await click('Media (1)')
  await page.locator('article img').waitFor()
  await click('JSON')
  assert.match(await page.locator('article > pre').innerText(), /Item contents/)
  await page.locator('.entries summary').first().click()
  await click('Replay read')
  await page.getByText('Item contents', { exact: true }).waitFor()
  assert.equal(calls.filter(call => call.method === 'resources/read').length, 2)
  await click('Pin for comparison')
  await choose('Skills', 'Demo skill')
  await click('Get skill')
  await click('Read skill://demo/references/page.md')
  assert.deepEqual(calls.slice(-3), [
    { alias: 'fixture', method: 'skills/list', params: {} },
    { alias: 'fixture', method: 'skills/get', params: { uri: 'skill://demo/SKILL.md' } },
    { alias: 'fixture', method: 'resources/read', params: { uri: 'skill://demo/references/page.md' } },
  ])
  assert.equal(await page.locator('article').count(), 2)
  await click('Unpin comparison')
  await choose('Events', 'item.changed')
  await click('Start stream')
  await page.getByText(/History truncated/).waitFor()
  await click('Reconnect from cursor')
  await page.getByText(/Attempt 2/).waitFor()
  await page.getByText(/Complete · Attempt 2/).waitFor()
  assert.equal(calls.at(-1).params.cursor, 'checkpoint')
  await page.setViewportSize({ width: 375, height: 720 })
  await button('Discovery').tap()
  await page.getByRole('dialog').waitFor()
  await page.goBack()
  await page.getByRole('dialog').waitFor({ state: 'hidden' })
  await button('Discovery').tap()
  await choose('Prompts', 'review')
  await page.getByLabel('topic').fill('tomorrow')
  await click('Get prompt')
  await page.getByText('Review this', { exact: true }).waitFor()
  assert.deepEqual(calls.at(-1).params, { name: 'review', arguments: { topic: 'tomorrow' } })
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)
  await page.setViewportSize({ width: 900, height: 440 })
  await page.addStyleTag({ content: 'html { font-size: 150% }' })
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)
  await page.emulateMedia({ forcedColors: 'active' })
  await page.locator('header select').selectOption('limited')
  await page.getByText('Negotiated capabilities').waitFor()
  assert.equal(await button(/^Prompts/).isDisabled(), true)
  assert.equal(await button(/^Tools/).isEnabled(), true)
  await click('Ping')
  await button('Cancel request').waitFor()
  await click(/^Tools/)
  await page.getByText(/Access denied/).first().waitFor()
  ping.resolve()
  await page.getByText('Denied ·', { exact: false }).waitFor({ state: 'attached' })
  assert.equal(await page.locator('.entries summary').count(), 1)
  assert.equal(await button('Cancel request').count(), 0)
  assert.equal(await page.getByText('Review this', { exact: true }).count(), 0)
  assert.equal(await button(/^Tools/).isDisabled(), true)
  assert.equal(calls.filter(call => call.method === 'tools/call').length, 1)
  assert.deepEqual(errors, [])
  console.log(`Inspector browser fixture passed (${calls.length} mocked requests)`)
} catch (error) {
  console.error(await browser?.contexts()[0]?.pages()[0]?.locator('body').innerText())
  throw error
} finally {
  await browser?.close()
  rmSync(dir, { recursive: true })
}
