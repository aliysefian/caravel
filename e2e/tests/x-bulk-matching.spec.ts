import { expect, test, type Page } from '@playwright/test'
import { login } from './helpers'

const POSTS = '/admin/api/models/posts/records'

async function csrf(page: Page) {
  return { 'X-CSRF-Token': (await (await page.request.get('/admin/api/session')).json()).csrf_token }
}

async function seed(page: Page, prefix: string, count: number) {
  const headers = await csrf(page)
  for (let i = 0; i < count; i++) {
    const res = await page.request.post(POSTS, { headers, data: { title: `${prefix} ${i}`, content: 'c', published: false } })
    expect(res.status()).toBe(201)
  }
}

const total = async (page: Page, query: string) => (await (await page.request.get(`${POSTS}?${query}`)).json()).total

async function selectAllMatching(page: Page, search: string, count: number) {
  await page.getByLabel('Search').fill(search)
  await expect(page.getByText(`of ${count}`, { exact: false }).first()).toBeVisible()
  await page.getByRole('checkbox', { name: 'Select all records on this page' }).check()
  await page.getByRole('button', { name: `Select all ${count} matching` }).click()
}

test('select all matching updates and deletes across pages, and only what was confirmed', async ({ page }) => {
  await login(page)
  await seed(page, 'Matchable', 30)
  await seed(page, 'Bystander', 1)
  await page.reload()
  await selectAllMatching(page, 'Matchable', 30)
  const toolbar = page.getByRole('toolbar', { name: 'Selected records' })
  await expect(toolbar).toContainText('All 30 matching selected')

  // The selection spans pages and belongs to its search: another search ends it.
  await page.getByRole('button', { name: 'Next' }).click()
  await expect(page.getByText('Showing 26–30 of 30')).toBeVisible()
  await expect(page.getByRole('checkbox', { name: /^Select Post/ }).first()).toBeChecked()
  await page.getByLabel('Search').fill('Bystander')
  await expect(page.getByText('Showing 1–1 of 1')).toBeVisible()
  await expect(toolbar).toHaveCount(0)

  await selectAllMatching(page, 'Matchable', 30)
  await page.getByRole('button', { name: 'Update selected' }).click()
  const update = page.getByRole('dialog', { name: 'Update 30 matching posts?' })
  await update.getByLabel('Field').selectOption('published')
  await update.getByLabel('New value').selectOption('true')
  await update.getByRole('button', { name: 'Update 30' }).click()
  await expect(update).toBeHidden()
  expect(await total(page, 'q=Matchable&filter.published=true')).toBe(30)
  expect(await total(page, 'q=Bystander&filter.published=true')).toBe(0)

  // One more match appears after the dialog counted: nothing is deleted until the new number is confirmed.
  await selectAllMatching(page, 'Matchable', 30)
  await page.getByRole('button', { name: 'Delete selected' }).click()
  await expect(page.getByRole('alertdialog', { name: 'Delete 30 matching posts?' })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Delete 30' })).toBeEnabled()
  await seed(page, 'Matchable late', 1)
  await page.getByRole('button', { name: 'Delete 30' }).click()
  const confirm = page.getByRole('alertdialog')
  await expect(confirm.getByTestId('conflict-alert')).toContainText('Nothing was deleted')
  await expect(confirm.getByRole('button', { name: 'Delete 30' })).toBeDisabled()
  expect(await total(page, 'q=Matchable')).toBe(31)
  await confirm.getByRole('button', { name: 'Count again' }).click()
  await expect(page.getByRole('alertdialog', { name: 'Delete 31 matching posts?' })).toBeVisible()
  await confirm.getByRole('button', { name: 'Delete 31' }).click()
  await expect(confirm).toBeHidden()
  expect(await total(page, 'q=Matchable')).toBe(0)
  expect(await total(page, 'q=Bystander')).toBe(1)
})

test('more matches than the bound are refused with the reason', async ({ page }) => {
  await login(page)
  await seed(page, 'Toomany', 101)
  await page.reload()
  await selectAllMatching(page, 'Toomany', 101)
  await expect(page.getByRole('alert')).toContainText('More than 100 records match')
  await expect(page.getByRole('toolbar', { name: 'Selected records' })).toContainText('25 selected')

  // One fewer, and the same selection is allowed. Clearing it leaves nothing selected.
  const first = (await (await page.request.get(`${POSTS}?q=Toomany&per_page=1`)).json()).results[0].id
  const headers = await csrf(page)
  const { etag } = (await page.request.get(`${POSTS}/${first}`)).headers()
  expect((await page.request.delete(`${POSTS}/${first}`, { headers: { ...headers, 'If-Match': etag } })).status()).toBe(204)
  await page.reload()
  await selectAllMatching(page, 'Toomany', 100)
  await expect(page.getByText('All 100 matching selected')).toBeVisible()
  await page.getByRole('button', { name: 'Clear selection' }).click()
  await expect(page.getByRole('toolbar', { name: 'Selected records' })).toHaveCount(0)

  await selectAllMatching(page, 'Toomany', 100)
  await page.getByRole('button', { name: 'Delete selected' }).click()
  await page.getByRole('button', { name: 'Delete 100' }).click()
  await expect(page.getByRole('alertdialog')).toBeHidden()
  expect(await total(page, 'q=Toomany')).toBe(0)
})
