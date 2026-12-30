import { expect, test, type Page } from '@playwright/test'
import { createPost, login } from './helpers'

// Two independent browser sessions editing the same record.
async function secondSession(browser: import('@playwright/test').Browser): Promise<Page> {
  const ctx = await browser.newContext()
  const page = await ctx.newPage()
  await login(page)
  return page
}

test('a stale edit is rejected with a clear message, and "Load latest" recovers', async ({ page, browser }) => {
  await login(page)
  await createPost(page, 'Conflict base', 'original body')

  // Session A opens the editor (loads version 1) and leaves it open.
  const row = page.getByRole('row', { name: /Conflict base/ })
  await row.getByRole('button', { name: /^Edit Post/ }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByLabel('Title')).toHaveValue('Conflict base')

  // Session B changes the same record and saves.
  const other = await secondSession(browser)
  await other.getByRole('row', { name: /Conflict base/ }).getByRole('button', { name: /^Edit Post/ }).click()
  await other.getByRole('dialog').getByLabel('Title').fill('Changed by B')
  await other.getByRole('dialog').getByRole('button', { name: 'Save' }).click()
  await expect(other.getByRole('row', { name: /Changed by B/ })).toBeVisible()

  // A saves its own edit on top of version 1: refused, B's change survives.
  await dialog.getByLabel('Content').fill('A wrote this')
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog.getByTestId('conflict-alert')).toContainText('Someone else changed this post')
  await expect(dialog).toBeVisible()
  const check = await page.request.get('/admin/api/models/posts/records?q=Changed')
  expect((await check.json()).results[0].content).toBe('original body')

  // Load latest: the form now shows B's title; A can edit again and succeed.
  await dialog.getByRole('button', { name: 'Load latest version' }).click()
  await expect(dialog.getByLabel('Title')).toHaveValue('Changed by B')
  await expect(dialog.getByTestId('conflict-alert')).toHaveCount(0)
  await dialog.getByLabel('Content').fill('A wrote this, after merging')
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog).toBeHidden()
  const final = await page.request.get('/admin/api/models/posts/records?q=Changed')
  expect((await final.json()).results[0].content).toBe('A wrote this, after merging')
  await other.context().close()
})

test('deleting a record that changed since the dialog opened is refused', async ({ page, browser }) => {
  await login(page)
  await createPost(page, 'Delete conflict', 'x')
  const other = await secondSession(browser)

  await page.getByRole('row', { name: /Delete conflict/ }).getByRole('button', { name: /^Delete Post/ }).click()
  const confirm = page.getByRole('alertdialog')
  await expect(confirm).toContainText('Delete conflict')
  await expect(confirm.getByRole('button', { name: 'Delete' })).toBeEnabled()

  await other.getByRole('row', { name: /Delete conflict/ }).getByRole('button', { name: /^Edit Post/ }).click()
  await other.getByRole('dialog').getByLabel('Content').fill('touched by B')
  await other.getByRole('dialog').getByRole('button', { name: 'Save' }).click()
  await expect(other.getByRole('dialog')).toBeHidden()

  await confirm.getByRole('button', { name: 'Delete' }).click()
  await expect(confirm.getByTestId('conflict-alert')).toContainText('Nothing was deleted')
  // (The page behind a modal is aria-hidden, so verify through the API.)
  const still = await page.request.get('/admin/api/models/posts/records?q=Delete%20conflict')
  expect((await still.json()).total).toBe(1)

  // After reloading the latest version, the delete goes through.
  await confirm.getByRole('button', { name: 'Load latest version' }).click()
  await expect(confirm.getByTestId('conflict-alert')).toHaveCount(0)
  await confirm.getByRole('button', { name: 'Delete' }).click()
  await expect(page.getByRole('row', { name: /Delete conflict/ })).toHaveCount(0)
  await other.context().close()
})

/** Change a post behind the browser's back, through the API. */
async function editElsewhere(page: Page, id: string, changes: Record<string, unknown>) {
  const { uri, headers } = await current(page, id)
  expect((await page.request.patch(uri, { headers, data: changes })).status()).toBe(200)
}

