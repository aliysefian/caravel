import { expect, test } from '@playwright/test'
import { readFile } from 'node:fs/promises'
import { createPost, login } from './helpers'

test.describe.configure({ mode: 'serial' })

test.describe('Post management', () => {
  test.beforeEach(async ({ page }) => {
    await login(page)
    await expect(page.getByRole('heading', { name: 'Posts', level: 2 })).toBeVisible()
  })

  test('shows an empty state, then create → list → edit → delete', async ({ page }) => {
    await expect(page.getByText('No posts yet.')).toBeVisible()

    await createPost(page, 'First post', 'Hello from the browser', true)
    const row = page.getByRole('row', { name: /First post/ })
    await expect(row).toBeVisible()
    await expect(row.getByText('Yes')).toBeVisible()
    await expect(page.getByText('Showing 1–1 of 1')).toBeVisible()

    // Edit
    await row.getByRole('button', { name: /^Edit Post/ }).click()
    const dialog = page.getByRole('dialog')
    await expect(dialog.getByLabel('Title')).toHaveValue('First post')
    await dialog.getByLabel('Title').fill('Renamed post')
    await dialog.getByLabel('Published').uncheck()
    await dialog.getByRole('button', { name: 'Save' }).click()
    await expect(dialog).toBeHidden()
    const renamed = page.getByRole('row', { name: /Renamed post/ })
    await expect(renamed).toBeVisible()
    await expect(renamed.getByText('No')).toBeVisible()
    await expect(page.getByText('First post')).toHaveCount(0)

    // Persisted server-side
    await page.reload()
    await expect(page.getByRole('row', { name: /Renamed post/ })).toBeVisible()

    // Delete needs confirmation; cancel keeps the record
    await page.getByRole('button', { name: /^Delete Post/ }).click()
    const confirm = page.getByRole('alertdialog')
    await expect(confirm).toContainText('Renamed post')
    await confirm.getByRole('button', { name: 'Cancel' }).click()
    await expect(page.getByRole('row', { name: /Renamed post/ })).toBeVisible()

    await page.getByRole('button', { name: /^Delete Post/ }).click()
    await page.getByRole('alertdialog').getByRole('button', { name: 'Delete' }).click()
    await expect(page.getByText('No posts yet.')).toBeVisible()
  })

  test('server-side validation errors are shown accessibly and nothing is saved', async ({ page }) => {
    await page.getByRole('button', { name: /^New post/i }).click()
    const dialog = page.getByRole('dialog')
    // Title left blank, content filled: the server (not the browser) rejects it.
    await dialog.getByLabel('Content').fill('body only')
    await dialog.getByRole('button', { name: 'Save' }).click()

    const title = dialog.getByLabel('Title')
    await expect(title).toHaveAttribute('aria-invalid', 'true')
    const describedBy = await title.getAttribute('aria-describedby')
    await expect(page.locator(`#${describedBy}`)).toContainText('may not be blank')
    await expect(dialog.getByRole('alert').first()).toContainText('Please correct 1 field')
    await expect(dialog).toBeVisible()

    // Fixing it lets the save through.
    await title.fill('Now valid')
    await dialog.getByRole('button', { name: 'Save' }).click()
    await expect(dialog).toBeHidden()
    await expect(page.getByRole('row', { name: /Now valid/ })).toBeVisible()
  })

  test('server enforces max length even if the browser limit is bypassed', async ({ page }) => {
    await page.getByRole('button', { name: /^New post/i }).click()
    const dialog = page.getByRole('dialog')
    await dialog.getByLabel('Title').evaluate((el: HTMLInputElement) => el.removeAttribute('maxlength'))
    await dialog.getByLabel('Title').fill('x'.repeat(201))
    await dialog.getByLabel('Content').fill('c')
    await dialog.getByRole('button', { name: 'Save' }).click()
    await expect(dialog.getByRole('alert').last()).toContainText('no more than 200 characters')
    await dialog.getByRole('button', { name: 'Cancel' }).click()
    await page.getByRole('alertdialog', { name: 'Discard your changes?' }).getByRole('button', { name: 'Discard changes' }).click()
    await expect(page.getByRole('row', { name: /xxxxxxxxxx/ })).toHaveCount(0)
  })

  test('search, filter, sort and pagination', async ({ page }) => {
    for (let i = 1; i <= 27; i++) {
      const res = await page.request.post('/admin/api/models/posts/records', {
        data: { title: `Bulk ${String(i).padStart(2, '0')}`, content: 'c', published: i % 2 === 0 },
        headers: { 'X-CSRF-Token': await csrf(page) },
      })
      expect(res.status()).toBe(201)
    }
    await page.reload()

    await expect(page.getByText(/Showing 1–25 of \d+/)).toBeVisible()
    await page.getByRole('button', { name: 'Next' }).click()
    await expect(page.getByText(/Page 2 of 2/)).toBeVisible()
    await page.getByRole('button', { name: 'Previous' }).click()

    await page.getByLabel('Search').fill('Bulk 07')
    await expect(page.getByText('Showing 1–1 of 1')).toBeVisible()
    await expect(page.getByRole('row', { name: /Bulk 07/ })).toBeVisible()
    await page.getByLabel('Search').fill('no-such-post')
    await expect(page.getByText(/No posts match your search/)).toBeVisible()
    await page.getByLabel('Search').fill('')

    const published = page.getByRole('group', { name: 'Published' })
    await published.getByRole('button', { name: 'Yes' }).click()
    await expect(page.getByRole('button', { name: 'Yes' })).toHaveAttribute('aria-pressed', 'true')
    await expect(page.getByRole('row', { name: /Bulk 02/ })).toBeVisible()
    await expect(page.getByRole('row', { name: /Bulk 01/ })).toHaveCount(0)
    await published.getByRole('button', { name: 'No' }).click()
    await expect(published.getByRole('button', { name: 'Yes' })).toHaveAttribute('aria-pressed', 'true')
    await expect(published.getByRole('button', { name: 'No' })).toHaveAttribute('aria-pressed', 'true')
    await expect(page.getByRole('row', { name: /Bulk 27/ })).toBeVisible()
    await expect(page.getByRole('row', { name: /Bulk 26/ })).toBeVisible()
    await published.getByRole('button', { name: 'All' }).click()

    const titleHeader = page.getByRole('columnheader', { name: /Title/ })
    await titleHeader.getByRole('button').click()
    await expect(titleHeader).toHaveAttribute('aria-sort', 'ascending')
    await expect(page.getByRole('row').nth(1)).toContainText(/Bulk 01|Now valid/)
    await titleHeader.getByRole('button').click()
    await expect(titleHeader).toHaveAttribute('aria-sort', 'descending')
  })

  test('bulk update and delete selected records with confirmation', async ({ page }) => {
    const first = page.getByRole('row', { name: /Bulk 27/ })
    const second = page.getByRole('row', { name: /Bulk 26/ })
    await first.getByRole('checkbox').check()
    await second.getByRole('checkbox').check()
    await expect(page.getByText('2 selected')).toBeVisible()

    await page.getByRole('button', { name: 'Update selected' }).click()
    const update = page.getByRole('dialog', { name: /Update 2 selected posts/ })
    await update.getByLabel('Field').selectOption('published')
    await update.getByLabel('New value').selectOption('true')
    await update.getByRole('button', { name: 'Update 2' }).click()
    await expect(update).toBeHidden()
    await expect(first.getByText('Yes')).toBeVisible()
    await expect(second.getByText('Yes')).toBeVisible()

    await first.getByRole('checkbox').check()
    await second.getByRole('checkbox').check()
    await page.getByRole('button', { name: 'Delete selected' }).click()
    const remove = page.getByRole('alertdialog', { name: /Delete 2 selected posts/ })
    await expect(remove).toContainText('nothing is deleted')
    await remove.getByRole('button', { name: 'Delete 2' }).click()
    await expect(remove).toBeHidden()
    await expect(page.getByRole('row', { name: /Bulk 27/ })).toHaveCount(0)
    await expect(page.getByRole('row', { name: /Bulk 26/ })).toHaveCount(0)
  })

  test('column chooser persists per model', async ({ page }) => {
    await page.getByRole('button', { name: 'Choose columns' }).click()
    const dialog = page.getByRole('dialog', { name: 'Visible columns' })
    await dialog.getByLabel('Content').uncheck()
    await dialog.getByRole('button', { name: 'Close' }).click()
    await expect(page.getByRole('columnheader', { name: 'Content' })).toHaveCount(0)

    await page.reload()
    await expect(page.getByRole('columnheader', { name: 'Content' })).toHaveCount(0)
    await page.getByRole('button', { name: 'Choose columns' }).click()
    await page.getByRole('dialog', { name: 'Visible columns' }).getByLabel('Content').check()
  })

  test('unsafe content is rendered as text, not HTML', async ({ page }) => {
    await createPost(page, '<img src=x onerror=window.__xss=1>', '<script>window.__xss=1</script>')
    await expect(page.getByText('<img src=x onerror=window.__xss=1>')).toBeVisible()
    expect(await page.evaluate(() => (window as unknown as { __xss?: number }).__xss)).toBeUndefined()
  })

  test('export downloads the current view as CSV', async ({ page }) => {
    await createPost(page, 'Export target', 'body text', true)

    // The export follows the current search: narrow the list to one record first.
    await page.getByLabel('Search').fill('Export target')
    await expect(page.getByText('Showing 1–1 of 1')).toBeVisible()

    const [download] = await Promise.all([
      page.waitForEvent('download'),
      page.getByRole('button', { name: 'Export' }).click(),
    ])
    expect(download.suggestedFilename()).toBe('posts-export.csv')
    const csv = await readFile((await download.path())!, 'utf8')
    const lines = csv.split('\r\n')
    expect(lines[0]).toBe('id,title,content,published,cover,attachment')
    expect(lines).toHaveLength(3) // header, the one record, empty after the final CRLF
    expect(lines[1]).toMatch(/,Export target,body text,true,,$/)
  })
})

async function csrf(page: import('@playwright/test').Page): Promise<string> {
  const res = await page.request.get('/admin/api/session')
  return (await res.json()).csrf_token
}
