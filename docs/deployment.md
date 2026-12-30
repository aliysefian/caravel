# Deployment

> Caravel is pre-alpha. Deploy it for evaluation on trusted networks, with the controls below, and read
> [security.md](security.md) first.

## The model

The binary speaks **plain HTTP** and binds **127.0.0.1:8000** by default. For anything beyond your own machine:

1. Put a TLS-terminating reverse proxy (nginx, Caddy, Traefik, a cloud load balancer) in front.
2. Start the server with `--behind-tls-proxy`. This permits a non-loopback bind and marks the session cookie `Secure`.
   It is an *assertion* — the process cannot verify that TLS actually exists. Keep the server bound to an address only
   the proxy can reach (`127.0.0.1` or a private interface), never to the public internet directly.
3. Make sure the proxy forwards the original `Host` header. If it rewrites it, pass the public origin with
   `--trusted-origin https://admin.example.com`, or every state-changing request will fail the Origin check (403).

## Build

```bash
(cd crates/caravel-admin/frontend && npm ci && npm run build)   # Node is needed here only
cargo build --release --locked -p myapp
# ship target/release/myapp — a single self-contained file
```

## First start

```bash
export DATABASE_URL="sqlite:///var/lib/myapp/db.sqlite3?mode=rwc"
myapp migrate
myapp createsuperuser --username admin        # the only way to get an account
myapp runserver --addr 127.0.0.1:8000 --behind-tls-proxy
```

`runserver` refuses to start while migrations are pending, so an upgrade that forgets `migrate` fails loudly instead
of running against an old schema.

## Reverse proxy examples

These are illustrative and **not tested in this repository**; adapt and verify them.

nginx:

```nginx
server {
    listen 443 ssl http2;
    server_name admin.example.com;
    # ssl_certificate / ssl_certificate_key ...

    location / {
        proxy_pass         http://127.0.0.1:8000;
        proxy_set_header   Host $host;              # required for the Origin check
        proxy_set_header   X-Forwarded-Proto https;
        client_max_body_size 1m;                     # matches the server's own limit
    }
}
```

Caddy:

```
admin.example.com {
    reverse_proxy 127.0.0.1:8000
}
```

Caddy preserves `Host` by default and obtains certificates automatically.

## systemd unit (example)

```ini
[Unit]
Description=myapp (Caravel)
After=network.target

[Service]
User=myapp
Group=myapp
Environment=DATABASE_URL=sqlite:///var/lib/myapp/db.sqlite3?mode=rwc
Environment=RUST_LOG=info,sqlx=warn
ExecStartPre=/usr/local/bin/myapp migrate
ExecStart=/usr/local/bin/myapp runserver --addr 127.0.0.1:8000 --behind-tls-proxy
Restart=on-failure
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/var/lib/myapp
PrivateTmp=true

[Install]
WantedBy=multi-user.target
```

The directory holding the database must be writable by the service user; SQLite creates `-wal` and `-shm` files
beside it.

## Backups

* Stop-free: `sqlite3 /var/lib/myapp/db.sqlite3 ".backup /backups/db-$(date +%F).sqlite3"`.
* Or copy the database **and** its `-wal` file together while the server is stopped.
* Restore by replacing the file and restarting. Then run `migrate` (a no-op if nothing is pending).

## Upgrades

1. Build the new binary. 2. Back up the database. 3. Replace the binary. 4. `migrate`. 5. Restart.
Migrations are additive and never destructive on their own, but a backup first is still the rule.

## Operational limits to know

* **Several instances:** sessions are in the database, so they are shared. Login rate limits are per process *unless* you pass
  `--redis-url` (then they are shared). See [production setup](production.md) for PostgreSQL, Redis and the worker.
* **SQLite** serialises writes. Fine for admin workloads; use PostgreSQL ([production setup](production.md)) when you need more.
  Each write waits for the disk once. The SQLite that is compiled in uses `fsync`; on Linux, building with
  `LIBSQLITE3_FLAGS=-DHAVE_FDATASYNC=1 cargo build --release` makes it use `fdatasync`, as Linux distributions' own SQLite does.
  It is as durable and, depending on the disk, much faster ([measurements](../bench/README.md)).
* **Logs** go to stdout/stderr in `tracing` format; collect them with journald or your log shipper. They never
  contain passwords or tokens.
* **Health check:** `GET /admin/` returns 200 with the UI (no authentication needed) and is cheap.
* **Audit log** grows without bound unless you run `worker --audit-retention-days N` (or call `prune_audit_log` from cron).
