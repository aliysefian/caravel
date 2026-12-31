# ADR-0029: Accounts on public pages and password recovery by email

**Status:** Accepted (2026-12-31, at the maintainer's decision: `SameSite=Lax`, and an optional email address on accounts).
Tasks M5-13 and M5-14. Amends the cookie rows of ADR-0006 and ADR-0015, and the "Recovery" part of ADR-0021. No new crate.

## Context

Accounts without `is_staff` could sign in only through the admin's API, and could not sign out, because every admin route answers
them 403. With `SameSite=Strict`, someone who arrived through a link on another site was shown a page as anonymous, and a form
sent from it was refused. A forgotten password always needed a superuser or shell access, because accounts had no email address.

## Decision

### The session cookie is `SameSite=Lax`

Browsers then send it when a link leads here from another site, but not with another site's forms, scripts, frames or images. It
is one attribute for one cookie; a second cookie for public pages would mean two sessions per person.

`Strict` was a second line of defence, not the first. It stays safe without it because:

* no `GET` or `HEAD` changes anything, in the admin, REST or the pages;
* every unsafe request with a session needs the session's CSRF token, and an `Origin` that is this host or trusted;
* signing in, which has no session yet, is refused when `Origin` or `Sec-Fetch-Site` names another site.

An application with a `GET` route that changes something loses protection it had by accident. That is a bug to fix there.

### `Accounts`, a trait in `caravel-http`

`caravel-web` renders the pages (`AccountPages`), the admin's accounts implement the trait (`AdminSite::accounts()`), and neither
crate depends on the other, as with `Authenticator`. Behind it run the same functions as behind the admin's JSON API: the same two
steps for two-factor login, **the same attempt budgets** (guessing on both surfaces does not double the attempts), the same audit
events. The application writes the templates, and a missing one is an error at start-up. The cookie path must be `/`, which is
checked at start-up as well.

After signing in, `next` is followed only if it is a path on this site.

### The email address

* Optional, one owner per address, compared without regard to ASCII case. Its only use is password recovery; nobody signs in with it.
* **Not verified.** Superusers, the command line, or the owner set it. A wrong address means a mail to a stranger that opens
  the account, so whoever sets it must check it. Public registration does not exist, and would need verification first.
* Changing the own address needs the current password. Otherwise a stolen session could be turned into the account: set an
  address, ask for a link, choose a password.
* A change of the address or the password ends the links that were already sent.

### Recovery

* The link is made from a configured public URL (`https`, or `http` for this machine only), never from the request: the `Host`
  header belongs to whoever sends the request, and the link is a credential.
* **The answer does not tell whether an account exists.** Everything that depends on the address happens after the answer, so
  neither its text nor its duration differs. The limits count unknown addresses too: per peer, and per address so that a
  mailbox cannot be flooded.
* The token is the one of M4-07: 256 bits, stored hashed, one hour, one use. Asking for another link does **not** end earlier
  ones, unlike a token issued by an administrator; otherwise a stranger who knows the address could keep the owner's link from working.
  Using one ends all of them.
* A link sets a password and signs nobody in, so two-factor login still asks for its code.
* The token is in the address of one page. That page sends no path in `Referer` and is not cached, and the trace span of
  the base layers has no query string.

## Consequences

* The mail is sent by the process that took the request, four at a time, without a queue: a server that stops loses mails that were not sent.
  The person asks again. `caravel-tasks` would make it durable, but needs Redis, which recovery should not.
* Existing sessions keep a `Strict` cookie until the next sign-in.
* The limit per peer is one budget for all visitors behind a reverse proxy, as for the login.
* An address in use is reported to the person who sets it for their own account, so staff can test whether an address is taken.
* The text of the mail is fixed and English.

## Rejected

* **A second `Lax` cookie that only says "someone is signed in here".** Keeps `Strict`, but the first page after a link still shows
  another state than the second, and there are two lifetimes to keep in step.
* **Signing in with the email address.** Two names for one account make the per-account limit and the audit log ambiguous.
* **Building the link from `Host` or `X-Forwarded-Host`.** The classic way to have a reset link sent to an attacker's server.
* **Answering "no such account".** Friendlier, and it lets anyone test a list of addresses.
* **Signing in directly through the link.** It would bypass the second factor, and mail scanners open links.
