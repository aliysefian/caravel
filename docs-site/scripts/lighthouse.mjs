import lighthouse from 'lighthouse'
import desktopConfig from 'lighthouse/core/config/desktop-config.js'
import { launch } from 'chrome-launcher'
import { spawn } from 'node:child_process'
import { mkdir, writeFile } from 'node:fs/promises'
import { once } from 'node:events'
import { basePath } from '../site.config.mjs'

const server = spawn(process.execPath, ['scripts/serve.mjs'], {
  env: { ...process.env, SITE_PORT: '4323' },
  stdio: ['ignore', 'pipe', 'inherit'],
})
let chrome
try {
  await Promise.race([
    once(server.stdout, 'data'),
    once(server, 'exit').then(() => {
      throw new Error('Static server failed to start')
    }),
  ])
  chrome = await launch({
    chromePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || process.env.CHROME_PATH,
    chromeFlags: ['--headless', '--no-sandbox', '--disable-dev-shm-usage'],
  })
  await mkdir('artifacts/lighthouse', { recursive: true })
  const summary = []
  for (const mode of ['mobile', 'desktop']) {
    for (const [name, path] of [
      ['home', ''],
      ['tutorial', 'tutorial/introduction/'],
    ]) {
      const attempts = []
      for (let attempt = 1; attempt <= 3; attempt++) {
        const result = await lighthouse(
          `http://127.0.0.1:4323${basePath}/${path}`,
          {
            port: chrome.port,
            logLevel: 'error',
            output: ['html', 'json'],
            onlyCategories: ['performance', 'accessibility', 'best-practices', 'seo'],
          },
          mode === 'desktop' ? desktopConfig : undefined,
        )
        const scores = Object.fromEntries(
          Object.entries(result.lhr.categories).map(([key, category]) => [
            key,
            Math.round(category.score * 100),
          ]),
        )
        const report = `${name}-${mode}${attempt === 1 ? '' : `-attempt-${attempt}`}`
        attempts.push({
          scores,
          report,
          cls: result.lhr.audits['cumulative-layout-shift'].numericValue,
          lcp: result.lhr.audits['largest-contentful-paint'].numericValue,
        })
        await writeFile(`artifacts/lighthouse/${report}.html`, result.report[0])
        await writeFile(`artifacts/lighthouse/${report}.json`, result.report[1])
        console.log(name, mode, `attempt ${attempt}`, scores)
        if (Object.values(scores).every((score) => score >= 90)) break
      }
      summary.push({ page: name, mode, ...attempts.at(-1), attempts })
    }
  }
  await writeFile('artifacts/lighthouse/summary.json', JSON.stringify(summary, null, 2) + '\n')
  if (summary.some((run) => Object.values(run.scores).some((score) => score < 90))) {
    console.error(
      'Lighthouse budget missed after three measurements; inspect artifacts/lighthouse/',
    )
    process.exitCode = 1
  }
} finally {
  chrome?.kill()
  server.kill('SIGTERM')
}
