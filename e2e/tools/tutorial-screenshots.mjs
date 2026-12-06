// Screenshots for the tutorial, taken from the tutorial's own app (Topics + Articles).
// usage (from e2e/):  BIN=/path/to/mysite node tools/tutorial-screenshots.mjs ../docs-site/src/assets/tutorial
import { chromium } from '@playwright/test'
import { spawn, execFileSync } from 'node:child_process'
import { mkdtempSync, mkdirSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const bin = process.env.BIN
if (!bin) throw new Error('set BIN to the compiled tutorial project binary')
const out = process.argv[2] ?? '../docs-site/src/assets/tutorial'
const port = 18960
const pw = { admin: 'a long tutorial password', reader: 'reader password 123', editor: 'editor password 123' }
const work = mkdtempSync(join(tmpdir(), 'caravel-tut-'))
const env = { ...process.env, DATABASE_URL: `sqlite://${work}/t.sqlite3?mode=rwc` }
mkdirSync(out, { recursive: true })
const run = (args, input) => execFileSync(bin, args, { env, input, stdio: ['pipe', 'ignore', 'ignore'] })

run(['migrate'])
run(['createsuperuser', '--username', 'admin'], pw.admin + '\n')
run(['createuser', '--username', 'reader'], pw.reader + '\n')
run(['grant', '--username', 'reader', '--model', 'articles', '--actions', 'view'])
const server = spawn(bin, ['runserver', '--addr', `127.0.0.1:${port}`], { env, stdio: 'ignore' })
const base = `http://127.0.0.1:${port}`
try {
  for (let i = 0; i < 50; i++) {
    try { if ((await fetch(`${base}/admin/`)).ok) break } catch { /* starting */ }
    await new Promise((r) => setTimeout(r, 200))
  }
  const browser = await chromium.launch()
  const newPage = async (user) => {
    const page = await (await browser.newContext({ viewport: { width: 1200, height: 720 }, deviceScaleFactor: 2 })).newPage()
    await page.goto(`${base}/admin/`)
    await page.getByLabel('Username').fill(user)
    await page.getByLabel('Password').fill(pw[user])
    await page.getByRole('button', { name: 'Sign in' }).click()
    await page.getByTestId('current-user').waitFor()
    return page
  }
  const page = await newPage('admin')
  const csrf = (await (await page.request.get(`${base}/admin/api/session`)).json()).csrf_token
  const post = (slug, data) => page.request.post(`${base}/admin/api/models/${slug}/records`, { data, headers: { 'X-CSRF-Token': csrf } })
  await post('topics', { name: 'Rust', description: 'Language, tooling and ecosystem.' })
  await post('topics', { name: 'Databases', description: 'Schemas, migrations and queries.' })
  const articles = [
    ['Why we chose Rust', 1, true], ['Migrations you can read', 2, true], ['What the server validates', 1, true],
    ['Draft: caching strategies', 2, false], ['Permissions without surprises', 1, true], ['Draft: release checklist', 1, false],
  ]
  for (const [title, topic_id, published] of articles)
    await post('articles', { title, body: `Body of “${title}”.`, topic_id, published })

  await page.getByRole('navigation', { name: 'Models' }).getByRole('button', { name: 'Articles' }).click()
  await page.getByRole('row', { name: /Why we chose Rust/ }).waitFor()
  await page.screenshot({ path: join(out, 'articles-list.png') })

  // Database-level rule surfaced as a readable message: an article pointing at a topic that does not exist.
  await page.getByRole('button', { name: /^New article/i }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Title').fill('Orphan article')
  await dialog.getByLabel('Body').fill('This points at a topic that does not exist.')
  await dialog.getByLabel('Topic ID').fill('99')
  await dialog.getByRole('button', { name: 'Save' }).click()
  await dialog.getByText('A related record does not exist.').waitFor()
  await page.screenshot({ path: join(out, 'article-bad-topic.png') })
  await dialog.getByRole('button', { name: 'Cancel' }).click()

  // A genuine edit conflict between two sessions.
  const other = await newPage('admin')
  await other.getByRole('navigation', { name: 'Models' }).getByRole('button', { name: 'Articles' }).click()
  await page.getByRole('row', { name: /Migrations you can read/ }).getByRole('button', { name: /^Edit Article/ }).click()
  await page.getByRole('dialog').getByLabel('Title').waitFor()
  await other.getByRole('row', { name: /Migrations you can read/ }).getByRole('button', { name: /^Edit Article/ }).click()
  await other.getByRole('dialog').getByLabel('Title').fill('Migrations you can read and review')
  await other.getByRole('dialog').getByRole('button', { name: 'Save' }).click()
  await other.getByRole('dialog').waitFor({ state: 'hidden' })
  await page.getByRole('dialog').getByLabel('Body').fill('My edit, based on the version I opened earlier.')
  await page.getByRole('dialog').getByRole('button', { name: 'Save' }).click()
  await page.getByTestId('conflict-alert').waitFor()
  await page.screenshot({ path: join(out, 'article-conflict.png') })
  await page.getByRole('dialog').getByRole('button', { name: 'Cancel' }).click()

  await page.getByRole('navigation', { name: 'Models' }).getByRole('button', { name: 'Audit log' }).click()
  await page.getByRole('heading', { name: 'Audit log', level: 2 }).waitFor()
  await page.getByRole('cell', { name: 'update', exact: true }).first().waitFor()
  await page.screenshot({ path: join(out, 'audit-log.png') })

  const reader = await newPage('reader')
  await reader.getByRole('row', { name: /Why we chose Rust/ }).waitFor()
  await reader.screenshot({ path: join(out, 'reader-view.png') })
  await browser.close()
  console.log('screenshots written to', out)
} finally {
  server.kill()
}
