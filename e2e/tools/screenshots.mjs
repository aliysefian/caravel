// Captures the screenshots used on the landing page from a *real* running server.
// usage (from e2e/):  BLOG_BIN=../target/release/blog node tools/screenshots.mjs ../docs-site/src/assets
import { chromium } from '@playwright/test'
import { spawn, execFileSync } from 'node:child_process'
import { mkdtempSync, mkdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const bin = process.env.BLOG_BIN ?? '../target/release/blog'
const out = process.argv[2] ?? '../docs-site/src/assets'
const port = 18950
const password = 'screenshot password 123'
const work = mkdtempSync(join(tmpdir(), 'caravel-shots-'))
const env = { ...process.env, DATABASE_URL: `sqlite://${work}/s.sqlite3?mode=rwc` }
mkdirSync(out, { recursive: true })

execFileSync(bin, ['migrate'], { env, stdio: 'ignore' })
execFileSync(bin, ['createsuperuser', '--username', 'ada'], { env, input: password + '\n', stdio: ['pipe', 'ignore', 'ignore'] })
const server = spawn(bin, ['runserver', '--addr', `127.0.0.1:${port}`], { env, stdio: 'ignore' })
try {
  const base = `http://127.0.0.1:${port}`
  for (let i = 0; i < 50; i++) {
    try { if ((await fetch(`${base}/admin/`)).ok) break } catch { /* not up yet */ }
    await new Promise((r) => setTimeout(r, 200))
  }
  const browser = await chromium.launch()
  const ctx = await browser.newContext({ viewport: { width: 1360, height: 860 }, deviceScaleFactor: 2 })
  const page = await ctx.newPage()
  await page.goto(`${base}/admin/`)
  await page.getByLabel('Username').fill('ada')
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await page.getByTestId('current-user').waitFor()

  const csrf = (await (await page.request.get(`${base}/admin/api/session`)).json()).csrf_token
  const posts = [
    ['Hello, Caravel', true], ['Declaring a model once', true], ['Why the server is the judge', true],
    ['Optimistic concurrency, explained', false], ['Permissions without surprises', true],
    ['Shipping one binary', false], ['A note on migrations', true],
  ]
  for (const [title, published] of posts) {
    await page.request.post(`${base}/admin/api/models/posts/records`, {
      data: { title, content: `Draft text for “${title}”.`, published },
      headers: { 'X-CSRF-Token': csrf },
    })
  }
  await page.reload()
  await page.getByRole('row', { name: /Hello, Caravel/ }).waitFor()
  await page.screenshot({ path: join(out, 'admin-list.png') })

  await page.getByRole('button', { name: /^New post/i }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Content').fill('The title is empty, so the server refuses it.')
  await dialog.getByRole('button', { name: 'Save' }).click()
  await dialog.getByText('may not be blank').waitFor()
  await page.screenshot({ path: join(out, 'admin-validation.png') })
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  await page.getByRole('button', { name: /discard/i }).click() // the form asks before it drops what was typed

  // A genuine conflict: a second session edits the same record first.
  const other = await (await browser.newContext()).newPage()
  await other.goto(`${base}/admin/`)
  await other.getByLabel('Username').fill('ada')
  await other.getByLabel('Password').fill(password)
  await other.getByRole('button', { name: 'Sign in' }).click()
  await page.getByRole('row', { name: /Shipping one binary/ }).getByRole('button', { name: /^Edit Post/ }).click()
  await page.getByRole('dialog').getByLabel('Title').waitFor()
  await other.getByRole('row', { name: /Shipping one binary/ }).getByRole('button', { name: /^Edit Post/ }).click()
  await other.getByRole('dialog').getByLabel('Title').fill('Shipping one binary (edited elsewhere)')
  await other.getByRole('dialog').getByRole('button', { name: 'Save' }).click()
  await other.getByRole('dialog').waitFor({ state: 'hidden' })
  await page.getByRole('dialog').getByLabel('Content').fill('My edit, made on stale data.')
  await page.getByRole('dialog').getByRole('button', { name: 'Save' }).click()
  await page.getByTestId('conflict-alert').waitFor()
  await page.screenshot({ path: join(out, 'admin-conflict.png') })
  await browser.close()
  console.log('screenshots written to', out)
} finally {
  server.kill()
}
