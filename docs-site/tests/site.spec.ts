import { test, expect } from '@playwright/test'
import AxeBuilder from '@axe-core/playwright'
import { basePath } from '../site.config.mjs'
import { readdirSync } from 'node:fs'

const widths = [320, 375, 390, 768, 1024, 1440]
const pages = [
  ['home', ''],
  ['tutorial', 'tutorial/introduction/'],
  ['models', 'tutorial/03-models/'],
] as const

for (const theme of ['dark', 'light']) {
  for (const width of widths) {
    test(`${theme} layout at ${width}px`, async ({ page }) => {
      await page.setViewportSize({ width, height: 900 })
      const errors: string[] = []
      page.on('pageerror', (error) => errors.push(error.message))
      await page.addInitScript((value) => localStorage.setItem('starlight-theme', value), theme)
      for (const [name, path] of pages) {
        await page.goto(path || './')
        await page.evaluate(() => document.fonts.ready)
        await expect(page.locator('h1')).toHaveCount(1)
        expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
          true,
        )
        await expect(page.locator('header.header')).toHaveCSS(
          'height',
          width < 800 ? '56px' : '64px',
        )
        const heading = page.locator('h1')
        expect((await heading.boundingBox())!.y).toBeGreaterThanOrEqual(width < 800 ? 56 : 64)
        await page.screenshot({
          path: `artifacts/responsive/${name}-${theme}-${width}.png`,
          fullPage: true,
        })
      }
      expect(errors).toEqual([])
    })
  }
  for (const [name, path] of pages) {
    test(`${name} accessibility in ${theme}`, async ({ page }) => {
      await page.addInitScript((value) => localStorage.setItem('starlight-theme', value), theme)
      await page.goto(path || './')
      const results = await new AxeBuilder({ page })
        .withTags(['wcag2a', 'wcag2aa', 'wcag21aa'])
        .analyze()
      expect(results.violations).toEqual([])
    })
  }
}

test('theme persists between marketing and docs', async ({ page }) => {
  await page.goto('./')
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark')
  await page.getByRole('button', { name: 'Switch to light theme' }).click()
  await page.getByRole('link', { name: 'Get started', exact: true }).click()
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light')
  await page.reload()
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light')
})

for (const width of [375, 1440]) {
  test(`all documentation routes remain readable at ${width}px`, async ({ page }) => {
    test.setTimeout(120_000)
    await page.setViewportSize({ width, height: 900 })
    const routes = readdirSync('dist', { recursive: true }).filter(
      (file): file is string =>
        typeof file === 'string' && file.endsWith('/index.html') && file !== 'tutorial/index.html',
    )
    for (const route of routes) {
      const response = await page.goto(route.replace(/index.html$/, ''))
      expect(response?.status(), route).toBe(200)
      await expect(page.locator('h1'), route).toHaveCount(1)
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
        route,
      ).toBe(true)
    }
  })
}

test('mobile menus and article contents work with keyboard', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 })
  await page.goto('./')
  await page.getByRole('button', { name: 'Open navigation' }).click()
  await expect(page.locator('#site-navigation')).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(page.locator('#site-navigation')).not.toBeVisible()
  await page.getByRole('button', { name: 'Open navigation' }).click()
  await page
    .getByRole('navigation', { name: 'Mobile navigation' })
    .getByRole('link', { name: 'Documentation' })
    .click()
  await page.locator('.sl-menu-button').click()
  await expect(page.locator('#starlight__sidebar')).toBeVisible()
  await page
    .locator('#starlight__sidebar')
    .getByRole('link', { name: 'Part 1: Install', exact: true })
    .click()
  await expect(page.locator('h1')).toHaveText('Part 1: Install')
  await page.locator('.docs-toolbar summary').click()
  await page
    .locator('.docs-toolbar')
    .getByRole('link', { name: 'Get the code and build it' })
    .click()
  await expect(page).toHaveURL(/#get-the-code-and-build-it$/)
  await expect(page.locator('.docs-toolbar details')).not.toHaveAttribute('open', '')
})

test('search finds tutorial content under the deployment base', async ({ page }) => {
  await page.goto('./')
  await page.locator('[data-open-modal]').click()
  const search = page
    .getByRole('dialog', { name: 'Search', exact: true })
    .getByRole('textbox', { name: 'Search', exact: true })
  await expect(search).toBeVisible()
  await search.fill('Newsroom')
  const result = page.locator('.pagefind-ui__result-link').first()
  await expect(result).toBeVisible()
  expect(await result.getAttribute('href')).toContain(basePath + '/')
  await result.click()
  await expect(page.locator('h1')).toBeVisible()
})

test('code tabs support keyboard navigation and copy actual source', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'])
  await page.goto('./')
  await page.getByRole('tab', { name: 'post.rs', exact: true }).focus()
  await page.keyboard.press('ArrowRight')
  await expect(page.getByRole('tab', { name: 'rest/urls.rs', exact: true })).toHaveAttribute(
    'aria-selected',
    'true',
  )
  const panel = page
    .getByRole('tabpanel')
    .filter({ has: page.locator('pre', { hasText: 'RestRouter' }) })
  await panel.locator('.copy button').click()
  await expect
    .poll(() => page.evaluate(() => navigator.clipboard.readText()))
    .toContain('RestRouter::new()')
  await page.goto('tutorial/01-install/')
  await page.locator('.expressive-code .copy button').first().click()
  await expect
    .poll(() => page.evaluate(() => navigator.clipboard.readText()))
    .toContain('rustc --version')
})

test('documentation retains anchors, edit links, and previous/next navigation', async ({
  page,
}) => {
  await page.goto('tutorial/03-models/')
  await expect(page.locator('a[rel="prev"]')).toBeVisible()
  await expect(page.locator('a[rel="next"]')).toBeVisible()
  await expect(page.locator('a[href*="github.com/aliysefian/caravel/edit/main/"]')).toBeVisible()
  await expect(page.locator('link[rel="canonical"]')).toHaveAttribute(
    'href',
    new RegExp(basePath + '/tutorial/03-models/$'),
  )
  await page.goto('tutorial/')
  await expect(page).toHaveURL(/tutorial\/introduction\/$/)
})