async function current(page: Page, id: string) {
  const uri = `/admin/api/models/posts/records/${id}`
  const { csrf_token } = await (await page.request.get('/admin/api/session')).json()
  return { uri, headers: { 'X-CSRF-Token': csrf_token, 'If-Match': (await page.request.get(uri)).headers().etag } }
}

/** Create a post and open its editor. */
async function editing(page: Page, title: string, content: string) {
  await createPost(page, title, content)
  const row = page.getByRole('row', { name: new RegExp(title) })
  const id = (await row.getAttribute('data-testid'))!.replace('row-', '')
  await row.getByRole('button', { name: /^Edit Post/ }).click()
  const dialog = page.getByRole('dialog', { name: 'Edit post' })
  await expect(dialog.getByLabel('Title')).toHaveValue(title)
  return { id, dialog }
}

test('after a conflict the changes are compared, merged and saved, twice in a row', async ({ page }) => {
  await login(page)
  const { id, dialog } = await editing(page, 'Merge base', 'original body')
  const save = dialog.getByRole('button', { name: 'Save' })
  const proceed = dialog.getByRole('button', { name: 'Continue with these values' })

  // Both change the title; only we change the content, only the other changes "published".
  await dialog.getByLabel('Title').fill('<b>Mine</b>')
  await dialog.getByLabel('Content').fill('my body')
  await editElsewhere(page, id, { title: '<img src=x onerror=window.__xss=1>', published: true })
  await save.click()

  const title = dialog.getByRole('group', { name: 'Title: changed by both' })
  await expect(title).toContainText('Merge base')
  await expect(title).toContainText('<b>Mine</b>')
  await expect(title).toContainText('<img src=x onerror=window.__xss=1>')
  expect(await page.evaluate(() => (window as unknown as { __xss?: number }).__xss)).toBeUndefined()
  await expect(dialog.getByTestId('merge-content')).toContainText('Your value is kept')
  await expect(dialog.getByTestId('merge-content')).toContainText('original body')
  await expect(dialog.getByTestId('merge-published')).toContainText('The current value is used')
  await expect(dialog.getByRole('heading', { name: 'Compare the changes' })).toBeFocused()

  // A true conflict needs a choice. Until then neither the button nor the save shortcut does anything.
  await expect(proceed).toBeDisabled()
  await page.keyboard.press('ControlOrMeta+s')
  await expect(dialog.getByTestId('merge-panel')).toBeVisible()

  // By keyboard alone: into the choices, pick, continue.
  await title.getByRole('radio', { name: 'Use the current value' }).focus()
  await page.keyboard.press('ArrowUp')
  await expect(title.getByRole('radio', { name: 'Use your value' })).toBeChecked()
  await page.keyboard.press('Enter')
  await expect(dialog.getByTestId('merged-note')).toBeFocused()
  await expect(dialog.getByLabel('Title')).toHaveValue('<b>Mine</b>')
  await expect(dialog.getByLabel('Content')).toHaveValue('my body')
  await expect(dialog.getByLabel('Published')).toBeChecked()

  // The next save uses the new ETag, so it meets the next conflict the same way.
  await editElsewhere(page, id, { content: 'their second body' })
  await save.click()
  const content = dialog.getByRole('group', { name: 'Content: changed by both' })
  await expect(content).toContainText('original body')
  await expect(dialog.getByTestId('merge-title')).toContainText('Your value is kept')
  await expect(dialog.getByTestId('merge-published')).toHaveCount(0)
  await content.getByRole('radio', { name: 'Use the current value' }).check()
  await proceed.click()
  await save.click()
  await expect(dialog).toBeHidden()
  const stored = await (await page.request.get(`/admin/api/models/posts/records/${id}`)).json()
  expect(stored).toMatchObject({ title: '<b>Mine</b>', content: 'their second body', published: true })
})

