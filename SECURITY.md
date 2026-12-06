# Security policy

Caravel is pre-alpha software. It has **not** been independently audited or penetration-tested. Read
[docs/security.md](docs/security.md) for the implemented controls and their known limitations before exposing an
instance to anyone you do not trust.

## Supported versions

There are no releases yet. Only the `main` branch receives fixes.

## Reporting a vulnerability

Please do **not** open a public issue for security problems.

Use GitHub's private vulnerability reporting on this repository: **Security → Report a vulnerability**.
(The repository owner must enable it once under *Settings → Code security → Private vulnerability reporting*.)

Include: the affected endpoint or component, steps to reproduce, the impact you believe it has, and whether you
have a suggested fix. You will get an acknowledgement when the report is read; there is no formal response-time
commitment at this stage of the project.

## Scope

In scope: anything in this repository — the framework crates, the admin API and UI, the CLI, the example blog, the
build and CI configuration.

Out of scope: the benchmark harness and its Django/raw-Axum comparison targets (they are measurement tools, not
deployable software), and vulnerabilities in upstream dependencies that are not exploitable through Caravel
(report those upstream; a dependency bump is still welcome as a pull request).

## Deployment baseline

The server speaks plain HTTP and binds to `127.0.0.1` by default. Running it on a non-loopback address requires
`--behind-tls-proxy`, which asserts that a TLS-terminating reverse proxy sits in front. See
[docs/deployment.md](docs/deployment.md).
