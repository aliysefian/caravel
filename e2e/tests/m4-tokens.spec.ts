import { expect, test } from '@playwright/test'
import { login, VIEWER } from './helpers'

// The blog's function-based view requires an authenticated caller, so it is the
// cleanest proof that a bearer token authenticates as its owner end to end.
const SUMMARY = '/api/v1/blog/summary'

test('superuser issues a token whose secret is shown once, it authenticates REST as its owner, and revocation stops it', async ({
  page,
  request,
}) => {
  await login(page)
  await page.getByRole('navigation', { name: 'Models' }).last().getByRole('button', { name: 'API tokens' }).click()
  await expect(page.getByRole('heading', { name: 'API tokens' })).toBeVisible()

  // Server-side validation is the authority, and the UI surfaces the server's refusal:
  // an unknown owner is rejected even though every field passes client-side checks.
  await page.getByRole('button', { name: 'New token' }).click()
  const create = page.getByRole('dialog', { name: 'New token' })
  await create.getByLabel('Username').fill('no-such-user')
  await create.getByLabel('Name', { exact: true }).fill('m4-e2e-token')
  await create.getByRole('button', { name: 'Create token' }).click()
  await expect(create.getByRole('alert')).toContainText('Unknown user.')

  await create.getByLabel('Username').fill(VIEWER)
  await create.getByRole('button', { name: 'Create token' }).click()

  // The secret exists exactly once, in this response: shown in the dialog, and gone
  // for good once it is dismissed (the row and every later fetch carry no secret).
  const secret = (await page.getByTestId('token-secret').textContent())?.trim()
  expect(secret).toMatch(/^cv_/)
  await page.getByRole('button', { name: 'Done' }).click()
  await expect(page.getByTestId('token-secret')).toHaveCount(0)

  const row = page.getByRole('row', { name: /m4-e2e-token/ })
  await expect(row).toBeVisible()
  await expect(row).toContainText(VIEWER)
  await expect(row).toContainText('Active')
  await expect(page.locator('body')).not.toContainText(secret!)

  // The token acts as its owner: the summary view refuses anonymous callers and
  // accepts the bearer token, whose owner may authenticate.
  expect((await request.get(SUMMARY)).status()).toBe(401)
  const authed = { Authorization: `Bearer ${secret}` }
  expect((await request.get(SUMMARY, { headers: authed })).status()).toBe(200)

  // Revocation is effective on the very next request.
  await row.getByRole('button', { name: /Revoke token/ }).click()
  await page.getByRole('alertdialog').getByRole('button', { name: 'Revoke' }).click()
  await expect(row).toContainText('Revoked')
  await expect(row.getByRole('button', { name: /Revoke token/ })).toBeDisabled()
  expect((await request.get(SUMMARY, { headers: authed })).status()).toBe(401)
})

test('non-superusers see no API tokens page and the API refuses them', async ({ page }) => {
  await login(page, VIEWER)
  await expect(page.getByRole('button', { name: 'API tokens' })).toHaveCount(0)
  expect((await page.request.get('/admin/api/tokens')).status()).toBe(403)
  await page.goto('/admin/#/_/tokens')
  await expect(page.getByRole('heading', { name: 'API tokens' })).toHaveCount(0)
})