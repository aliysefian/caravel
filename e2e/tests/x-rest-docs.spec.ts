import { expect, test } from '@playwright/test'
import { login, PASSWORD, USER } from './helpers'

// The REST API's own Swagger UI (`/docs/`), served from the binary: it must work offline, under the CSP, and
// execute real requests authenticated by the admin session (cookie) plus the CSRF token (header).

test('REST Swagger UI is self-contained and executes authorized requests', async ({ page, request }) => {
  const violations: string[] = []
  const external: string[] = []
  page.on('console', (m) => {
    if (/Content Security Policy|Refused to/i.test(m.text())) violations.push(m.text())
  })
  page.on('request', (r) => {
    const host = new URL(r.url()).hostname
    if (host !== '127.0.0.1' && host !== 'localhost') external.push(r.url())
  })

  await login(page)
  const csrf: string = await page.evaluate(async () => (await (await fetch('/admin/api/session')).json()).csrf_token)
  expect(csrf).toBeTruthy()

  await page.goto('/docs/')
  await expect(page.getByRole('heading', { name: /Blog API/ }).first()).toBeVisible()

  // Reads need only the session cookie, which the browser sends on its own.
  const list = page.locator('#operations-posts-posts_list')
  await list.locator('.opblock-summary').click()
  await list.getByRole('button', { name: 'Try it out' }).click()
  await list.getByRole('button', { name: 'Execute' }).click()
  await expect(list.locator('.live-responses-table tbody .response-col_status').first()).toHaveText('200')
  await expect(list.locator('.live-responses-table')).toContainText('"results"')

  // A write without the CSRF token is refused by the server (and says why).
  const create = page.locator('#operations-posts-posts_create')
  await create.locator('.opblock-summary').click()
  await create.getByRole('button', { name: 'Try it out' }).click()
  const body = create.locator('textarea.body-param__text')
  await body.fill(JSON.stringify({ title: 'From Swagger UI', content: 'created through /docs' }))
  await create.getByRole('button', { name: 'Execute' }).click()
  await expect(create.locator('.live-responses-table tbody .response-col_status').first()).toHaveText('403')

  // Authorize with the CSRF token (the session cookie scheme cannot be set from JS: HttpOnly), retry.
  await page.getByRole('button', { name: 'Authorize' }).first().click()
  const dialog = page.locator('.dialog-ux')
  await expect(dialog).toContainText('bearerToken')
  const csrfForm = dialog.locator('.auth-container', { hasText: 'csrfToken' }).last()
  await csrfForm.locator('input[type=text]').fill(csrf)
  await csrfForm.getByRole('button', { name: 'Apply credentials' }).click()
  await dialog.getByRole('button', { name: 'Close' }).first().click()
  await create.getByRole('button', { name: 'Execute' }).click()
  await expect(create.locator('.live-responses-table tbody .response-col_status').first()).toHaveText('201')
  await expect(create.locator('.live-responses-table')).toContainText('From Swagger UI')

  // The row is a real record: the admin API (same database) lists it.
  const admin = await page.request.get('/admin/api/models/posts/records?q=Swagger')
  expect(admin.status()).toBe(200)
  expect(JSON.stringify(await admin.json())).toContain('From Swagger UI')

  expect(violations, 'Swagger UI must not trip the Content-Security-Policy').toEqual([])
  expect(external, 'the docs must not fetch anything from the network').toEqual([])
  void request
  void USER
  void PASSWORD
})

test('the REST document is closed to anonymous callers and the API answers with Problem Details', async ({ request }) => {
  expect((await request.get('/openapi.json')).status()).toBe(401)
  const r = await request.get('/api/v1/posts/does-not-exist')
  expect(r.status()).toBe(404)
  expect(r.headers()['content-type']).toContain('application/problem+json')
  expect(await r.json()).toMatchObject({ status: 404, code: 'not-found' })
  // Anonymous callers can read (published posts only) but not write.
  expect((await request.get('/api/v1/posts')).status()).toBe(200)
  const w = await request.post('/api/v1/posts', { data: { title: 'x', content: 'y' } })
  expect(w.status()).toBe(401)
})
