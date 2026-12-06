# Part 1: Install

Caravel is not on crates.io yet, so you build it from source. You only do this once.

## Get the code

```bash
git clone https://github.com/aliysefian/caravel.git
cd caravel
```

## Build the admin interface

The admin interface is a small web app. It is compiled **once**, and then embedded
inside your Rust program.

```bash
(cd crates/caravel-admin/frontend && npm ci && npm run build)
```

> Node.js is needed for this step only. Your finished program is a single file that
> runs without Node.

If you skip this step, release builds of Caravel stop with a message telling you to
come back and run it. That is deliberate: it prevents shipping an admin with no screen.

## Install the `caravel` tool

```bash
cargo install --path crates/caravel-cli
caravel --version
```

You should see `caravel 0.0.1`. The tool creates projects and forwards a few commands
(`migrate`, `runserver`, …) to whatever project you are standing in.

Remember where you cloned Caravel — the next step needs the path:

```bash
pwd        # e.g. /home/you/caravel
```

**Next:** [create your first project →](02-project.md)
