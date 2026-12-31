import { createServer, type Server } from 'node:http'
import { createServer as createMailServer, type Server as MailServer } from 'node:net'
import { expect, test, type Page } from '@playwright/test'
import { createPost, login, PASSWORD } from './helpers'

// Public sign-in pages and password recovery in a real browser: cookies, Origin and Referer as Chromium sends them.

test.describe.configure({ mode: 'serial' })

const NEW_PASSWORD = 'a different long password'
const port = Number(process.env.E2E_PORT ?? '18900')
/** Another site for the browser: `localhost` and `127.0.0.1` have nothing in common. */
let elsewhere: Server
let mailServer: MailServer
const mails: string[] = []

test.beforeAll(async () => {
  elsewhere = createServer((_, res) => {
    res.setHeader('Content-Type', 'text/html')
    res.end(`<a href="http://127.0.0.1:${port}/">to the blog</a>
      <form method="post" action="http://127.0.0.1:${port}/accounts/sign-out"><button>prank</button></form>`)
  })
  await new Promise<void>((done) => elsewhere.listen(0, '127.0.0.1', done))

  // Just enough SMTP for one message per connection.
  mailServer = createMailServer((socket) => {
    let data = ''
    let body = false
    socket.write('220 test ESMTP\r\n')
    socket.on('data', (chunk) => {
      data += chunk.toString()
      if (body) {
        if (!data.endsWith('\r\n.\r\n')) return
        // Quoted-printable: soft line breaks, then `=3D`.
        mails.push(data.replace(/=\r\n/g, '').replace(/=([0-9A-F]{2})/g, (_, hex: string) => String.fromCharCode(parseInt(hex, 16))))
        body = false
        data = ''
        socket.write('250 ok\r\n')
        return
      }
      while (data.includes('\r\n')) {
        const line = data.slice(0, data.indexOf('\r\n'))
        data = data.slice(line.length + 2)
        if (/^DATA/i.test(line)) { body = true; socket.write('354 go on\r\n') }
        else if (/^QUIT/i.test(line)) socket.end('221 bye\r\n')
        else socket.write('250 ok\r\n')
      }
    })
    socket.on('error', () => {})
  })
  await new Promise<void>((done) => mailServer.listen(port + 1, '127.0.0.1', done))
})

test.afterAll(() => { elsewhere.close(); mailServer.close() })

async function signIn(page: Page, password: string) {
  await page.getByLabel('Username').fill('e2e-reader')
  await page.getByLabel('Password').fill(password)
  await page.getByRole('button', { name: 'Sign in' }).click()
}

const signedIn = (page: Page) => page.getByText('Signed in as e2e-reader')

test('a reader without admin access signs in, arrives from another site signed in, and signs out', async ({ page }) => {
  await page.goto('/')
  await page.getByRole('link', { name: 'Sign in' }).click()
  await signIn(page, 'not the right password')
  await expect(page.getByRole('alert')).toHaveText('The username or the password is not correct.')
  await expect(page.getByLabel('Username')).toHaveValue('e2e-reader')
  await signIn(page, PASSWORD)
  await expect(signedIn(page)).toBeVisible()

  const address = elsewhere.address()
  const other = `http://localhost:${typeof address === 'object' && address ? address.port : 0}/`
  // The link carries the session (SameSite=Lax) ...
  await page.goto(other)
  await page.getByRole('link', { name: 'to the blog' }).click()
  await expect(signedIn(page)).toBeVisible()
  // ... and a form posted from there does not work.
  await page.goto(other)
  const [refused] = await Promise.all([page.waitForResponse(/sign-out/), page.getByRole('button', { name: 'prank' }).click()])
  expect(refused.status()).toBe(403)
  await page.goto('/')
  await expect(signedIn(page)).toBeVisible()

  await page.getByRole('button', { name: 'Sign out' }).click()
  await expect(page.getByRole('link', { name: 'Sign in' })).toBeVisible()
  expect((await page.context().cookies()).filter((c) => c.name === 'caravel_admin_session')).toEqual([])
})

