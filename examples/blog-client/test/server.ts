import { spawn, spawnSync } from 'node:child_process'
import { once } from 'node:events'
import { mkdtempSync, rmSync } from 'node:fs'
import { createServer } from 'node:net'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { BLOG_BIN } from '../blog.ts'

async function freePort(): Promise<number> {
  const probe = createServer().listen(0, '127.0.0.1')
  await once(probe, 'listening')
  const address = probe.address()
  probe.close()
  await once(probe, 'close')
  if (address === null || typeof address === 'string') throw new Error('no port')
  return address.port
}

/** A migrated blog on a fresh SQLite file, with a superuser's token and one of an account without grants. */
export async function startBlog() {
  const dir = mkdtempSync(join(tmpdir(), 'caravel-client-'))
  const env = { ...process.env, DATABASE_URL: `sqlite://${dir}/blog.sqlite3?mode=rwc`, BLOG_MEDIA_DIR: join(dir, 'media') }
  const cli = (args: string[], input = '') => {
    const r = spawnSync(BLOG_BIN, args, { env, input, encoding: 'utf8' })
    if (r.status !== 0) throw new Error(`blog ${args[0]} failed: ${r.error ?? r.stderr}`)
    return r.stdout
  }
  const tokenOf = (username: string) => {
    const token = cli(['createtoken', '--username', username, '--ttl', '600']).match(/cv_\S+/)?.[0]
    if (!token) throw new Error('createtoken printed no token')
    return token
  }
  const port = await freePort()
  let server: ReturnType<typeof spawn> | undefined
  const stop = async () => {
    if (server && server.exitCode === null && server.signalCode === null) {
      const exited = once(server, 'exit')
      server.kill()
      await exited
    }
    rmSync(dir, { recursive: true, force: true })
  }
  try {
    cli(['migrate'])
    cli(['createsuperuser', '--username', 'editor'], 'correct horse battery staple\n')
    cli(['createuser', '--username', 'reader'], 'correct horse battery staple\n')
    const tokens = { editor: tokenOf('editor'), reader: tokenOf('reader') }
    server = spawn(BLOG_BIN, ['runserver', '--addr', `127.0.0.1:${port}`], { env, stdio: 'ignore' })
    const baseUrl = `http://127.0.0.1:${port}`
    for (let i = 0; i < 100; i++) {
      if (server.exitCode !== null) throw new Error(`the server exited with ${server.exitCode}`)
      if (await fetch(`${baseUrl}/api/v1/posts`).then((r) => r.ok, () => false)) return { baseUrl, tokens, stop }
      await sleep(100)
    }
    throw new Error('the server did not become ready')
  } catch (e) {
    await stop()
    throw e
  }
}
