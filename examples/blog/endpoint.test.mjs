import assert from 'node:assert/strict'
import test from 'node:test'
import manifest from './artifact.json' with { type: 'json' }
import posts from './server/posts.js'

const article = { id: 'test #1', revision: 'r1', fields: { title: 'Demo', body: 'Large PRINT' } }
const ctx = { store(name) {
  assert.equal(name, 'posts')
  return { find: async ({ cursor }) => cursor === 'page2'
    ? { records: [article] }
    : { records: [{ ...article, fields: { ...article.fields, draft: true } }], nextCursor: 'page2' } }
} }

test('Blog limits its private catalog to published post reads', async () => {
  assert.equal(manifest.external, false)
  assert.deepEqual(Object.keys(manifest.stores), ['posts'])
  assert.equal(manifest.stores.posts.alias, 'artifacts')
  assert.deepEqual(manifest.stores.posts.operations, ['find'])
  assert.equal(manifest.prompts, undefined)
  const first = await posts(ctx, {})
  assert.deepEqual(first, { posts: [], nextCursor: 'page2' })
  const result = await posts(ctx, { query: 'print', cursor: first.nextCursor })
  assert.deepEqual(result.posts, [{ id: article.id, revision: 'r1', title: 'Demo', path: '/posts/test%20%231' }])
  assert.equal((await posts(ctx, { id: article.id })).post.body, 'Large PRINT')
  assert.deepEqual(await posts(ctx, { id: 'absent' }), { post: null, nextCursor: '' })
})

test('post lookup honors access errors and returns a continuation after a bounded scan', async () => {
  let calls = 0
  const page = async () => ({ records: [], nextCursor: String(++calls) })
  const store = () => ({ find: page })
  assert.deepEqual(await posts({ store }, { id: 'later' }), { post: null, nextCursor: '8' })
  await assert.rejects(posts({ store: () => ({ find() { throw Error('denied') } }) }, {}), /denied/)
})
