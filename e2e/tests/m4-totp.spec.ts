import { createHmac } from 'node:crypto'
import { expect, test, type Page } from '@playwright/test'
import { login } from './helpers'

const OWNER = 'm4-totp-user'
const PASSWORD = 'm4 correct horse battery'

/** RFC 6238 on its own, not the server's implementation. `offset` counts 30-second steps from now. */
function code(secret: string, offset = 0): string {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
  const bits = [...secret].map((c) => alphabet.indexOf(c).toString(2).padStart(5, '0')).join('')
  const key = Buffer.from((bits.match(/.{8}/g) ?? []).map((b) => parseInt(b, 2)))
  const counter = Buffer.alloc(8)
  counter.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30_000) + offset))
  const mac = createHmac('sha1', key).update(counter).digest()
  const at = mac[19]! & 0xf
  return String((mac.readUInt32BE(at) & 0x7fffffff) % 1_000_000).padStart(6, '0')
}

async function passwordStep(page: Page) {
  await page.getByLabel('Username').fill(OWNER)
  await page.getByLabel('Password').fill(PASSWORD)
  await page.getByRole('button', { name: 'Sign in' }).click()
}

/** From the open dialog in its "off" state to the recovery codes. */
async function enrol(page: Page) {
  const dialog = page.getByRole('dialog', { name: 'Two-factor login' })
  await dialog.getByLabel('Current password').fill(PASSWORD)
  await dialog.getByRole('button', { name: 'Set up' }).click()
  // Drawn as SVG: the CSP allows neither inline styles nor remote images, and this needs neither.
  const qr = dialog.getByRole('img', { name: /QR code/ })
  await expect(qr).toBeVisible()
  expect((await qr.screenshot()).length).toBeGreaterThan(500)
  const secret = (await dialog.getByTestId('totp-secret').textContent())!.replaceAll(' ', '')
  expect(secret).toMatch(/^[A-Z2-7]{32}$/)
  return { dialog, secret }
}

test('two-factor login: enrol, sign in with a code and a recovery code, disable, reset by a superuser', async ({
  page,
  browser,
}) => {
  // A superuser creates the account in a browser of their own.
  const adminContext = await browser.newContext()
  const admin = await adminContext.newPage()
  await login(admin)
  await admin.getByRole('navigation', { name: 'Models' }).last().getByRole('button', { name: 'Users and permissions' }).click()
  await admin.getByRole('button', { name: 'Add user' }).click()
  const create = admin.getByRole('dialog', { name: 'Add user' })
  await create.getByLabel('Username').fill(OWNER)
  await create.getByLabel('Password').fill(PASSWORD)
  await create.getByRole('button', { name: 'Create user' }).click()
  const row = admin.getByRole('row', { name: new RegExp(OWNER) })
  await expect(row).toContainText('Off')

  await page.goto('/admin/')
  await passwordStep(page)
  await expect(page.getByTestId('current-user')).toHaveText(OWNER)

  // Enrol: a wrong code first, then the right one.
  await page.getByRole('button', { name: 'Two-factor login' }).click()
  const { dialog, secret } = await enrol(page)
  const field = dialog.getByLabel('Code', { exact: true })
  await expect(field).toHaveAttribute('autocomplete', 'one-time-code')
  await field.fill('12345')
  await dialog.getByRole('button', { name: 'Enable' }).click()
  await expect(dialog.getByRole('alert')).toContainText('Invalid code.')
  await expect(field).toHaveAccessibleDescription(/Invalid code/)
  await field.fill(code(secret))
  await dialog.getByRole('button', { name: 'Enable' }).click()
  const list = dialog.getByTestId('recovery-codes').getByRole('listitem')
  await expect(list).toHaveCount(10)
  const recovery = await list.allTextContents()
  // Shown once: only the button closes the dialog.
  await page.keyboard.press('Escape')
  await expect(list).toHaveCount(10)
  await dialog.getByRole('button', { name: 'I have saved them' }).click()
  await expect(dialog).toBeHidden()

  // Sign in with a code. The one from the enrolment is used up, so this is the next one.
  await page.getByRole('button', { name: 'Sign out' }).click()
  await passwordStep(page)
  const second = page.getByLabel('Code', { exact: true })
  await expect(second).toBeFocused()
  await expect(second).toHaveAttribute('autocomplete', 'one-time-code')
  expect((await page.context().cookies()).some((c) => c.name === 'caravel_admin_session')).toBe(false)
  await second.fill('12345')
  await page.getByRole('button', { name: 'Sign in' }).click()
  await expect(page.getByRole('alert')).toContainText('This code is wrong or was used before.')
  await expect(second).toHaveAccessibleDescription(/wrong or was used before/)
  await second.fill(code(secret, 1))
  await page.getByRole('button', { name: 'Sign in' }).click()
  await expect(page.getByTestId('current-user')).toHaveText(OWNER)

  // Sign in with a recovery code.
  await page.getByRole('button', { name: 'Sign out' }).click()
  await passwordStep(page)
  await page.getByRole('button', { name: 'Use a recovery code' }).click()
  const recoveryField = page.getByLabel('Recovery code')
  await expect(recoveryField).toBeFocused()
  await recoveryField.fill(recovery[0]!)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await expect(page.getByTestId('current-user')).toHaveText(OWNER)

  // Disable: password and a code; a recovery code that was used does not do.
  await page.getByRole('button', { name: 'Two-factor login' }).click()
  await expect(dialog).toContainText('Unused recovery codes: 9.')
  await dialog.getByLabel('Current password').fill(PASSWORD)
  await dialog.getByRole('button', { name: 'Use a recovery code' }).click()
  await dialog.getByLabel('Recovery code').fill(recovery[0]!)
  await dialog.getByRole('button', { name: 'Turn off two-factor login' }).click()
  await expect(dialog.getByRole('alert')).toContainText('Invalid code.')
  await dialog.getByLabel('Recovery code').fill(recovery[1]!)
  await dialog.getByRole('button', { name: 'Turn off two-factor login' }).click()
  await expect(dialog).toBeHidden()

  // Enable it again; then the owner loses the device and a superuser resets it.
  await page.getByRole('button', { name: 'Two-factor login' }).click()
  await expect(dialog).toContainText('Two-factor login is off.')
  const again = await enrol(page)
  await dialog.getByLabel('Code', { exact: true }).fill(code(again.secret))
  await dialog.getByRole('button', { name: 'Enable' }).click()
  await dialog.getByRole('button', { name: 'I have saved them' }).click()

  await admin.reload()
  await expect(row).toContainText('On')
  await admin.getByRole('button', { name: `Manage ${OWNER}` }).click()
  await admin.getByRole('button', { name: 'Reset two-factor login' }).click()
  await admin.getByRole('alertdialog').getByRole('button', { name: 'Reset' }).click()
  await expect(admin.getByRole('dialog')).toBeHidden()
  await expect(row).toContainText('Off')
  await adminContext.close()

  // Signed out by the reset, and the password alone is enough again.
  await page.reload()
  await passwordStep(page)
  await expect(page.getByTestId('current-user')).toHaveText(OWNER)
})
