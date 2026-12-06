import { expect, test } from '@playwright/test'
import { login, PASSWORD } from './helpers'

test.describe('authentication', () => {
  test('requires sign-in and rejects bad credentials with a generic message', async ({ page }) => {
    await page.goto('/admin/')
    await expect(page.getByRole('button', { name: 'Sign in' })).toBeVisible()
    await expect(page.getByRole('navigation', { name: 'Models' })).toHaveCount(0)

    await page.getByLabel('Username').fill('e2e-admin')
    await page.getByLabel('Password').fill('definitely wrong password')
    await page.getByRole('button', { name: 'Sign in' }).click()
    await expect(page.getByRole('alert')).toContainText('Invalid username or password.')
    await expect(page.getByTestId('current-user')).toHaveCount(0)
  })

  test('signs in, survives reload, and signs out', async ({ page }) => {
    await login(page)
    await page.reload()
    await expect(page.getByTestId('current-user')).toBeVisible()
    await page.getByRole('button', { name: 'Sign out' }).click()
    await expect(page.getByRole('button', { name: 'Sign in' })).toBeVisible()
    await page.reload()
    await expect(page.getByRole('button', { name: 'Sign in' })).toBeVisible()
  })

  test('API refuses anonymous access', async ({ request }) => {
    const res = await request.get('/admin/api/models/posts/records')
    expect(res.status()).toBe(401)
  })

  test('session cookie is HttpOnly and SameSite=Strict', async ({ page, context }) => {
    await login(page)
    const cookies = await context.cookies()
    const c = cookies.find((x) => x.name === 'caravel_admin_session')!
    expect(c.httpOnly).toBe(true)
    expect(c.sameSite).toBe('Strict')
    expect(PASSWORD).not.toContain(c.value)
  })
})
