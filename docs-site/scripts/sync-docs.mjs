// Copies the repository's Markdown docs (docs/, ADRs, CHANGELOG, CONTRIBUTING, bench/README) into the
// Starlight content tree, so docs/ stays the single source of truth. Generated files are gitignored.
//
// For every file: adds the frontmatter Starlight needs (title taken from the H1, an edit link back to
// the real source), drops the H1 (Starlight renders the title), and rewrites relative links: links to
// other synced files become site links, everything else becomes a link to the file on GitHub.
import { readFileSync, writeFileSync, mkdirSync, readdirSync, rmSync, existsSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { basePath as BASE } from '../site.config.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const repo = resolve(here, '../..')
const out = resolve(here, '../src/content/docs')
const GH = 'https://github.com/aliysefian/caravel'

/** [source path relative to repo, destination slug under the site] */
const files = [
  ['docs/requirements.md', 'guides/requirements'],
  ['docs/production.md', 'guides/production'],
  ['docs/deployment.md', 'guides/deployment'],
  ['docs/development.md', 'guides/development'],
  ['docs/blog-example.md', 'guides/blog-example'],
  ['bench/README.md', 'guides/benchmarks'],
  ['docs/models.md', 'reference/models'],
  ['docs/migrations.md', 'guides/migrations'],
  ['docs/rest-tutorial.md', 'guides/rest-tutorial'],
  ['docs/rest-framework.md', 'guides/rest-framework'],
  ['docs/web.md', 'guides/web'],
  ['docs/media.md', 'guides/media'],
  ['docs/rest-security.md', 'reference/rest-security'],
  ['docs/rest-openapi.md', 'reference/rest-openapi'],
  ['docs/rest-errors.md', 'reference/rest-errors'],
  ['docs/api.md', 'reference/api'],
  ['docs/cli.md', 'reference/cli'],
  ['docs/configuration.md', 'reference/configuration'],
  ['docs/settings.md', 'reference/settings'],
  ['docs/email.md', 'reference/email'],
  ['docs/cache.md', 'reference/cache'],
  ['docs/architecture.md', 'design/architecture'],
  ['docs/adr/README.md', 'design/adr'],
  ...readdirSync(join(repo, 'docs/adr'))
    .filter((f) => /^\d{4}-.*\.md$/.test(f))
    .map((f) => [`docs/adr/${f}`, `design/adr-records/${f.replace(/\.md$/, '')}`]),
  ['docs/features.md', 'project/features'],
  ['docs/roadmap.md', 'project/roadmap'],
  ['docs/tasks.md', 'project/tasks'],
  ['docs/security.md', 'project/security'],
  ['docs/known-issues.md', 'project/known-issues'],
  ['CHANGELOG.md', 'project/changelog'],
  ['CONTRIBUTING.md', 'project/contributing'],
]

const bySource = new Map(files.map(([src, slug]) => [resolve(repo, src), slug]))

// Start clean so deleted docs do not linger.
for (const dir of ['guides', 'reference', 'design', 'project'])
  rmSync(join(out, dir), { recursive: true, force: true })

function rewriteLinks(text, srcAbs) {
  // Markdown links/images: ](target) — skip absolute URLs, anchors, mailto.
  return text.replace(/\]\(([^)\s]+)\)/g, (whole, target) => {
    if (/^(https?:|mailto:|#)/.test(target)) return whole
    if (target.startsWith('/caravel/')) return `](${BASE}${target.slice('/caravel'.length)})`
    const [pathPart, hash = ''] = target.split('#')
    const abs = resolve(dirname(srcAbs), pathPart)
    const slug = bySource.get(abs)
    if (slug) return `](${BASE}/${slug}/${hash ? '#' + hash : ''})`
    const rel = relative(repo, abs).split('\\').join('/')
    if (rel.startsWith('..')) return whole
    const kind = existsSync(abs) && !/\.[a-z0-9]+$/i.test(rel) ? 'tree' : 'blob'
    return `](${GH}/${kind}/main/${rel}${hash ? '#' + hash : ''})`
  })
}

for (const [src, slug] of files) {
  const srcAbs = resolve(repo, src)
  let text = readFileSync(srcAbs, 'utf8')
  const h1 = text.match(/^#\s+(.+)$/m)
  const title = (h1 ? h1[1] : slug).replace(/`/g, '').replace(/"/g, '\\"')
  if (h1) text = text.replace(h1[0], '').replace(/^\n+/, '')
  // `rust,ignore` speaks to rustdoc; the highlighter only knows `rust`.
  text = text.replace(/^```rust,[a-z_,]+$/gm, '```rust')
  // MDX-unsafe characters are not an issue: these stay plain .md.
  const front = [
    '---',
    `title: "${title}"`,
    `editUrl: ${GH}/edit/main/${src}`,
    '---',
    '',
    `{/* Generated from ${src} by scripts/sync-docs.mjs — edit the source, not this file. */}`,
  ]
  // Plain .md has no JSX comments; use an HTML comment.
  front[front.length - 1] =
    `<!-- Generated from ${src} by scripts/sync-docs.mjs — edit the source, not this file. -->`
  const dest = join(out, `${slug}.md`)
  mkdirSync(dirname(dest), { recursive: true })
  writeFileSync(dest, front.join('\n') + '\n\n' + rewriteLinks(text, srcAbs))
}
console.log(`synced ${files.length} documents`)
