# Caravel website

Static Astro + Starlight website for GitHub Pages. Framework documentation in `../docs/` remains the source of truth;
`scripts/sync-docs.mjs` generates the guide, reference, design and project collections. Edit the Newsroom tutorial directly
in `src/content/docs/tutorial/`. Existing page slugs and the `/tutorial/` redirect are preserved.

## Audit and architecture decision

The original site already had Astro 7, Starlight, MDX, Expressive Code, Pagefind, a sitemap, and a working Pages workflow.
It contained eight tutorial pages and 38 synced documents, including 16 architecture decision records. Its standalone
homepage had a separate stylesheet and header, no theme or search controls, and hard-coded project paths. The documentation
had a large mobile contents strip, weak sidebar hierarchy, and visually unrelated callouts. Link checking only understood
`/caravel/` and did not verify fragments. There were no website browser or accessibility tests.

The audit retained the sail logo, real admin and tutorial screenshots, all tutorial steps, edit links, synced content,
Starlight navigation, and the existing GitHub Actions artifact/deployment approach. Source verification covered the blog's
model, REST router and DTOs, CLI scaffolding, model metadata, migrations, permissions, the feature matrix and roadmap.
Outdated claims about relation selectors and Redis limits were corrected without changing the tutorial's working code.

**Decision:** evolve the existing stack. Astro components provide static content; Starlight provides accessible tabs,
code copying, search and documentation navigation. No React runtime, Tailwind migration, shadcn duplication, or animation
library is needed for this website. The admin application's separate React/shadcn stack is unaffected. Astro's supported
unified Markdown processor applies one base-path transformation to existing Markdown links.

## Design system and components

- `src/styles/tokens.css`: shared colors, fonts, spacing, radii, focus color and Starlight variables. Dark is the first-visit
  default; the light preference persists across pages. Inter and JetBrains Mono are local, subset WOFF2 assets.
- `src/components/layout/`: brand, responsive shared header, theme controls, GitHub brand icon and footer. Lucide supplies
  ordinary interface icons; Starlight's existing GitHub icon supplies the brand mark.
- `src/components/marketing/`: homepage sections, features, setup workflow, architecture overview and final CTA.
  `CodeShowcase` imports the actual Rust example with Vite's `?raw`; no copied or invented API declaration is maintained.
- `src/components/docs/`: breadcrumbs, tutorial progress, compact contents popover and metadata. Starlight still owns the
  sidebar, keyboard handling, pagination, heading links and search. Long code and tables scroll within their containers.
- `Checkpoint`, `Why`, and `Philosophy` retain the tutorial's teaching structure with the shared visual treatment.

The architecture overview is a semantic HTML composition diagram, not a complete crate dependency graph. Its caption
states the important REST/admin boundary; the linked architecture reference contains the full details.

## Develop and validate

Use the Node version in `../.nvmrc` (26 in CI).

```sh
npm ci
npm run dev
npm run build
npm run check:links
npx playwright install --with-deps chromium
npm test
npm run test:performance
```

`npm run build` syncs documentation, type-checks Astro/TypeScript and generates static HTML, assets and the search index.
Search requires a build: use `npm run serve:static` and open `http://127.0.0.1:4322/caravel/` to test it locally.
`npm run dev` is intended for authoring, and Starlight displays its normal development search notice there.

Playwright tests six widths (320, 375, 390, 768, 1024, 1440), both themes, WCAG A/AA automated checks, browser errors,
mobile navigation, search results, persisted theme preference, code copying, tabs, tutorial navigation and all documentation
routes at mobile/desktop widths. `scripts/check-links.mjs` verifies every generated local link, fragment and HTML asset URL.
Lighthouse measures mobile and desktop home/tutorial pages and requires at least 90 in each of four categories.
Reports go to `artifacts/lighthouse/`; responsive captures go to `artifacts/responsive/`.

If Chromium is already installed in a restricted environment, set `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` to its executable
for both Playwright and Lighthouse. CI installs Playwright's matching version instead.

## GitHub Pages

`site.config.mjs` is shared by the build, content sync, link checker, static test server and browser tests:

```sh
# Repository project site (the default)
SITE_URL=https://aliysefian.github.io SITE_BASE=/caravel npm run build
SITE_BASE=/caravel npm run check:links

# User/organization site, or a custom domain at its root
SITE_URL=https://example.github.io SITE_BASE=/ npm run build
SITE_URL=https://example.github.io SITE_BASE=/ npm run check:links
SITE_BASE=/ npm test
```

The Pages workflow obtains the real origin and base path from `actions/configure-pages`, tests both deployment and root
builds, uploads the deployment artifact, and publishes with `actions/deploy-pages`. Pull requests validate but do not deploy.
Build triggers include the Rust source used by the homepage. No production Node server or SSR adapter is introduced.

References: [Starlight component overrides](https://starlight.astro.build/reference/overrides/) and
[Astro GitHub Pages deployment](https://docs.astro.build/en/guides/deploy/github/).

## Evidence and limits

Before screenshots are in `artifacts/before/`; selected final captures and measured results are documented in
`artifacts/RESULTS.md`. Automated accessibility checks complement visual review; they do not prove every assistive-technology
interaction. Browser automation currently targets Chromium. The design makes no framework performance or Django
compatibility claims. Caravel remains pre-alpha, with published crates and richer data types explicitly on its roadmap.