test('changes that do not collide are merged without a question, but visibly', async ({ page }) => {
  await login(page)
  const { id, dialog } = await editing(page, 'Merge quiet', 'original body')
  await dialog.getByLabel('Content').fill('agreed')
  await dialog.getByLabel('Published').check()
  await editElsewhere(page, id, { title: 'Merge quiet, renamed', content: 'agreed' })
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog.getByTestId('merge-panel')).toContainText('No field was changed by both of you')
  await expect(dialog.getByTestId('merge-title')).toContainText('The current value is used')
  await expect(dialog.getByTestId('merge-content')).toContainText('You both made the same change')
  await expect(dialog.getByTestId('merge-published')).toContainText('Your value is kept')

  // Leaving now would lose the input, so it asks first.
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  await page.getByRole('alertdialog').getByRole('button', { name: 'Keep editing' }).click()
  await dialog.getByRole('button', { name: 'Continue with these values' }).click()
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog).toBeHidden()
  const stored = await (await page.request.get(`/admin/api/models/posts/records/${id}`)).json()
  expect(stored).toMatchObject({ title: 'Merge quiet, renamed', content: 'agreed', published: true })
})

test('input survives a record deleted meanwhile and a current version that cannot be loaded', async ({ page }) => {
  await login(page)
  const { id, dialog } = await editing(page, 'Merge lost', 'original body')
  await dialog.getByLabel('Content').fill('hours of work')
  await editElsewhere(page, id, { title: 'Merge lost, renamed' })

  // The conflict is known but the current version does not arrive: the form stays, and can try again.
  await page.route(`**/records/${id}`, (route) => route.request().method() === 'GET' ? route.abort() : route.continue())
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog.getByTestId('conflict-alert')).toContainText('could not be loaded')
  await expect(dialog.getByLabel('Content')).toHaveValue('hours of work')
  await page.unroute(`**/records/${id}`)
  await dialog.getByRole('button', { name: 'Try again' }).click()
  await expect(dialog.getByTestId('merge-title')).toBeVisible()

  // Deleted while comparing: asking for the latest version finds nothing, and the input is still there.
  const { uri, headers } = await current(page, id)
  expect((await page.request.delete(uri, { headers })).status()).toBe(204)
  await dialog.getByRole('button', { name: 'Load latest version' }).click()
  await expect(dialog.getByTestId('gone-alert')).toContainText('no longer exists')
  await expect(dialog.getByLabel('Content')).toHaveValue('hours of work')
  await expect(dialog.getByRole('button', { name: 'Save' })).toBeDisabled()
})

test('saving over a deleted record keeps the input', async ({ page }) => {
  await login(page)
  const { id, dialog } = await editing(page, 'Merge deleted', 'original body')
  await dialog.getByLabel('Content').fill('typed before I knew')
  const { uri, headers } = await current(page, id)
  expect((await page.request.delete(uri, { headers })).status()).toBe(204)
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog.getByTestId('gone-alert')).toContainText('cannot be saved')
  await expect(dialog.getByLabel('Content')).toHaveValue('typed before I knew')
})

