import { expect, test, type Page } from '@playwright/test'
import { createPost, login } from './helpers'

// The public pages (`caravel-web`): real browser headers (Origin, Sec-Fetch-Site), cookies, CSP and form encoding.

test.describe.configure({ mode: 'serial' })

const TITLE = 'Public <i>page</i> post'
let postUrl = ''

/** Everything the browser blocked or failed to run. */
function problems(page: Page): string[] {
  const seen: string[] = []
  page.on('console', (m) => {
    // The form is shown again with a 422, which Chromium reports as a failed resource.
    if (m.type() === 'error' && !m.text().includes('422')) seen.push(m.text())
  })
  page.on('pageerror', (e) => seen.push(String(e)))
  return seen
}

test.beforeAll(async ({ browser }) => {
  const page = await browser.newPage()
  await login(page)
  await createPost(page, TITLE, 'Line one\nLine two', true)
  await page.goto('/')
  await page.getByRole('link', { name: TITLE }).click()
  await expect(page).toHaveURL(/\/posts\/\d+$/)
  postUrl = new URL(page.url()).pathname
  await page.close()
})

// All files share one server and database. Deleting the post deletes its comments.
test.afterAll(async ({ browser }) => {
  if (!postUrl) return
  const page = await browser.newPage()
  await login(page)
  const { csrf_token } = await (await page.request.get('/admin/api/session')).json()
  const record = `/admin/api/models/posts/records/${postUrl.split('/').pop()}`
  const etag = (await page.request.get(record)).headers()['etag']
  const res = await page.request.delete(record, { headers: { 'X-CSRF-Token': csrf_token, 'If-Match': etag } })
  expect(res.status()).toBe(204)
  await page.close()
})

test('a visitor reads a post and comments, with mistakes explained', async ({ page }) => {
  const blocked = problems(page)
  await page.goto('/')
  await page.getByRole('link', { name: TITLE }).click()
  await expect(page.getByRole('heading', { name: TITLE, level: 1 })).toBeVisible()
  await expect(page.getByText('No comments yet.')).toBeVisible()
  // The stylesheet passed the CSP.
  expect(await page.locator('article .text').evaluate((el) => getComputedStyle(el).whiteSpace)).toContain('pre')

  // Blank to the server, though not to the browser's own `required` check.
  await page.getByLabel('Name').fill('  ')
  await page.getByRole('textbox', { name: 'Comment' }).fill('<b>First</b>\nsecond line')
  await page.getByRole('button', { name: 'Send comment' }).click()
  const name = page.getByLabel('Name')
  await expect(name).toHaveAttribute('aria-invalid', 'true')
  await expect(name).toHaveAccessibleDescription('This field may not be blank.')
  await expect(page.getByRole('alert')).toContainText('Your comment was not saved.')
  await expect(page.getByRole('textbox', { name: 'Comment' })).toHaveValue('<b>First</b>\nsecond line')

  await name.fill('Visitor')
  await page.getByRole('button', { name: 'Send comment' }).click()
  await expect(page).toHaveURL(new RegExp(`${postUrl}#comments$`))
  const comment = page.getByRole('region', { name: 'Comments' }).getByRole('listitem')
  await expect(comment).toHaveCount(1)
  await expect(comment).toContainText('Visitor')
  await expect(comment).toContainText('<b>First</b>')
  // Post, redirect, get: reloading does not send the form again.
  await page.reload()
  await expect(comment).toHaveCount(1)
  expect(blocked).toEqual([])
})

test('static files are kept by their hash, and an SVG is an image but not a page', async ({ page }) => {
  const blocked = problems(page)
  await page.goto('/')
  const css = await page.locator('link[rel=stylesheet]').getAttribute('href')
  expect(css).toMatch(/^\/static\/blog\.[0-9a-f]{12}\.css$/)
  const response = await page.request.get(css!)
  expect(response.headers()['cache-control']).toBe('public, max-age=31536000, immutable')

  const icon = await page.locator('link[rel=icon]').getAttribute('href')
  const width = await page.evaluate(async (src) => {
    const image = new Image()
    image.src = src
    await image.decode()
    return image.naturalWidth
  }, icon!)
  expect(width).toBeGreaterThan(0)
  expect(blocked).toEqual([])
  // Opened by itself it is downloaded, so a script in it would have nowhere to run.
  const [download] = await Promise.all([
    page.waitForEvent('download'),
    page.goto(icon!).catch((e: Error) => expect(e.message).toContain('Download is starting')),
  ])
  expect(download.suggestedFilename()).toMatch(/^icon\.[0-9a-f]{12}\.svg$/)
})

test('a signed-in visitor comments under the username with the CSRF token of the page', async ({ page }) => {
  await login(page)
  await page.goto(postUrl)
  await expect(page.getByText('You comment as e2e-admin.')).toBeVisible()
  await expect(page.getByLabel('Name')).toHaveCount(0)
  await page.getByRole('textbox', { name: 'Comment' }).fill('From the admin')
  await page.getByRole('button', { name: 'Send comment' }).click()
  await expect(page.getByRole('listitem').filter({ hasText: 'From the admin' })).toContainText('e2e-admin (signed in)')

  // Without the hidden field the server refuses.
  await page.locator('main input[name=csrf_token]').evaluate((el) => el.remove())
  await page.getByRole('textbox', { name: 'Comment' }).fill('Forged')
  await page.getByRole('button', { name: 'Send comment' }).click()
  await expect(page.getByRole('heading', { name: 'Forbidden' })).toBeVisible()
  await page.goto(postUrl)
  await expect(page.getByText('Forged')).toHaveCount(0)
})

test('another site cannot post the form', async ({ page }) => {
  // `localhost` is another origin than the `127.0.0.1` the server is reached at.
  const evil = 'http://localhost:9/evil'
  await page.route(evil, (route) =>
    route.fulfill({
      contentType: 'text/html',
      body: `<form method="post" action="${new URL(postUrl, test.info().project.use.baseURL).href}/comments">
        <input name="author" value="evil"><input name="body" value="Cross-site"><button>Go</button></form>`,
    }),
  )
  await page.goto(evil)
  await page.getByRole('button', { name: 'Go' }).click()
  await expect(page.getByRole('heading', { name: 'Forbidden' })).toBeVisible()
  await page.goto(postUrl)
  await expect(page.getByText('Cross-site')).toHaveCount(0)
})
