import { expect, test, type Page } from '@playwright/test'
import { createPost, login } from './helpers'

// Two independent browser sessions editing the same record.
async function secondSession(browser: import('@playwright/test').Browser): Promise<Page> {
  const ctx = await browser.newContext()
  const page = await ctx.newPage()
  await login(page)
  return page
}

test('a stale edit is rejected with a clear message, and "Load latest" recovers', async ({ page, browser }) => {
  await login(page)
  await createPost(page, 'Conflict base', 'original body')

  // Session A opens the editor (loads version 1) and leaves it open.
  const row = page.getByRole('row', { name: /Conflict base/ })
  await row.getByRole('button', { name: /^Edit Post/ }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByLabel('Title')).toHaveValue('Conflict base')

  // Session B changes the same record and saves.
  const other = await secondSession(browser)
  await other.getByRole('row', { name: /Conflict base/ }).getByRole('button', { name: /^Edit Post/ }).click()
  await other.getByRole('dialog').getByLabel('Title').fill('Changed by B')
  await other.getByRole('dialog').getByRole('button', { name: 'Save' }).click()
  await expect(other.getByRole('row', { name: /Changed by B/ })).toBeVisible()

  // A saves its own edit on top of version 1: refused, B's change survives.
  await dialog.getByLabel('Content').fill('A wrote this')
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog.getByTestId('conflict-alert')).toContainText('Someone else changed this post')
  await expect(dialog).toBeVisible()
  const check = await page.request.get('/admin/api/models/posts/records?q=Changed')
  expect((await check.json()).results[0].content).toBe('original body')

  // Load latest: the form now shows B's title; A can edit again and succeed.
  await dialog.getByRole('button', { name: 'Load latest version' }).click()
  await expect(dialog.getByLabel('Title')).toHaveValue('Changed by B')
  await expect(dialog.getByTestId('conflict-alert')).toHaveCount(0)
  await dialog.getByLabel('Content').fill('A wrote this, after merging')
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog).toBeHidden()
  const final = await page.request.get('/admin/api/models/posts/records?q=Changed')
  expect((await final.json()).results[0].content).toBe('A wrote this, after merging')
  await other.context().close()
})

test('deleting a record that changed since the dialog opened is refused', async ({ page, browser }) => {
  await login(page)
  await createPost(page, 'Delete conflict', 'x')
  const other = await secondSession(browser)

  await page.getByRole('row', { name: /Delete conflict/ }).getByRole('button', { name: /^Delete Post/ }).click()
  const confirm = page.getByRole('alertdialog')
  await expect(confirm).toContainText('Delete conflict')
  await expect(confirm.getByRole('button', { name: 'Delete' })).toBeEnabled()

  await other.getByRole('row', { name: /Delete conflict/ }).getByRole('button', { name: /^Edit Post/ }).click()
  await other.getByRole('dialog').getByLabel('Content').fill('touched by B')
  await other.getByRole('dialog').getByRole('button', { name: 'Save' }).click()
  await expect(other.getByRole('dialog')).toBeHidden()

  await confirm.getByRole('button', { name: 'Delete' }).click()
  await expect(confirm.getByTestId('conflict-alert')).toContainText('Nothing was deleted')
  // (The page behind a modal is aria-hidden, so verify through the API.)
  const still = await page.request.get('/admin/api/models/posts/records?q=Delete%20conflict')
  expect((await still.json()).total).toBe(1)

  // After reloading the latest version, the delete goes through.
  await confirm.getByRole('button', { name: 'Load latest version' }).click()
  await expect(confirm.getByTestId('conflict-alert')).toHaveCount(0)
  await confirm.getByRole('button', { name: 'Delete' }).click()
  await expect(page.getByRole('row', { name: /Delete conflict/ })).toHaveCount(0)
  await other.context().close()
})
