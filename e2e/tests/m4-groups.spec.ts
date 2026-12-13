import { expect, test } from '@playwright/test'
import { login, VIEWER } from './helpers'

test('superuser can create a group, grant through it, add a member and delete it', async ({ page }) => {
  await login(page)
  await page.getByRole('navigation', { name: 'Models' }).last().getByRole('button', { name: 'Groups' }).click()
  await expect(page.getByRole('heading', { name: 'Groups' })).toBeVisible()
  await page.getByRole('button', { name: 'Add group' }).click()
  const create = page.getByRole('dialog', { name: 'Add group' })
  await create.getByLabel('Name').fill('Bad Name')
  await create.getByRole('button', { name: 'Create group' }).click()
  await expect(create.getByRole('alert')).toContainText('1-100 characters')
  await create.getByLabel('Name').fill('m4-editors')
  await create.getByRole('button', { name: 'Create group' }).click()
  await expect(page.getByRole('row', { name: /m4-editors/ })).toBeVisible()

  await page.getByRole('button', { name: 'Manage m4-editors' }).click()
  const manage = page.getByRole('dialog', { name: 'Manage m4-editors' })
  const posts = manage.getByRole('group', { name: 'Posts' })
  await posts.getByLabel('change').check()
  await manage.getByLabel(VIEWER, { exact: true }).check()
  await manage.getByRole('button', { name: 'Save group' }).click()
  await expect(manage).toBeHidden()
  await expect(page.getByRole('row', { name: /m4-editors/ })).toContainText(VIEWER)

  await page.getByRole('button', { name: 'Manage m4-editors' }).click()
  await expect(posts.getByLabel('change')).toBeChecked()
  await expect(manage.getByLabel(VIEWER, { exact: true })).toBeChecked()
  await manage.getByRole('button', { name: 'Delete group' }).click()
  await page.getByRole('alertdialog').getByRole('button', { name: 'Delete' }).click()
  await expect(manage).toBeHidden()
  await expect(page.getByRole('row', { name: /m4-editors/ })).toHaveCount(0)
})

test('non-superusers see no Groups page and the API refuses them', async ({ page }) => {
  await login(page, VIEWER)
  await expect(page.getByRole('button', { name: 'Groups' })).toHaveCount(0)
  expect((await page.request.get('/admin/api/groups')).status()).toBe(403)
  await page.goto('/admin/#/_/groups')
  await expect(page.getByRole('heading', { name: 'Groups' })).toHaveCount(0)
})
