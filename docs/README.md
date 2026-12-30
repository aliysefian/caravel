# Caravel documentation

| Document | What it answers |
|---|---|
| [Tutorial](https://aliysefian.github.io/caravel/tutorial/introduction/) | A step-by-step walkthrough that builds a small app (sources in [`docs-site/`](../docs-site/src/content/docs/tutorial/introduction.mdx)) |
| [features.md](features.md) | What exists, what is partial, what is only planned — with the test that proves each item |
| [requirements.md](requirements.md) | What you need to build, run, develop and deploy Caravel |
| [architecture.md](architecture.md) | How the crates fit together and how a request flows |
| [models.md](models.md) | Declaring models: `#[admin(...)]` attribute reference |
| [migrations.md](migrations.md) | Generate, review, register, test and apply explicit migration files |
| [rest-tutorial.md](rest-tutorial.md) | Start here: build a REST API step by step, with every file path and `curl` calls |
| [rest-framework.md](rest-framework.md) | The REST framework: DTOs, views, ViewSets, router, actions, pagination/filtering — and what is not implemented |
| [rest-security.md](rest-security.md) | REST authentication, CSRF, permission policies, scoping, concurrency, audit |
| [rest-openapi.md](rest-openapi.md) | REST OpenAPI document and embedded Swagger UI: configuration, access, export, validation |
| [rest-errors.md](rest-errors.md) | REST error reference (RFC 9457 Problem Details) |
| [api.md](api.md) | Admin HTTP API reference: endpoints, parameters, headers, status codes |
| [cli.md](cli.md) | Command-line reference for `caravel` and project binaries |
| [configuration.md](configuration.md) | `AdminConfig`, flags, environment variables, build-time switches |
| [production.md](production.md) | PostgreSQL, Redis (shared login limits) and background workers |
| [web.md](web.md) | HTML pages and forms outside the admin: templates, CSRF, field errors |
| [media.md](media.md) | Files and images: fields, media directory, upload through REST and the admin, publishing |
| [settings.md](settings.md) | Your application's own settings: file, environment, validation, secrets |
| [email.md](email.md) | Sending email: messages, SMTP with TLS, limits, errors, testing |
| [cache.md](cache.md) | Application cache: keys, lifetimes, in-memory and Redis backends, behaviour in an outage |
| [deployment.md](deployment.md) | Running it for real: TLS proxy, systemd, backups, upgrades |
| [development.md](development.md) | Toolchains, reproducible build, every test suite |
| [blog-example.md](blog-example.md) | The example application, file by file |
| [security.md](security.md) | Implemented controls, their tests, and the honest list of gaps |
| [known-issues.md](known-issues.md) | Architectural risks, behavioural limits, housekeeping |
| [roadmap.md](roadmap.md) | Milestones and what each one needs |
| [tasks.md](tasks.md) | The task backlog behind the roadmap: IDs, priorities, acceptance criteria, blocking decisions |
| [adr/](adr/README.md) | Architecture Decision Records |
| [../bench/README.md](../bench/README.md) | Benchmark harness and fairness rules |

Project-level: [README](../README.md) · [CONTRIBUTING](../CONTRIBUTING.md) · [SECURITY](../SECURITY.md) ·
[CHANGELOG](../CHANGELOG.md) · [AGENTS](../AGENTS.md)
