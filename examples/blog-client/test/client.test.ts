// The generated client against the real binary. `tsc` checks the other half of the contract: every
// `@ts-expect-error` below is a request the published document forbids, and fails the build if it ever compiles.
import assert from 'node:assert/strict'
import { after, before, test } from 'node:test'
import { blogClient, etagOf, fileBody, type Post, type PostCreate } from '../client.ts'
import { startBlog } from './server.ts'

let blog: Awaited<ReturnType<typeof startBlog>>
before(async () => {
  blog = await startBlog()
})
after(() => blog?.stop())

test('create, read, update, publish, list and delete with the types of the document', async () => {
  const api = blogClient(blog.baseUrl, blog.tokens.editor)
  const anonymous = blogClient(blog.baseUrl)

  const created = await api.POST('/api/v1/posts', { body: { title: 'From TypeScript', content: 'typed' } })
  assert.equal(created.response.status, 201)
  const post: Post = created.data!
  assert.deepEqual(post, {
    id: post.id,
    title: 'From TypeScript',
    content: 'typed',
    published: false,
    cover: null,
    has_attachment: false,
  })
  const path = { id: post.id }

  // Drafts do not exist for anonymous callers, and the error is typed too.
  const hidden = await anonymous.GET('/api/v1/posts/{id}', { params: { path } })
  assert.equal(hidden.response.status, 404)
  assert.equal(hidden.error?.code, 'not-found')

  const patched = await api.PATCH('/api/v1/posts/{id}', {
    params: { path, header: { 'If-Match': etagOf(created.response) } },
    body: { title: 'Renamed' },
  })
  assert.equal(patched.data?.title, 'Renamed')
  assert.equal(patched.data?.content, 'typed', 'absent fields are left alone')

  // The validator from before the PATCH is stale.
  const stale = await api.DELETE('/api/v1/posts/{id}', {
    params: { path, header: { 'If-Match': etagOf(created.response) } },
  })
  assert.equal(stale.response.status, 412)
  assert.equal(stale.error?.code, 'precondition-failed')

  const published = await api.POST('/api/v1/posts/{id}/publish', {
    params: { path, header: { 'If-Match': etagOf(patched.response) } },
  })
  assert.equal(published.data?.published, true)

  const page = await anonymous.GET('/api/v1/posts', { params: { query: { search: 'renamed', page_size: 1 } } })
  assert.equal(page.data?.count, 1)
  assert.equal(page.data?.results[0]?.id, post.id)

  const deleted = await api.DELETE('/api/v1/posts/{id}', {
    params: { path, header: { 'If-Match': etagOf(published.response) } },
  })
  assert.equal(deleted.response.status, 204)
})

test('a file is uploaded, downloaded and removed', async () => {
  const api = blogClient(blog.baseUrl, blog.tokens.editor)
  const created = await api.POST('/api/v1/posts', { body: { title: 'With a file', content: 'x' } })
  const path = { id: created.data!.id }
  const gif = new Uint8Array([...Buffer.from('GIF89a'), 1, 0, 1, 0, 0, 0, 0, 0x3b])

  const uploaded = await api.PUT('/api/v1/posts/{id}/cover', {
    params: { path, header: { 'If-Match': etagOf(created.response) } },
    body: fileBody(new File([gif], 'dot.gif')),
  })
  assert.equal(uploaded.response.status, 200)
  assert.match(uploaded.data!.cover!, /-dot\.gif$/)
  const file = await api.GET('/api/v1/posts/{id}/cover', { params: { path }, parseAs: 'arrayBuffer' })
  assert.equal(file.response.headers.get('content-type'), 'image/gif')
  assert.deepEqual(new Uint8Array(file.data as ArrayBuffer), gif)

  const wrong = await api.PUT('/api/v1/posts/{id}/cover', {
    params: { path, header: { 'If-Match': etagOf(uploaded.response) } },
    body: fileBody(new File(['<script>'], 'dot.gif')),
  })
  assert.equal(wrong.response.status, 422)
  assert.ok(wrong.error?.errors?.['file'])

  const removed = await api.DELETE('/api/v1/posts/{id}/cover', {
    params: { path, header: { 'If-Match': etagOf(uploaded.response) } },
  })
  assert.equal(removed.data?.cover, null)
})

test('access rules reach the client as typed problems', async () => {
  const body = { title: 'x', content: 'y' }
  const anonymous = await blogClient(blog.baseUrl).POST('/api/v1/posts', { body })
  assert.deepEqual([anonymous.response.status, anonymous.error?.code], [401, 'authentication-required'])
  const reader = await blogClient(blog.baseUrl, blog.tokens.reader).POST('/api/v1/posts', { body })
  assert.deepEqual([reader.response.status, reader.error?.code], [403, 'permission-denied'])
  const forged = await blogClient(blog.baseUrl, `${blog.tokens.editor}x`).GET('/api/v1/posts')
  assert.equal(forged.response.status, 401)
})

test('what the types forbid, the server refuses', async () => {
  const api = blogClient(blog.baseUrl, blog.tokens.editor)

  // @ts-expect-error `published` is not a writable field
  const massAssignment: PostCreate = { title: 'x', content: 'y', published: true }
  const extra = await api.POST('/api/v1/posts', { body: massAssignment })
  assert.equal(extra.response.status, 422)
  assert.ok(extra.error?.errors?.['published'])

  // @ts-expect-error `content` is required
  const missing = await api.POST('/api/v1/posts', { body: { title: 'x' } })
  assert.equal(missing.response.status, 422)
  assert.ok(missing.error?.errors?.['content'])

  // @ts-expect-error `content` is not a filter
  const filter = await api.GET('/api/v1/posts', { params: { query: { content: 'y' } } })
  assert.equal(filter.response.status, 400)

  const { data, response } = await api.POST('/api/v1/posts', { body: { title: 'x', content: 'y' } })
  const path = { id: data!.id }
  // @ts-expect-error a write to an existing object needs `If-Match`
  const blind = await api.PATCH('/api/v1/posts/{id}', { params: { path }, body: { title: 'z' } })
  assert.equal(blind.response.status, 428)
  await api.DELETE('/api/v1/posts/{id}', { params: { path, header: { 'If-Match': etagOf(response) } } })

  // Not expressible in the types: the length limit is enforced by the server only.
  const long = await api.POST('/api/v1/posts', { body: { title: 'x'.repeat(201), content: 'y' } })
  assert.equal(long.response.status, 422)
  assert.ok(long.error?.errors?.['title'])
})
