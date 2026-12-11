import { expect, test } from '@playwright/test'
import { login, VIEWER } from './helpers'

test('a view-only user sees the data but no write controls and no audit log', async ({ page }) => {
  await login(page, VIEWER)
  await expect(page.getByRole('heading', { name: 'Posts', level: 2 })).toBeVisible()
  await expect(page.getByRole('row').nth(1)).toBeVisible()

  await expect(page.getByRole('button', { name: /^New post/i })).toHaveCount(0)
  await expect(page.getByRole('button', { name: /^Edit Post/ })).toHaveCount(0)
  await expect(page.getByRole('button', { name: /^Delete Post/ })).toHaveCount(0)
  await expect(page.getByRole('columnheader', { name: 'Actions' })).toBeVisible()
  await expect(page.getByRole('button', { name: /^View Post/ }).first()).toBeVisible()
  await expect(page.getByRole('button', { name: 'Audit log' })).toHaveCount(0)

  // Hiding buttons is cosmetic: the server refuses regardless.
  const csrf = (await (await page.request.get('/admin/api/session')).json()).csrf_token
  const create = await page.request.post('/admin/api/models/posts/records', {
    data: { title: 'sneaky', content: 'x', published: true },
    headers: { 'X-CSRF-Token': csrf },
  })
  expect(create.status()).toBe(403)
  expect((await page.request.get('/admin/api/audit')).status()).toBe(403)

  // Direct navigation to the audit route shows a model, not the log.
  await page.goto('/admin/#/_/audit')
  await expect(page.getByRole('heading', { name: 'Audit log' })).toHaveCount(0)
})

test('a superuser sees the audit log with the activity so far', async ({ page }) => {
  await login(page)
  await page.getByRole('navigation', { name: 'Models' }).getByRole('button', { name: 'Audit log' }).click()
  await expect(page.getByRole('heading', { name: 'Audit log', level: 2 })).toBeVisible()
  await expect(page.getByRole('cell', { name: 'e2e-admin' }).first()).toBeVisible()
  await expect(page.getByRole('cell', { name: 'update', exact: true }).first()).toBeVisible()
  await expect(page.getByRole('cell', { name: 'create', exact: true }).first()).toBeVisible()
  // Oldest events (account setup via the CLI) are on the last page.
  const next = page.getByRole('button', { name: 'Next' })
  while (await next.isEnabled()) await next.click()
  await expect(page.getByRole('cell', { name: 'user_created' }).first()).toBeVisible()
  await expect(page.getByRole('cell', { name: 'permission_granted' }).first()).toBeVisible()
  await expect(page.getByRole('cell', { name: 'cli', exact: true }).first()).toBeVisible()
  await page.getByText('Show').first().click()
  await expect(page.locator('pre').first()).toBeVisible()
})
