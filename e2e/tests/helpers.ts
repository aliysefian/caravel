import { expect, type Cookie, type Page } from '@playwright/test'

export const USER = 'e2e-admin'
export const PASSWORD = process.env.E2E_PASSWORD ?? 'e2e correct horse battery'

export const VIEWER = 'e2e-viewer'

const sessions = new Map<string, Cookie[]>()

export async function login(page: Page, user = USER) {
  const cached = sessions.get(user)
  if (cached) {
    await page.context().addCookies(cached)
    await page.goto('/admin/')
    // `count()` does not wait: until the app has rendered one or the other, "no user" means nothing.
    await page.getByTestId('current-user').or(page.getByLabel('Username')).first().waitFor({ state: 'attached' })
    if (await page.getByTestId('current-user').count()) {
      await expect(page.getByTestId('current-user')).toHaveText(user)
      return
    }
  }

  await page.goto('/admin/')
  await page.getByLabel('Username').fill(user)
  await page.getByLabel('Password').fill(PASSWORD)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await expect(page.getByTestId('current-user')).toHaveText(user)
  sessions.set(user, await page.context().cookies())
}

export async function createPost(page: Page, title: string, content: string, published = false) {
  await page.getByRole('button', { name: /^New post/i }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByLabel('Title').fill(title)
  await dialog.getByLabel('Content').fill(content)
  if (published) await dialog.getByLabel('Published').check()
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog).toBeHidden()
}
