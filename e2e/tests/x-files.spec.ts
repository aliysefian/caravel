import { expect, test, type Page } from '@playwright/test'
import { createPost, login } from './helpers'

// Uploaded files (ADR-0028): the admin form, the public page and the REST API's Swagger UI.

// A complete 1×1 picture: the browser has to decode it.
const PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64')
const picture = (name: string) => ({ name, mimeType: 'image/png', buffer: PNG })

async function openPost(page: Page, title: string) {
  await page.getByRole('row', { name: new RegExp(title) }).getByRole('button', { name: /^Edit/ }).click()
  return page.getByRole('dialog')
}

test('a cover is uploaded, shown, replaced and removed without losing other edits', async ({ page }) => {
  await login(page)
  await createPost(page, 'Post with files', 'original text', true)
  const dialog = await openPost(page, 'Post with files')
  const cover = dialog.getByTestId('file-cover')
  await dialog.getByLabel('Content').fill('edited but not saved')

  await cover.getByLabel('Choose cover').setInputFiles(picture('Holiday Photo.PNG'))
  await expect(cover.getByRole('link', { name: 'holiday-photo.png' })).toBeVisible()
  const image = cover.getByRole('img', { name: 'Current cover' })
  await expect.poll(() => image.evaluate((i: HTMLImageElement) => i.naturalWidth)).toBe(1)
  await expect(dialog.getByLabel('Content')).toHaveValue('edited but not saved')

  // Saving afterwards uses the new version of the record.
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog).toBeHidden()
  await expect(page.getByRole('link', { name: 'holiday-photo.png' })).toBeVisible()

  // The public page shows it.
  const id = await page.evaluate(async () =>
    (await (await fetch('/admin/api/models/posts/records?q=files')).json()).results[0].id)
  const visitor = await page.context().browser()!.newPage()
  await visitor.goto(new URL(`/posts/${id}`, page.url()).href)
  await expect
    .poll(() => visitor.locator('img.cover').evaluate((i: HTMLImageElement) => i.naturalWidth)).toBe(1)
  await visitor.close()

  const again = await openPost(page, 'Post with files')
  await expect(again.getByLabel('Content')).toHaveValue('edited but not saved')
  await again.getByTestId('file-cover').getByLabel('Choose cover').setInputFiles(picture('second.png'))
  await expect(again.getByRole('link', { name: 'second.png' })).toBeVisible()
  await expect(again.getByRole('link', { name: 'holiday-photo.png' })).toBeHidden()
  await again.getByRole('button', { name: 'Remove cover' }).click()
  await expect(again.getByRole('link', { name: 'second.png' })).toBeHidden()
  await expect(again.getByRole('button', { name: 'Upload cover' })).toBeEnabled()
})

test('refused files say why, and a conflict goes through the comparison', async ({ page }) => {
  await login(page)
  await createPost(page, 'Post with refused files', 'text')
  const dialog = await openPost(page, 'Post with refused files')
  const cover = dialog.getByTestId('file-cover')
  const choose = cover.getByLabel('Choose cover')

  await choose.setInputFiles({ name: 'a.png', mimeType: 'image/png', buffer: Buffer.from('<svg/>') })
  await expect(cover.getByRole('alert')).toContainText('Not a supported image')
  await choose.setInputFiles({ name: 'a.png', mimeType: 'image/png', buffer: Buffer.alloc(6 * 1024 * 1024) })
  await expect(cover.getByRole('alert')).toContainText('At most 5 MB')

  // Someone else changes the post while the form is open.
  await page.evaluate(async () => {
    const csrf = (await (await fetch('/admin/api/session')).json()).csrf_token
    const row = (await (await fetch('/admin/api/models/posts/records?q=refused')).json()).results[0]
    const url = `/admin/api/models/posts/records/${row.id}`
    const etag = (await fetch(url)).headers.get('etag')!
    await fetch(url, { method: 'PATCH', body: JSON.stringify({ content: 'theirs' }),
      headers: { 'Content-Type': 'application/json', 'If-Match': etag, 'X-CSRF-Token': csrf } })
  })
  await choose.setInputFiles(picture('late.png'))
  await expect(dialog.getByTestId('conflict-alert')).toBeVisible()
  await dialog.getByRole('button', { name: 'Continue with these values' }).click()
  await expect(dialog.getByLabel('Content')).toHaveValue('theirs')
  await dialog.getByTestId('file-cover').getByLabel('Choose cover').setInputFiles(picture('late.png'))
  await expect(dialog.getByRole('link', { name: 'late.png' })).toBeVisible()
})

test('the REST Swagger UI offers a file picker and uploads the file', async ({ page }) => {
  await login(page)
  await createPost(page, 'Post for Swagger upload', 'text', true)
  const { csrf, id, etag } = await page.evaluate(async () => {
    const csrf = (await (await fetch('/admin/api/session')).json()).csrf_token as string
    const id = (await (await fetch('/admin/api/models/posts/records?q=Swagger+upload')).json()).results[0].id as number
    return { csrf, id, etag: (await fetch(`/api/v1/posts/${id}`)).headers.get('etag')! }
  })
  await page.goto('/docs/')
  await page.getByRole('button', { name: 'Authorize' }).first().click()
  const auth = page.locator('.dialog-ux')
  const form = auth.locator('.auth-container', { hasText: 'csrfToken' }).last()
  await form.locator('input[type=text]').fill(csrf)
  await form.getByRole('button', { name: 'Apply credentials' }).click()
  await auth.getByRole('button', { name: 'Close' }).first().click()

  const upload = page.locator('#operations-posts-posts_cover_upload')
  await upload.locator('.opblock-summary').click()
  await upload.getByRole('button', { name: 'Try it out' }).click()
  await upload.locator('tr[data-param-name="id"] input').fill(String(id))
  await upload.locator('tr[data-param-name="If-Match"] input').fill(etag)
  await upload.locator('input[type=file]').setInputFiles(picture('from-swagger.png'))
  await upload.getByRole('button', { name: 'Execute' }).click()
  await expect(upload.locator('.live-responses-table tbody .response-col_status').first()).toHaveText('200')
  await expect(upload.locator('.live-responses-table')).toContainText('from-swagger.png')

  const file = await page.request.get(`/api/v1/posts/${id}/cover`)
  expect(file.headers()['content-type']).toBe('image/png')
  expect(Buffer.compare(await file.body(), PNG)).toBe(0)
})
