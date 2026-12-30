import createClient, { type Client } from 'openapi-fetch'
import type { components, paths } from './generated/schema.ts'

export type Post = components['schemas']['PostResponse']
/**
 * Annotate write bodies with these: `openapi-fetch` checks required fields and types of an inline `body`, but its
 * generics do not report unknown fields there. The server refuses them either way (422).
 */
export type PostCreate = components['schemas']['PostCreate']
export type Problem = components['schemas']['Problem']

/** A typed client for the blog API. Without a token it is an anonymous caller. */
export function blogClient(baseUrl: string, token?: string): Client<paths> {
  return createClient<paths>({ baseUrl, headers: token ? { Authorization: `Bearer ${token}` } : {} })
}

/**
 * The body of an upload. The generated type of the `file` part is `string` (OpenAPI has no type for bytes), so the form is cast;
 * `openapi-fetch` sends a `FormData` as it is.
 */
export function fileBody(file: File): { file: string } {
  const form = new FormData()
  form.set('file', file)
  return form as unknown as { file: string }
}

/** The validator every write to an existing object must send back as `If-Match`. */
export function etagOf(response: Response): string {
  const etag = response.headers.get('etag')
  if (!etag) throw new Error(`no ETag on ${response.url}`)
  return etag
}
