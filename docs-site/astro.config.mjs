// @ts-check
import { defineConfig } from 'astro/config'
import starlight from '@astrojs/starlight'

const repo = 'https://github.com/aliysefian/caravel'

export default defineConfig({
  // GitHub Pages project site: https://aliysefian.github.io/caravel/
  site: 'https://aliysefian.github.io',
  base: '/caravel',
  trailingSlash: 'always',
  // Old addresses from the first (mdBook) site keep working.
  redirects: { '/tutorial/': '/caravel/tutorial/introduction/' },
  integrations: [
    starlight({
      title: 'Caravel',
      description: 'A Rust framework with a batteries-included, model-driven admin. Tutorial, guides and reference.',
      social: [{ icon: 'github', label: 'GitHub', href: repo }],
      editLink: { baseUrl: `${repo}/edit/main/docs-site/` },
      customCss: ['./src/styles/custom.css'],
      // Right-hand "On this page": h2 and h3.
      tableOfContents: { minHeadingLevel: 2, maxHeadingLevel: 3 },
      pagination: true,
      lastUpdated: false,
      expressiveCode: {
        // Uses the site's light/dark themes; frames show file names, terminals show commands.
        styleOverrides: { borderRadius: '4px', codeFontSize: '0.85rem' },
      },
      sidebar: [
        {
          label: 'Tutorial',
          items: [
            { slug: 'tutorial/introduction' },
            { slug: 'tutorial/01-install' },
            { slug: 'tutorial/02-project' },
            { slug: 'tutorial/03-models' },
            { slug: 'tutorial/04-admin' },
            { slug: 'tutorial/05-roles' },
            { slug: 'tutorial/06-api' },
            { slug: 'tutorial/07-next' },
          ],
        },
        {
          label: 'Guides',
          collapsed: true,
          items: [
            { slug: 'guides/requirements' },
            { slug: 'guides/production' },
            { slug: 'guides/deployment' },
            { slug: 'guides/development' },
            { slug: 'guides/rest-framework' },
            { slug: 'guides/blog-example' },
            { slug: 'guides/benchmarks' },
          ],
        },
        {
          label: 'Reference',
          collapsed: true,
          items: [
            { slug: 'reference/models' },
            { slug: 'reference/api' },
            { slug: 'reference/rest-security' },
            { slug: 'reference/rest-openapi' },
            { slug: 'reference/rest-errors' },
            { slug: 'reference/cli' },
            { slug: 'reference/configuration' },
          ],
        },
        {
          label: 'Design',
          collapsed: true,
          items: [{ slug: 'design/architecture' }, { slug: 'design/adr' }, { label: 'Decision records', collapsed: true, items: [{ autogenerate: { directory: 'design/adr-records' } }] }],
        },
        {
          label: 'Project',
          collapsed: true,
          items: [
            { slug: 'project/features' },
            { slug: 'project/roadmap' },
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
