import { expect, test } from '@playwright/test'
import { createPost, login, VIEWER } from './helpers'

test('record deep link survives reload and viewers can read it', async ({ page, browser }) => {
  await login(page)
  await createPost(page, 'M2 deep link', 'Direct record URL')
  const row = page.getByRole('row', { name: /M2 deep link/ })
  const id = (await row.getAttribute('data-testid'))!.replace('row-', '')
  await row.getByRole('button', { name: /^Edit Post/ }).click()
  await expect(page).toHaveURL(new RegExp(`/#/posts/${id}$`))
  await page.reload()
  await expect(page.getByRole('dialog', { name: 'Edit post' }).getByLabel('Title')).toHaveValue('M2 deep link')
  await page.getByRole('dialog', { name: 'Edit post' }).getByRole('button', { name: 'Cancel' }).click()
  await expect(page).toHaveURL(/#\/posts$/)

  const context = await browser.newContext()
  const viewer = await context.newPage()
  try {
    await login(viewer, VIEWER)
    await viewer.goto(`/admin/#/posts/${id}`)
    await expect(viewer.getByRole('dialog', { name: 'View post' })).toContainText('M2 deep link')
    await expect(viewer.getByRole('dialog', { name: 'View post' }).getByRole('button', { name: 'Save' })).toHaveCount(0)
  } finally {
    await context.close()
  }
  await row.getByRole('button', { name: /^Delete Post/ }).click()
  await page.getByRole('alertdialog').getByRole('button', { name: 'Delete' }).click()
  await expect(row).toHaveCount(0)
})

test('dirty form warns before discarding and keyboard shortcuts work', async ({ page }) => {
  await login(page)
  await page.keyboard.press('/')
  await expect(page.getByLabel('Search')).toBeFocused()
  await page.getByLabel('Search').blur()
  await page.keyboard.press('n')
  const dialog = page.getByRole('dialog', { name: 'New post' })
  await expect(dialog).toBeVisible()
  await dialog.getByLabel('Title').fill('M2 unsaved')
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  const warning = page.getByRole('alertdialog', { name: 'Discard your changes?' })
  await expect(warning).toBeVisible()
  await warning.getByRole('button', { name: 'Keep editing' }).click()
  await expect(dialog.getByLabel('Title')).toHaveValue('M2 unsaved')
  await dialog.getByLabel('Content').fill('Saved with keyboard')
  await dialog.getByLabel('Content').press('ControlOrMeta+s')
  await expect(dialog).toBeHidden()
  await expect(page.getByRole('row', { name: /M2 unsaved/ })).toBeVisible()
  const row = page.getByRole('row', { name: /M2 unsaved/ })
  await row.getByRole('button', { name: /^Delete Post/ }).click()
  await page.getByRole('alertdialog').getByRole('button', { name: 'Delete' }).click()
  await expect(row).toHaveCount(0)
})

test('theme choice persists across page loads', async ({ page }) => {
  await login(page)
  await page.getByRole('button', { name: 'Switch to dark theme' }).click()
  await expect(page.locator('html')).toHaveClass(/dark/)
  await page.reload()
  await expect(page.locator('html')).toHaveClass(/dark/)
  await page.getByRole('button', { name: 'Switch to light theme' }).click()
  await expect(page.locator('html')).not.toHaveClass(/dark/)
})
