// Validate the built output, including fragments, images and non-root deployment paths.
import { readdirSync, readFileSync, existsSync, statSync } from 'node:fs'
import { join, resolve, relative } from 'node:path'
import { load } from 'cheerio'
import { basePath, site } from '../site.config.mjs'

const dist = resolve('dist')
const pages = []
function walk(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name)
    if (entry.isDirectory()) walk(path)
    else if (entry.name.endsWith('.html')) pages.push(path)
  }
}
walk(dist)
const parsed = new Map(pages.map((path) => [path, load(readFileSync(path, 'utf8'))]))
const broken = new Set()
let checked = 0

for (const [page, $] of parsed) {
  const pageUrl = new URL(basePath + '/' + relative(dist, page).replace(/index.html$/, ''), site)
  const targets = []
  $('[href], [src]').each((_, element) => {
    const node = $(element)
    for (const attr of ['href', 'src']) if (node.attr(attr)) targets.push(node.attr(attr))
  })
  $('[srcset]').each((_, element) => {
    targets.push(
      ...$(element)
        .attr('srcset')
        .split(',')
        .map((part) => part.trim().split(/\s+/)[0]),
    )
  })
  for (const target of targets) {
    if (/^(mailto:|tel:|data:|javascript:)/i.test(target)) continue
    const url = new URL(target, pageUrl)
    if (url.origin !== new URL(site).origin) continue
    checked++
    if (basePath && !url.pathname.startsWith(basePath + '/') && url.pathname !== basePath) {
      broken.add(relative(dist, page) + ' -> outside base: ' + target)
      continue
    }
    const pathname = decodeURIComponent(url.pathname.slice(basePath.length)).replace(/^\//, '')
    let file = resolve(dist, pathname)
    if (file !== dist && !file.startsWith(dist + '/')) {
      broken.add(relative(dist, page) + ' -> invalid path: ' + target)
      continue
    }
    if (existsSync(file) && statSync(file).isDirectory()) file = join(file, 'index.html')
    if (!existsSync(file)) {
      broken.add(relative(dist, page) + ' -> missing: ' + target)
    } else if (url.hash && parsed.has(file)) {
      const id = decodeURIComponent(url.hash.slice(1))
      const found = parsed
        .get(file)('[id], a[name]')
        .toArray()
        .some((el) => el.attribs.id === id || el.attribs.name === id)
      if (!found) broken.add(relative(dist, page) + ' -> missing anchor: ' + target)
    }
  }
}
console.log(
  pages.length + ' pages, ' + checked + ' local links and assets checked at ' + (basePath || '/'),
)
if (broken.size) {
  console.error([...broken].join('\n'))
  process.exitCode = 1
} else console.log('No broken internal links or fragments.')
