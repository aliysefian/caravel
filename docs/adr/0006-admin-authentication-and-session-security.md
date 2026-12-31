# ADR-0006: Admin authentication, sessions, CSRF, rate limiting

**Status:** Accepted

*Amended 2026-12-31 by [ADR-0029](0029-accounts-on-public-pages.md):* the cookie is `SameSite=Lax`; it was `Strict`.

## Decision
Authentication is always on — there is no unauthenticated admin mode.

| Control | Implementation |
|---|---|
| Credentials | No defaults. Accounts exist only after `createsuperuser` (password from a hidden prompt, or stdin when not a TTY). Username `[A-Za-z0-9_.@+-]{1,150}`; password 12 chars–1024 bytes, ≠ username. |
| Hashing | Argon2id via `argon2` 0.6 defaults, PHC string. Hashing/verification run in `spawn_blocking`. Unknown users get a dummy verification to even out timing. Passwords over 1024 bytes are rejected without hashing. |
| Sessions | 256-bit CSPRNG token in cookie `caravel_admin_session` (`HttpOnly; SameSite=Lax; Path=/admin`, `Secure` when configured). Only the SHA-256 of the token is stored. Idle timeout 2 h, absolute 12 h, enforced server-side; logout deletes the row; deactivating a user invalidates sessions at next request. |
| Lost updates | `If-Match` ETag required on update/delete (ADR-0009). |
| CSRF | Per-session synchronizer token returned by login/session; required in `X-CSRF-Token` on every non-GET request (constant-time compare). Additionally `Origin`, when present, must match `Host` or `trusted_origins`. Login (no session yet) is protected by the `Origin` check, and mandatory `application/json`. |
| Authorization | Extracting `Authed` *is* the check (valid session + active user + CSRF for unsafe methods), so handlers cannot forget it. Superusers are fully privileged; everyone else needs explicit per-model grants (ADR-0010). |
| Rate limiting | (Per-process by default; shared across instances through Redis, ADR-0012.) Login attempts: 5 per username (key truncated to 150 chars so memory is bounded) and 20 per peer IP per 15 minutes, in memory, fail-closed when the key table is full. |
| Input / mass assignment | Server-side validation from metadata; unknown and read-only fields are rejected; per-field allowlists for sort/filter; bodies capped at 1 MiB; 30 s timeout. |
| Errors | Uniform JSON; internal errors carry no detail (logged server-side only). Login failure is one generic 401. |
| Exposure policy | `runserver` binds `127.0.0.1` by default. A non-loopback address is refused unless `--behind-tls-proxy` asserts TLS termination, which also sets `Secure` cookies. The process speaks plain HTTP only. |
| Headers | CSP (`default-src 'self'`, `frame-ancestors 'none'`, …), `nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy`, `Cache-Control: no-store` (static assets set their own caching) on every response from routes using the base layers. |

## Known gaps
See `docs/security.md`.
