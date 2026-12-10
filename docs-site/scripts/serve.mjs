// Local static-output preview for browser tests; no production server is needed.
import { createServer } from 'node:http'
import { readFile, stat } from 'node:fs/promises'
import { resolve, extname } from 'node:path'
import { basePath } from '../site.config.mjs'

const root = resolve('dist')
const types = {
  '.html': 'text/html',
  '.css': 'text/css',
  '.js': 'text/javascript',
  '.json': 'application/json',
  '.wasm': 'application/wasm',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.webp': 'image/webp',
  '.woff2': 'font/woff2',
  '.xml': 'application/xml',
}
const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url, 'http://localhost')
    if (url.pathname === basePath && basePath) {
      res.writeHead(301, { Location: basePath + '/' })
      res.end()
      return
    }
    if (!url.pathname.startsWith(basePath + '/')) throw new Error('Outside site base')
    const file = resolve(root, '.' + decodeURIComponent(url.pathname.slice(basePath.length)))
    if (file !== root && !file.startsWith(root + '/')) throw new Error('Outside output')
    const target = (await stat(file)).isDirectory() ? resolve(file, 'index.html') : file
    res.setHeader('Content-Type', types[extname(target)] || 'application/octet-stream')
    res.end(await readFile(target))
  } catch {
    res.writeHead(404, { 'Content-Type': 'text/html' })
    res.end(await readFile(resolve(root, '404.html')).catch(() => 'Not found'))
  }
})
server.listen(Number(process.env.SITE_PORT || 4322), '127.0.0.1', () =>
  console.log('Static site preview ready'),
)
process.on('SIGTERM', () => server.close())