// The example application has text, boolean and integer fields only. The other kinds, and a field that is not
// editable, are checked against a model that exists in this test alone, served by a stub instead of the server.
test('the merge handles every field kind and read-only fields', async ({ page }) => {
  await login(page)
  const field = (name: string, kind: string, more = {}) => ({
    name, label: name, kind, max_length: null, max_digits: null, decimal_places: null, min_value: null, max_value: null,
    pattern: null, choices: [], nullable: true, primary_key: false, auto: false, editable: true, blank: true,
    sortable: false, filterable: false, searchable: false, foreign_key: null, unique: false, ...more,
  })
  const model = {
    name: 'Kind', slug: 'kinds', verbose_name: 'Kind', verbose_name_plural: 'Kinds', unique_together: [], full_text: null,
    nested: [],
    fields: [
      field('id', 'integer', { primary_key: true, editable: false, nullable: false }),
      field('revised', 'datetime', { editable: false }),
      field('count', 'integer'), field('price', 'decimal'), field('day', 'date'), field('hour', 'time'),
      field('starts', 'datetime'), field('ends', 'datetime'), field('ref', 'uuid'), field('data', 'json'),
      field('state', 'enum', { choices: [{ value: 'a', label: 'Alpha' }, { value: 'b', label: 'Beta' }] }),
      field('note', 'string'),
    ],
  }
  let stored: Record<string, unknown> = {
    id: 1, revised: '2026-01-01T00:00:01Z', count: 1, price: '1.50', day: '2026-01-01', hour: '10:00:00',
    starts: '2026-01-01T10:00:11Z', ends: '2026-01-01T12:00:22Z', ref: '00000000-0000-4000-8000-000000000001',
    data: { a: 1 }, state: 'a', note: 'n',
  }
  let etag = '"0a"'
  const received: { etag?: string; body: Record<string, unknown> }[] = []
  await page.route('**/admin/api/models', (route) => route.fulfill({
    json: { models: [model], permissions: { is_superuser: true, models: { kinds: ['view', 'change'] } } },
  }))
  await page.route('**/admin/api/models/kinds/records?*', (route) => route.fulfill({
    json: { results: [stored], total: 1, page: 1, per_page: 25 },
  }))
  await page.route('**/admin/api/models/kinds/records/1', async (route) => {
    const request = route.request()
    if (request.method() === 'PUT') {
      received.push({ etag: request.headers()['if-match'], body: request.postDataJSON() })
      if (request.headers()['if-match'] !== etag) {
        return route.fulfill({ status: 412, json: { error: { code: 'precondition_failed', message: 'stale' } } })
      }
    }
    return route.fulfill({ json: stored, headers: { ETag: etag } })
  })
  await page.goto('/admin/#/kinds/1')
  await page.reload()
  const dialog = page.getByRole('dialog', { name: 'Edit kind' })
  await dialog.getByLabel('count').fill('2')
  await dialog.getByLabel('price').fill('2.50')
  await dialog.getByLabel('day').fill('2026-02-02')
  await dialog.getByLabel('hour').fill('11:00')
  await dialog.getByLabel('starts').fill('2026-02-02T10:00')
  await dialog.getByLabel('ref').fill('00000000-0000-4000-8000-000000000002')
  await dialog.getByLabel('data').fill('{"a": 2}')
  await dialog.getByLabel('state').selectOption('b')
  await dialog.getByLabel('note').fill('')
  stored = {
    id: 1, revised: '2026-03-03T00:00:03Z', count: 3, price: '3.50', day: '2026-03-03', hour: '13:00:00',
    starts: '2026-03-03T10:00:33Z', ends: '2026-03-03T12:00:44Z', ref: '00000000-0000-4000-8000-000000000003',
    data: { a: 3 }, state: null, note: 'theirs',
  }
  etag = '"0b"'
  await dialog.getByRole('button', { name: 'Save' }).click()

  await expect(dialog.getByTestId('merge-revised')).toContainText('You cannot edit it here')
  await expect(dialog.getByTestId('merge-ends')).toContainText('The current value is used')
  const conflicts = ['count', 'price', 'day', 'hour', 'starts', 'ref', 'data', 'state', 'note']
  await expect(dialog.getByRole('group')).toHaveCount(conflicts.length)
  for (const name of conflicts) await expect(dialog.getByRole('group', { name: `${name}: changed by both` })).toBeVisible()
  await expect(dialog.getByTestId('merge-state')).toContainText('Alpha')
  await expect(dialog.getByTestId('merge-state')).toContainText('Beta')
  await expect(dialog.getByTestId('merge-state')).toContainText('No value')
  await expect(dialog.getByTestId('merge-data')).toContainText('"a": 2')

  const mine = new Set(['count', 'day', 'ref', 'data', 'note'])
  for (const name of conflicts) {
    await dialog.getByTestId(`merge-${name}`).getByRole('radio', { name: mine.has(name) ? 'Use your value' : 'Use the current value' }).check()
  }
  await dialog.getByRole('button', { name: 'Continue with these values' }).click()
  await dialog.getByRole('button', { name: 'Save' }).click()
  await expect(dialog).toBeHidden()
  expect(received.map((r) => r.etag)).toEqual(['"0a"', '"0b"'])
  // What came from the server goes back exactly, seconds included; read-only fields are never sent.
  expect(received[1].body).toEqual({
    count: 2, price: '3.50', day: '2026-02-02', hour: '13:00:00', starts: '2026-03-03T10:00:33Z',
    ends: '2026-03-03T12:00:44Z', ref: '00000000-0000-4000-8000-000000000002', data: { a: 2 }, state: null, note: null,
  })
  // And an untouched date-time never lost its seconds in the first place.
  expect(received[0].body.ends).toBe('2026-01-01T12:00:22Z')
})
