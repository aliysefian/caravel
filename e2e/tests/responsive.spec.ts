import { expect, test } from '@playwright/test'
import { login } from './helpers'

test('mobile layout: navigation lives in a drawer and the table scrolls', async ({ page }) => {
  await login(page)
  // Sidebar is hidden on small screens; the menu button opens a drawer.
  await expect(page.getByRole('complementary')).toBeHidden()
  await page.getByRole('button', { name: 'Open navigation' }).click()
  const nav = page.getByRole('dialog').getByRole('navigation', { name: 'Models' })
  await expect(nav.getByRole('button', { name: 'Posts' })).toHaveAttribute('aria-current', 'page')
  await nav.getByRole('button', { name: 'Posts' }).click()
  await expect(page.getByRole('dialog')).toBeHidden()

  // No horizontal page overflow.
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth)
  expect(overflow).toBe(false)
})