test('the first form after a link from another site is accepted', async ({ page, browser }) => {
  const title = 'Linked from elsewhere'
  const admin = await browser.newPage()
  await login(admin)
  await createPost(admin, title, 'x', true)
  await admin.close()

  await page.goto('/accounts/sign-in')
  await signIn(page, PASSWORD)
  const address = elsewhere.address()
  await page.goto(`http://localhost:${typeof address === 'object' && address ? address.port : 0}/`)
  await page.getByRole('link', { name: 'to the blog' }).click()
  await page.getByRole('link', { name: title }).click()
  await page.getByRole('textbox', { name: 'Comment' }).fill('straight from another site')
  await page.getByRole('button', { name: 'Send comment' }).click()
  await expect(page.getByText('straight from another site')).toBeVisible()
  await expect(page.getByText('(signed in)')).toBeVisible()
})

test('a forgotten password is replaced with a link from a mail', async ({ page }) => {
  await page.goto('/accounts/sign-in')
  await page.getByRole('link', { name: 'Forgot your password?' }).click()
  await page.getByLabel('Email address').fill('nobody@example.com')
  await page.getByRole('button', { name: 'Send me a link' }).click()
  const answer = await page.getByRole('status').textContent()
  await page.getByLabel('Email address').fill('Reader@example.com')
  await page.getByRole('button', { name: 'Send me a link' }).click()
  await expect(page.getByRole('status')).toHaveText(answer!.trim())
  await expect.poll(() => mails.length).toBe(1)
  expect(mails[0]).toContain('To: reader@example.com')
  const link = /http:\/\/127\.0\.0\.1:\d+\/accounts\/reset-password\?token=\S+/.exec(mails[0])![0]

  const referers: (string | undefined)[] = []
  page.on('request', (r) => { if (!r.isNavigationRequest()) referers.push(r.headers()['referer']) })
  await page.goto(link)
  expect(referers.join()).not.toContain('token')
  await page.getByLabel('New password', { exact: true }).fill(NEW_PASSWORD)
  await page.getByLabel('New password again').fill('something else entirely')
  await page.getByRole('button', { name: 'Set new password' }).click()
  await expect(page.getByLabel('New password again')).toHaveAttribute('aria-invalid', 'true')
  await page.getByLabel('New password', { exact: true }).fill(NEW_PASSWORD)
  await page.getByLabel('New password again').fill(NEW_PASSWORD)
  await page.getByRole('button', { name: 'Set new password' }).click()
  await expect(page.getByRole('status')).toHaveText('Your password was changed. Sign in with the new one.')
  await signIn(page, NEW_PASSWORD)
  await expect(signedIn(page)).toBeVisible()

  await page.context().clearCookies()
  await page.goto(link)
  await page.getByLabel('New password', { exact: true }).fill(NEW_PASSWORD)
  await page.getByLabel('New password again').fill(NEW_PASSWORD)
  await page.getByRole('button', { name: 'Set new password' }).click()
  await expect(page.getByRole('alert')).toContainText('This link does not work')
})

test('staff set their own address with their password, superusers those of others', async ({ page }) => {
  await login(page)
  await page.getByRole('button', { name: 'Email address' }).click()
  const own = page.getByRole('dialog')
  await own.getByLabel('Email').fill('Admin@example.com')
  await own.getByLabel('Current password').fill('not my password')
  await own.getByRole('button', { name: 'Save' }).click()
  await expect(own.getByRole('alert')).toContainText('Current password is incorrect.')
  await own.getByLabel('Current password').fill(PASSWORD)
  await own.getByRole('button', { name: 'Save' }).click()
  await expect(own).toBeHidden()
  await page.getByRole('button', { name: 'Email address' }).click()
  await expect(page.getByRole('dialog').getByLabel('Email')).toHaveValue('admin@example.com')
  await page.keyboard.press('Escape')

  await page.getByRole('button', { name: 'Users' }).click()
  await page.getByRole('button', { name: 'Manage e2e-reader' }).click()
  const manage = page.getByRole('dialog')
  await expect(manage.getByLabel('Email')).toHaveValue('reader@example.com')
  await manage.getByLabel('Email').fill('admin@example.com')
  await manage.getByRole('button', { name: 'Save account' }).click()
  await expect(manage.getByRole('alert')).toContainText('another account has that email address')
})
