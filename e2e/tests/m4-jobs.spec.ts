import { expect, test } from '@playwright/test'
import { login, VIEWER } from './helpers'

// With E2E_REDIS_URL the server runs beside a real worker and the dashboard is live; without it the page says so.
const withRedis = Boolean(process.env.E2E_REDIS_URL)

test('superuser sees the jobs dashboard (or why it is off)', async ({ page }) => {
  await login(page)
  await page.getByRole('navigation', { name: 'Models' }).last().getByRole('button', { name: 'Jobs' }).click()
  await expect(page.getByRole('heading', { name: 'Jobs', exact: true })).toBeVisible()
  if (!withRedis) {
    await expect(page.getByText('The jobs dashboard is not enabled')).toBeVisible()
    return
  }
  const queues = page.getByRole('table', { name: 'Queues' })
  await expect(queues.getByRole('row', { name: /PostDigest/ })).toBeVisible({ timeout: 30_000 })
  const schedules = page.getByRole('table', { name: 'Schedules' })
  await expect(schedules.getByRole('row', { name: /post-digest/ })).toContainText('0 3 * * *')
  await page.getByRole('button', { name: 'Failed' }).click()
  await expect(page.getByText('No failed runs.')).toBeVisible()
})

test('non-superusers see no Jobs page', async ({ page }) => {
  await login(page, VIEWER)
  await expect(page.getByRole('button', { name: 'Jobs' })).toHaveCount(0)
  await page.goto('/admin/#/_/jobs')
  await expect(page.getByRole('heading', { name: 'Jobs', exact: true })).toHaveCount(0)
  if (withRedis) expect((await page.request.get('/admin/api/jobs')).status()).toBe(403)
})
