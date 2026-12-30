// Captures the tutorial's screenshots from the *real* Newsroom application that the tutorial builds.
// usage (from e2e/):  BEFORE=<binary after Part 6> AFTER=<binary after Part 7> node tools/tutorial-screenshots.mjs ../docs-site/src/assets/tutorial
import { chromium } from '@playwright/test'
import { spawn, execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

const out = resolve(process.argv[2] ?? '../docs-site/src/assets/tutorial')
const port = 18951
const base = `http://127.0.0.1:${port}`
const password = 'screenshot password 123'
const work = mkdtempSync(join(tmpdir(), 'caravel-tutorial-'))
const env = { ...process.env, DATABASE_URL: `sqlite://${work}/s.sqlite3?mode=rwc` }
const run = (bin, args, input = '') => execFileSync(resolve(bin), args, { env, cwd: work, input, stdio: ['pipe', 'ignore', 'inherit'] })
const browser = await chromium.launch()

async function serve(bin, use) {
  const server = spawn(resolve(bin), ['runserver', '--addr', `127.0.0.1:${port}`], { env, cwd: work, stdio: 'ignore' })
  try {
    for (let i = 0; i < 50; i++) {
      if (await fetch(`${base}/admin/`).then((r) => r.ok, () => false)) break
      await new Promise((r) => setTimeout(r, 200))
    }
    await use()
  } finally {
    const gone = new Promise((r) => server.once('exit', r))
    server.kill()
    await gone
  }
}
async function signIn(username) {
  const context = await browser.newContext({ viewport: { width: 1200, height: 720 }, deviceScaleFactor: 2 })
  const page = await context.newPage()
  await page.goto(`${base}/admin/`)
  await page.getByLabel('Username').fill(username)
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await page.getByTestId('current-user').waitFor()
  return page
}
const open = (page, name) => page.getByRole('navigation', { name: 'Models' }).getByRole('button', { name, exact: true }).click()
const edit = (page, title) => page.getByRole('row', { name: title }).getByRole('button', { name: /^Edit/ }).click()
async function shot(page, name) {
  await page.mouse.move(700, 715) // away from buttons and rows
  await page.waitForTimeout(400) // dialogs fade in
  await page.screenshot({ path: join(out, `${name}.png`) })
}

try {
  run(process.env.BEFORE, ['migrate'])
  run(process.env.BEFORE, ['createsuperuser', '--username', 'admin'], password + '\n')
  await serve(process.env.BEFORE, async () => {
    const page = await signIn('admin')
    const { csrf_token } = await (await page.request.get(`${base}/admin/api/session`)).json()
    const create = (slug, data) =>
      page.request.post(`${base}/admin/api/models/${slug}/records`, { data, headers: { 'X-CSRF-Token': csrf_token } })
    await create('topics', { name: 'Rust', description: 'Language, tooling and ecosystem.' })
    await create('topics', { name: 'Databases', description: 'Schemas, migrations and queries.' })

    await open(page, 'Articles')
    await page.getByRole('button', { name: /^New article/i }).click()
    const dialog = page.getByRole('dialog')
    await dialog.getByLabel('Title').fill('A topic that is not there')
    await dialog.getByLabel('Body').fill('The database refuses this one.')
    await dialog.getByLabel('Topic ID').fill('99')
    await dialog.getByRole('button', { name: 'Save' }).click()
    await dialog.getByText('A related record does not exist.').waitFor()
    await shot(page, 'article-bad-topic')
    await dialog.getByRole('button', { name: 'Cancel' }).click()
    const discard = page.getByRole('button', { name: /discard/i })
    if (await discard.isVisible().catch(() => false)) await discard.click()

    for (const [title, topic_id, published] of [
      ['Why we chose Rust', 1, true], ['Migrations you can read', 2, true], ['What the server validates', 1, true],
      ['Draft: caching strategies', 2, false], ['Permissions without surprises', 1, true], ['Draft: release checklist', 1, false],
    ]) await create('articles', { title, topic_id, published, body: `Body of “${title}”.` })
    await page.reload()
    await open(page, 'Articles')
    await page.getByRole('row', { name: /Why we chose Rust/ }).waitFor()
    await shot(page, 'articles-list')

    const other = await signIn('admin')
    await open(other, 'Articles')
    await edit(page, /Migrations you can read/)
    await dialog.getByLabel('Title').waitFor()
    await edit(other, /Migrations you can read/)
    await other.getByRole('dialog').getByLabel('Title').fill('Migrations you can read and review')
    await other.getByRole('dialog').getByRole('button', { name: 'Save' }).click()
    await other.getByRole('dialog').waitFor({ state: 'hidden' })
    await dialog.getByLabel('Body').fill('A better body, written in window A.')
    await dialog.getByRole('button', { name: 'Save' }).click()
    await dialog.getByTestId('conflict-alert').waitFor()
    await shot(page, 'article-conflict')

    run(process.env.BEFORE, ['createuser', '--username', 'reader', '--staff'], password + '\n')
    run(process.env.BEFORE, ['grant', '--username', 'reader', '--model', 'articles', '--actions', 'view'])
    const reader = await signIn('reader')
    await reader.getByRole('row', { name: /Why we chose Rust/ }).waitFor()
    await shot(reader, 'reader-view')

    await open(other, 'Audit log')
    await other.getByRole('search', { name: 'Audit log filters' }).getByLabel('Model').fill('articles')
    await other.getByRole('cell', { name: 'update', exact: true }).waitFor()
    await shot(other, 'audit-log')

    await other.getByRole('button', { name: 'Two-factor login' }).click()
    const factor = other.getByRole('dialog', { name: 'Two-factor login' })
    await factor.getByLabel('Current password').fill(password)
    await factor.getByRole('button', { name: 'Set up' }).click()
    await factor.getByRole('img', { name: /QR code/ }).waitFor()
    await shot(other, 'two-factor')
  })

  // Part 7. The cover is drawn here, so there is no picture with a licence to keep track of.
  const canvas = await browser.newPage({ viewport: { width: 960, height: 320 } })
  await canvas.setContent(`<body style="margin:0;height:100vh;background:linear-gradient(160deg,#1c3557,#c2683c 70%,#f0b35f)">
    <svg viewBox="0 0 960 320"><circle cx="720" cy="190" r="52" fill="#ffe2a8"/><path d="M0 260q240-120 480-20t480-30v110H0z" fill="#6d3a26"/>
    <path d="M0 290q300-80 560-10t400-30v70H0z" fill="#3b2019"/></svg>`)
  const picture = { name: 'Desert at Dusk.png', mimeType: 'image/png', buffer: await canvas.screenshot() }
  run(process.env.AFTER, ['migrate'])
  await serve(process.env.AFTER, async () => {
    const page = await signIn('admin')
    await open(page, 'Articles')
    await edit(page, /Permissions without surprises/)
    const dialog = page.getByRole('dialog')
    await dialog.getByLabel('Choose cover').setInputFiles(picture)
    await dialog.getByRole('link', { name: 'desert-at-dusk.png' }).waitFor()
    await dialog.getByTestId('file-cover').scrollIntoViewIfNeeded()
    await shot(page, 'article-cover')
    const visitor = await (await browser.newContext({ viewport: { width: 1200, height: 720 }, deviceScaleFactor: 2 })).newPage()
    await visitor.goto(`${base}/`)
    await visitor.locator('article img').evaluate((image) => image.decode())
    await shot(visitor, 'public-page')
  })
  console.log('screenshots written to', out)
} finally {
  await browser.close()
  rmSync(work, { recursive: true, force: true })
}
