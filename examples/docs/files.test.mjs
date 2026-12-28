import assert from 'node:assert/strict'
import test from 'node:test'
import { changes, destination, encode, preview, referringPages, resolve, route } from './src/files.js'

test('rendered document links resolve inside the store and drop stale backlinks', () => {
  const source = 'intro/README.md'
  const target = 'guide/page.md'
  const files = new Map([[source, { revision: 'one' }], [target, { revision: 'two' }]])
  const index = new Map([[source, { revision: 'one', links: ['../guide/page#title', 'https://example.org/'] }]])
  const links = () => referringPages(index, target, 'README.md', files)
  assert.deepEqual(links(), [source])
  assert.equal(destination(source, '../guide/page#title', 'README.md', files).path, target)
  for (const href of ['../../guide/page', '//outside', '/guide%2fpage.md', '/bad%zz', 'data:image/png;base64,x']) {
    assert.equal(destination(source, href, 'README.md', files), undefined)
  }
  files.get(source).revision = 'new'
  assert.deepEqual(links(), [])
  files.get(source).revision = 'one'
  files.delete(target)
  assert.deepEqual(links(), [])
})

test('links and UTF-8 bytes survive reserved characters, BOM, CRLF and large content', () => {
  const path = 'intro/#1?100%.md'
  assert.equal(resolve('', route(path), 'README.md').path, path)
  const bytes = new TextEncoder().encode('\ufeff# Heading\r\n' + 'À'.repeat(150000))
  assert.deepEqual(new TextEncoder().encode(preview(path, { contentType: 'text/markdown' }, encode(bytes)).text), bytes)
  assert.deepEqual(preview('data', {}, 'AP8='), {})
})

test('compare trims unchanged lines while preserving insertions and deletions', () => {
  assert.deepEqual(changes('A\nB\nC', 'A\nX\nY\nC'), { line: 2, before: 'B', after: 'X\nY' })
  assert.deepEqual(changes('A\nB\nC', 'A\nC'), { line: 2, before: 'B', after: '' })
})
