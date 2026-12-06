# Part 7: Where to go next

You have created a project, added a model, managed data in a browser, delegated limited
access, and used the API. That is the whole shape of Caravel.

## Put it somewhere

The server speaks plain HTTP and binds to your own machine. To share it, put a TLS proxy in
front (nginx, Caddy, a cloud load balancer) and start with `--behind-tls-proxy`. The
[deployment guide](https://github.com/aliysefian/caravel/blob/main/docs/deployment.md)
covers proxy examples, a systemd unit, backups and upgrades.

Build the single-file release program with:

```bash
cargo build --release
```

and copy `target/release/mysite` to the server — no Node.js, no Python, no other runtime.

## Read the honest parts

* [Security](https://github.com/aliysefian/caravel/blob/main/docs/security.md) — what is
  protected, what test proves it, and what is **not** protected yet.
* [Known issues](https://github.com/aliysefian/caravel/blob/main/docs/known-issues.md).
* [Feature matrix](https://github.com/aliysefian/caravel/blob/main/docs/features.md) —
  done, partial, planned.

## What's coming

[The roadmap](https://github.com/aliysefian/caravel/blob/main/docs/roadmap.md): managing users
from the browser, more field types (dates, relations), PostgreSQL, and publishing to crates.io.

## Help build it

Caravel is small enough to read in an afternoon. Start with
[CONTRIBUTING](https://github.com/aliysefian/caravel/blob/main/CONTRIBUTING.md), open an
issue before a big change, and send security reports privately through
[SECURITY](https://github.com/aliysefian/caravel/blob/main/SECURITY.md).
