// Writes generated/openapi.json (exported by the binary, no server or database needed) and the TypeScript types
// derived from it. The output is not committed: it always describes the binary being tested.
import { execFileSync } from 'node:child_process'
import { mkdirSync, writeFileSync } from 'node:fs'
import openapiTS, { astToString } from 'openapi-typescript'
import { BLOG_BIN } from './blog.ts'

const out = new URL('./generated/', import.meta.url)
mkdirSync(out, { recursive: true })
const document = execFileSync(BLOG_BIN, ['openapi', 'export'], { encoding: 'utf8' })
writeFileSync(new URL('openapi.json', out), document)
writeFileSync(new URL('schema.ts', out), astToString(await openapiTS(document)))
