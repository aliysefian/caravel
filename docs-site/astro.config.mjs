// @ts-check
import { defineConfig } from 'astro/config'
import starlight from '@astrojs/starlight'
import { site, basePath, repo, withBase } from './site.config.mjs'
import remarkBase from './scripts/remark-base.mjs'
import { unified } from '@astrojs/markdown-remark'

export default defineConfig({
  // GitHub Pages project site: https://aliysefian.github.io/caravel/
  site,
  base: basePath || '/',
  output: 'static',
  markdown: { processor: unified({ remarkPlugins: [remarkBase] }) },
  trailingSlash: 'always',
  // Old addresses from the first (mdBook) site keep working.
  redirects: {
    '/tutorial/': withBase('tutorial/introduction/'),
    '/tutorial/07-next/': withBase('tutorial/08-next/'),
  },
  integrations: [
    starlight({
      title: 'Caravel',
      description:
        'A Rust framework with a batteries-included, model-driven admin. Tutorial, guides and reference.',
      social: [{ icon: 'github', label: 'GitHub', href: repo }],
      editLink: { baseUrl: `${repo}/edit/main/docs-site/` },
      customCss: ['./src/styles/custom.css'],
      components: {
        Header: './src/components/layout/SiteHeader.astro',
        Head: './src/components/docs/Head.astro',
        ThemeProvider: './src/components/layout/ThemeProvider.astro',
        ThemeSelect: './src/components/layout/ThemeToggle.astro',
        MobileMenuFooter: './src/components/layout/MobileMenuFooter.astro',
        PageTitle: './src/components/docs/PageTitle.astro',
        MobileTableOfContents: './src/components/docs/DocsToolbar.astro',
      },
      // Right-hand "On this page": h2 and h3.
      tableOfContents: { minHeadingLevel: 2, maxHeadingLevel: 3 },
      pagination: true,
      lastUpdated: false,
      expressiveCode: {
        // Uses the site's light/dark themes; frames show file names, terminals show commands.
        themes: ['github-dark', 'github-light'],
        styleOverrides: {
          borderRadius: '6px',
          codeFontSize: '0.8125rem',
          codeFontFamily: 'JetBrains Mono Variable, monospace',
        },
      },
      sidebar: [
        {
          label: 'Getting started',
          items: [
            { slug: 'tutorial/introduction' },
            { slug: 'tutorial/01-install' },
            { slug: 'tutorial/02-project' },
            { slug: 'tutorial/03-models' },
            { slug: 'tutorial/04-admin' },
            { slug: 'tutorial/05-roles' },
            { slug: 'tutorial/06-api' },
            { slug: 'tutorial/07-files' },
            { slug: 'tutorial/08-next' },
          ],
        },
        {
          label: 'How-to guides',
          collapsed: true,
          items: [
            { slug: 'guides/requirements' },
            { slug: 'guides/production' },
            { slug: 'guides/deployment' },
            { slug: 'guides/development' },
            { slug: 'guides/migrations' },
            { slug: 'guides/rest-tutorial' },
            { slug: 'guides/rest-framework' },
            { slug: 'guides/web' },
            { slug: 'guides/media' },
            { slug: 'guides/blog-example' },
            { slug: 'guides/benchmarks' },
          ],
        },
        {
          label: 'API & model reference',
          collapsed: true,
          items: [
            { slug: 'reference/models' },
            { slug: 'reference/api' },
            { slug: 'reference/rest-security' },
            { slug: 'reference/rest-openapi' },
            { slug: 'reference/rest-errors' },
            { slug: 'reference/cli' },
            { slug: 'reference/configuration' },
            { slug: 'reference/settings' },
            { slug: 'reference/email' },
            { slug: 'reference/cache' },
          ],
        },
        {
          label: 'Architecture & concepts',
          collapsed: true,
          items: [
            { slug: 'design/architecture' },
            { slug: 'design/adr' },
            {
              label: 'Decision records',
              collapsed: true,
              items: [{ autogenerate: { directory: 'design/adr-records' } }],
            },
          ],
        },
        {
          label: 'Project',
          collapsed: true,
          items: [
            { slug: 'project/features' },
            { slug: 'project/roadmap' },
            { slug: 'project/tasks' },
            { slug: 'project/security' },
            { slug: 'project/known-issues' },
            { slug: 'project/changelog' },
            { slug: 'project/contributing' },
          ],
        },
      ],
    }),
  ],
})
