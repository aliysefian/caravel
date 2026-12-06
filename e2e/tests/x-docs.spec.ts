import { expect, test } from '@playwright/test'
import { login } from './helpers'

test('Swagger UI loads under the CSP and can call the API with the signed-in session', async ({ page }) => {
  const violations: string[] = []
  page.on('console', (m) => {
    if (/Content Security Policy|Refused to/i.test(m.text())) violations.push(m.text())
  })

  await login(page)
  await page.goto('/admin/api/docs/')
  await expect(page.getByRole('heading', { name: /Caravel admin API/ }).first()).toBeVisible()

  // The document lists the registered model's operations.
  const list = page.locator('#operations-Posts-posts_list')
  await expect(list).toBeVisible()
  await list.locator('.opblock-summary').click()
  await list.getByRole('button', { name: 'Try it out' }).click()
  await list.getByRole('button', { name: 'Execute' }).click()

  // A real request, authenticated by the browser's session cookie.
  await expect(list.locator('.live-responses-table tbody .response-col_status').first()).toHaveText('200')
  await expect(list.locator('.live-responses-table')).toContainText('"results"')
  expect(violations, 'Swagger UI must not trip the Content-Security-Policy').toEqual([])
})

test('the API description is not available without signing in', async ({ request }) => {
  expect((await request.get('/admin/api/openapi.json')).status()).toBe(401)
})
