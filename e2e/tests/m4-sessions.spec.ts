import { expect, test } from '@playwright/test'
import { login, PASSWORD, USER, VIEWER } from './helpers'

// M4-08: an administrator lists and revokes own sessions. The contract that
// matters: a revoked session is a 401 on its very next request, and revoking
// the current session signs the caller out.
test('an administrator lists, revokes and re-creates own sessions', async ({ page, browser }) => {
  await login(page)
  const nav = page.getByRole('navigation', { name: 'Models' }).last()
  await nav.getByRole('button', { name: 'My sessions' }).click()
  await expect(page.getByRole('heading', { name: 'My sessions' })).toBeVisible()

  // This browser's session is listed, and marked as the current one.
  await expect(page.getByTestId('session-row')).toHaveCount(1)
  await expect(page.getByTestId('session-row')).toContainText('This session')

  // A second sign-in from another browser context: a second session row.
  const context2 = await browser.newContext()
  const page2 = await context2.newPage()
  await page2.goto('/admin/')
  await page2.getByLabel('Username').fill(USER)
  await page2.getByLabel('Password').fill(PASSWORD)
  await page2.getByRole('button', { name: 'Sign in' }).click()
  await expect(page2.getByTestId('current-user')).toHaveText(USER)

  // Reload the list: two rows, exactly one of them current.
  await page.reload()
  await nav.getByRole('button', { name: 'My sessions' }).click()
  const rows = page.getByTestId('session-row')
  await expect(rows).toHaveCount(2)
  await expect(rows.filter({ hasText: 'This session' })).toHaveCount(1)

  // Revoking the *other* session leaves this one working…
  const other = rows.filter({ hasNotText: 'This session' })
  await other.getByRole('button', { name: /Revoke session/ }).click()
  await page.getByRole('alertdialog').getByRole('button', { name: 'Revoke' }).click()
  await expect(other).toHaveCount(0)
  await expect(page.getByTestId('current-user')).toHaveText(USER)

  // …and the revoked session is refused on its very next request: the other
  // browser is back at the login screen.
  await page2.reload()
  await expect(page2.getByLabel('Username')).toBeVisible()
  await context2.close()

  // Revoking the *current* session signs this browser out too.
  await rows.filter({ hasText: 'This session' }).getByRole('button', { name: /Revoke session/ }).click()
  await page.getByRole('alertdialog').getByRole('button', { name: 'Revoke' }).click()
  await expect(page.getByLabel('Username')).toBeVisible()

  // The account itself is unaffected: signing back in works, and the fresh
  // session is the only one on the list.
  await page.getByLabel('Username').fill(USER)
  await page.getByLabel('Password').fill(PASSWORD)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await expect(page.getByTestId('current-user')).toHaveText(USER)
  await nav.getByRole('button', { name: 'My sessions' }).click()
  await expect(page.getByTestId('session-row')).toHaveCount(1)
  await expect(page.getByTestId('session-row')).toContainText('This session')
})

test('non-superusers manage their own sessions, and only those', async ({ page, browser }) => {
  // The viewer is staff with a view-only grant on posts: no superuser powers,
  // but own-session management is personal, not privileged.
  await login(page, VIEWER)
  const nav = page.getByRole('navigation', { name: 'Models' }).last()
  await nav.getByRole('button', { name: 'My sessions' }).click()
  await expect(page.getByRole('heading', { name: 'My sessions' })).toBeVisible()
  await expect(page.getByTestId('session-row')).toHaveCount(1)

  // A second sign-in of the same account in another context…
  const context2 = await browser.newContext()
  const page2 = await context2.newPage()
  await page2.goto('/admin/')
  await page2.getByLabel('Username').fill(VIEWER)
  await page2.getByLabel('Password').fill(PASSWORD)
  await page2.getByRole('button', { name: 'Sign in' }).click()
  await expect(page2.getByTestId('current-user')).toBeVisible()

  // …revoked from here, it is refused on its next request in the other context.
  await page.reload()
  await nav.getByRole('button', { name: 'My sessions' }).click()
  const rows = page.getByTestId('session-row')
  await expect(rows).toHaveCount(2)
  await rows.filter({ hasNotText: 'This session' }).getByRole('button', { name: /Revoke session/ }).click()
  await page.getByRole('alertdialog').getByRole('button', { name: 'Revoke' }).click()
  await page2.reload()
  await expect(page2.getByLabel('Username')).toBeVisible()
  await context2.close()
})
