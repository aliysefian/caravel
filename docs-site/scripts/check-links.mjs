// Verifies every internal link and image in the built site (dist/) resolves to a real file.
// usage: node scripts/check-links.mjs   (after `astro build`)
import { readdirSync, readFileSync, existsSync, statSync } from 'node:fs'
import { join, resolve, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'

const dist = resolve(dirname(fileURLToPath(import.meta.url)), '../dist')
const BASE = '/caravel'
const pages = []
;(function walk(d) {
  for (const f of readdirSync(d)) {
    const p = join(d, f)
    statSync(p).isDirectory() ? walk(p) : p.endsWith('.html') && pages.push(p)
  }
})(dist)

const exists = (urlPath) => {
  const rel = urlPath.slice(BASE.length).replace(/^\//, '')
  const target = join(dist, rel)
  return existsSync(target) && statSync(target).isFile() ? true : existsSync(join(target, 'index.html'))
}

let checked = 0
const broken = []
for (const page of pages) {
  const html = readFileSync(page, 'utf8')
  for (const m of html.matchAll(/(?:href|src)="(\/caravel\/[^"#?]*)(?:[#?][^"]*)?"/g)) {
    checked++
    if (!exists(m[1])) broken.push(`${page.slice(dist.length)} -> ${m[1]}`)
  }
}
console.log(`${pages.length} pages, ${checked} internal links/assets checked`)
if (broken.length) {
  console.error('BROKEN:\n' + [...new Set(broken)].join('\n'))
  process.exit(1)
}
console.log('no broken internal links')
