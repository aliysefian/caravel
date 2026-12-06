# Welcome

Caravel lets you declare a model **once** in Rust and get a database table's worth of
behaviour for free: validation, CRUD, and a ready-made administration interface with
logins, permissions and an audit trail — compiled into a single binary.

In this tutorial you will:

1. install Caravel and create a project,
2. add a model called `Article`,
3. manage articles in the browser,
4. give a colleague read-only access, and
5. talk to the same data from `curl`.

It takes about **30 minutes** and every command shown here has been run.

> **Pre-alpha.** Caravel is young: one database (SQLite), one admin, no published
> crates yet. Use it to learn and to build internal tools on trusted networks. The
> [security notes](https://github.com/aliysefian/caravel/blob/main/docs/security.md)
> list exactly what is and isn't protected.

## What you need

| | |
|---|---|
| Rust | stable, from [rustup.rs](https://rustup.rs) |
| Node.js ≥ 22 | **only to build the admin interface once**; the finished program does not need it |
| Git and a C compiler | to fetch and build |
| A little Rust | you should be comfortable reading a `struct` and a `derive` |

## How the tutorial is organised

Each part ends with something you can see working. If a step fails, the
[known issues](https://github.com/aliysefian/caravel/blob/main/docs/known-issues.md)
page lists the gaps we already know about.
