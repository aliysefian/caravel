import { expect, test, type Page } from '@playwright/test'
import { createPost, login } from './helpers'

const rows = (page: Page) => page.getByRole('table').getByRole('row')

test('the audit log can be filtered by actor, model, event and time', async ({ page }) => {
  await login(page)
  await createPost(page, 'Audit filter target', 'x')
  await page.getByRole('navigation', { name: 'Models' }).getByRole('button', { name: 'Audit log' }).click()
  const filters = page.getByRole('search', { name: 'Audit log filters' })
  const clear = filters.getByRole('button', { name: 'Clear all' })
  await expect(clear).toBeDisabled()
  await expect(filters).toContainText('Times are in your time zone')

  // Event and model combine; the newest entry is the post just created.
  await filters.getByLabel('Event').fill('create')
  await filters.getByLabel('Model').fill('posts')
  await expect(page.getByRole('cell', { name: 'update', exact: true })).toHaveCount(0)
  await expect(rows(page).nth(1)).toContainText('create')
  await rows(page).nth(1).getByText('Show').click()
  await expect(rows(page).nth(1)).toContainText('Audit filter target')

  // Exact actor: the accounts were created by the command line.
  await clear.click()
  await expect(filters.getByLabel('Event')).toHaveValue('')
  await filters.getByLabel('Who').fill('cli')
  await expect(page.getByRole('cell', { name: 'e2e-admin', exact: true })).toHaveCount(0)
  await expect(page.getByRole('cell', { name: 'superuser_created' })).toBeVisible()
  await filters.getByLabel('Who').fill('cl')
  await expect(page.getByText('No entries match these filters.')).toBeVisible()

  // The chosen minutes are included on both ends: from this minute to this minute still shows the new post.
  await clear.click()
  const local = (offset: number) => page.evaluate((minutes) => {
    const at = new Date(Date.now() + minutes * 60_000)
    return new Date(at.getTime() - at.getTimezoneOffset() * 60_000).toISOString().slice(0, 16)
  }, offset)
  await filters.getByLabel('Event').fill('create')
  await filters.getByLabel('From', { exact: true }).fill(await local(-1))
  await filters.getByLabel('To', { exact: true }).fill(await local(0))
  await expect(rows(page).nth(1)).toContainText('create')
  await filters.getByLabel('From', { exact: true }).fill(await local(5))
  await filters.getByLabel('To', { exact: true }).fill(await local(10))
  await expect(page.getByText('No entries match these filters.')).toBeVisible()
  // The server's refusal is shown, not swallowed.
  await filters.getByLabel('To', { exact: true }).fill(await local(1))
  await expect(page.getByRole('alert')).toContainText('from must not be later than to')
  await clear.click()
  await expect(page.getByRole('alert')).toHaveCount(0)
  await expect(rows(page).nth(1)).toBeVisible()
})
