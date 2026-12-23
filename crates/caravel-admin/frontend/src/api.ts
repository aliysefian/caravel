// Thin client for the Caravel admin API. Everything the UI renders is driven by
// the metadata returned from /models; nothing here knows about a specific model.

export type FieldKind = 'integer' | 'string' | 'text' | 'boolean' | 'date' | 'time' | 'datetime' | 'decimal' | 'enum' | 'uuid' | 'json'

export interface ChoiceMeta {
  value: string
  label: string
}

export interface ForeignKeyMeta {
  model: string
  table: string
  column: string
}

export interface FieldMeta {
  name: string
  label: string
  kind: FieldKind
  max_length: number | null
  max_digits: number | null
  decimal_places: number | null
  min_value: string | null
  max_value: string | null
  pattern: string | null
  choices: ChoiceMeta[]
  nullable: boolean
  primary_key: boolean
  auto: boolean
  editable: boolean
  blank: boolean
  sortable: boolean
  filterable: boolean
  searchable: boolean
  foreign_key: ForeignKeyMeta | null
  unique: boolean
}

export interface ModelMeta {
  name: string
  slug: string
  verbose_name: string
  verbose_name_plural: string
  fields: FieldMeta[]
  unique_together: string[][]
  full_text: string | null
}

export type RecordData = Record<string, unknown>

export interface Page {
  results: RecordData[]
  total: number
  page: number
  per_page: number
}

export interface Permissions {
  is_superuser: boolean
  /** model slug -> actions the user holds: view, add, change, delete */
  models: Record<string, string[]>
}

export interface Session {
  user: { username: string }
  csrf_token: string
  permissions: Permissions
}

export interface AuditEntry {
  id: number
  at: number
  username: string
  event: string
  model: string | null
  record_id: number | null
  detail: unknown
}

export interface AuditPage {
  results: AuditEntry[]
  total: number
  page: number
  per_page: number
}

export interface JobQueue {
  name: string
  pending: number
  running: number
  done: number
  failed: number
  workers: string[]
}

export interface JobsOverview {
  queues: JobQueue[]
  schedules: { name: string; cron: string; next_run: number | null }[]
}

export type JobStatus = 'done' | 'failed' | 'pending' | 'running'

export interface JobRun {
  id: string
  status: string
  attempts: number | null
  enqueued_at: number | null
  started_at: number | null
  finished_at: number | null
  duration_secs: number | null
  error: string | null
  /** The `If-Match` token for mutations on this run (sent quoted; the server requires quotes). */
  version: string
}

export interface JobRuns {
  queue: string
  page: number
  page_size: number
  runs: JobRun[]
}

export interface AdminUser {
  id: number
  username: string
  is_active: boolean
  is_superuser: boolean
  created_at: number
  grants: { model: string; action: string }[]
}

export interface AdminGroup {
  id: number
  name: string
  created_at: number
  grants: { model: string; action: string }[]
  members: { id: number; username: string }[]
}

/**
 * A bearer / API token's lifecycle (never its secret). The secret exists exactly
 * once, in the response that creates the token.
 */
export interface AdminToken {
  id: number
  user_id: number
  name: string
  /** First 8 characters of the secret: an indexed lookup hint, not a credential. */
  prefix: string
  created_at: number
  expires_at: number
  last_used_at: number | null
  revoked_at: number | null
}

/**
 * One of the caller's own admin sessions (M4-08). A lifecycle view only — the
 * session secret and the CSRF token never appear in it.
 */
export interface AdminSession {
  id: number
  created_at: number
  last_seen_at: number
  expires_at: number
  /** True for the session the current request authenticated with. */
  current: boolean
}

/** A record together with the ETag that must accompany any update or delete of it. */
export interface Versioned {
  record: RecordData
  etag: string
}

export interface BulkTarget {
  id: unknown
  etag: string
}

export const NON_FIELD = '__all__'

export class ApiRequestError extends Error {
  status: number
  code: string
  fields: Record<string, string[]>
  constructor(status: number, code: string, message: string, fields: Record<string, string[]> = {}) {
    super(message)
    this.name = 'ApiRequestError'
    this.status = status
    this.code = code
    this.fields = fields
  }
}

let csrfToken = ''
export const setCsrfToken = (t: string) => {
  csrfToken = t
}

const BASE = '/admin/api'

/** The record was changed by someone else since it was loaded (HTTP 412). */
export const isConflict = (e: unknown) => e instanceof ApiRequestError && e.status === 412

async function request<T>(method: string, path: string, body?: unknown, ifMatch?: string): Promise<T> {
  return (await requestRaw<T>(method, path, body, ifMatch)).data
}

async function requestRaw<T>(
  method: string,
  path: string,
  body?: unknown,
  ifMatch?: string,
): Promise<{ data: T; etag: string }> {
  const headers: Record<string, string> = { Accept: 'application/json' }
  if (ifMatch) headers['If-Match'] = ifMatch
  if (body !== undefined) headers['Content-Type'] = 'application/json'
  if (method !== 'GET') headers['X-CSRF-Token'] = csrfToken
  let res: Response
  try {
    res = await fetch(BASE + path, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      credentials: 'same-origin',
    })
  } catch {
    throw new ApiRequestError(0, 'network_error', 'Could not reach the server.')
  }
  const etag = res.headers.get('ETag') ?? ''
  if (res.status === 204) return { data: undefined as T, etag }
  let data: unknown = null
  try {
    data = await res.json()
  } catch {
    /* non-JSON body */
  }
  if (!res.ok) {
    const e = (data as { error?: { code?: string; message?: string; fields?: Record<string, string[]> } } | null)
      ?.error
    throw new ApiRequestError(res.status, e?.code ?? 'error', e?.message ?? `Request failed (${res.status}).`, e?.fields)
  }
  return { data: data as T, etag }
}

export interface ListParams {
  page: number
  perPage: number
  sort: string | null // "field" or "-field"
  search: string
  filters: Record<string, string[]>
  ranges: Record<string, { gte?: string; lte?: string }>
}

/** The query parameters shared by listing and export: sort, search, filters. */
function listQuery(p: Pick<ListParams, 'sort' | 'search' | 'filters' | 'ranges'>): URLSearchParams {
  const q = new URLSearchParams()
  if (p.sort) q.set('sort', p.sort)
  if (p.search) q.set('q', p.search)
  for (const [k, values] of Object.entries(p.filters)) {
    for (const value of values) if (value !== '') q.append(`filter.${k}`, value)
  }
  for (const [k, range] of Object.entries(p.ranges)) {
    if (range.gte) q.set(`filter.${k}__gte`, range.gte)
    if (range.lte) q.set(`filter.${k}__lte`, range.lte)
  }
  return q
}

/** The file name the server suggests via `Content-Disposition`, if any. */
function dispositionFilename(header: string | null): string | null {
  return header?.match(/filename="([^"]+)"/)?.[1] ?? null
}

export const api = {
  async session(): Promise<Session | null> {
    try {
      const s = await request<Session>('GET', '/session')
      setCsrfToken(s.csrf_token)
      return s
    } catch (e) {
      if (e instanceof ApiRequestError && e.status === 401) return null
      throw e
    }
  },
  async login(username: string, password: string): Promise<Session> {
    const s = await request<Session>('POST', '/login', { username, password })
    setCsrfToken(s.csrf_token)
    return s
  },
  async logout(): Promise<void> {
    await request<void>('POST', '/logout')
    setCsrfToken('')
  },
  models: () => request<{ models: ModelMeta[]; permissions: Permissions }>('GET', '/models'),
  choices: (slug: string, ids: string[]) =>
    request<RecordData[]>('GET', `/models/${encodeURIComponent(slug)}/choices?ids=${ids.join(',')}`),
  list(slug: string, p: ListParams): Promise<Page> {
    const q = listQuery(p)
    q.set('page', String(p.page))
    q.set('per_page', String(p.perPage))
    return request<Page>('GET', `/models/${encodeURIComponent(slug)}/records?${q}`)
  },
  /**
   * Downloads the server-side export of the current list view (CSV by default;
   * the server caps the row set). Resolves with whether the server truncated
   * the row set (`X-Caravel-Truncated`). Throws `ApiRequestError` on failure.
   */
  async exportRecords(
    slug: string,
    p: Pick<ListParams, 'sort' | 'search' | 'filters' | 'ranges'>,
  ): Promise<boolean> {
    let res: Response
    try {
      res = await fetch(`${BASE}/models/${encodeURIComponent(slug)}/export?${listQuery(p)}`, {
        credentials: 'same-origin',
      })
    } catch {
      throw new ApiRequestError(0, 'network_error', 'Could not reach the server.')
    }
    if (!res.ok) {
      const data = (await res.json().catch(() => null)) as
        | { error?: { code?: string; message?: string; fields?: Record<string, string[]> } }
        | null
      const e = data?.error
      throw new ApiRequestError(res.status, e?.code ?? 'error', e?.message ?? `Request failed (${res.status}).`, e?.fields)
    }
    const url = URL.createObjectURL(await res.blob())
    const a = document.createElement('a')
    a.href = url
    a.download = dispositionFilename(res.headers.get('Content-Disposition')) ?? `${slug}-export`
    document.body.append(a)
    a.click()
    a.remove()
    URL.revokeObjectURL(url)
    return res.headers.get('X-Caravel-Truncated') === '1'
  },
  create: (slug: string, data: RecordData) =>
    request<RecordData>('POST', `/models/${encodeURIComponent(slug)}/records`, data),
  async get(slug: string, id: unknown): Promise<Versioned> {
    const r = await requestRaw<RecordData>('GET', `${recordPath(slug, id)}`)
    return { record: r.data, etag: r.etag }
  },
  /** Full replacement, conditional on the ETag of the version the user edited. */
  async update(slug: string, id: unknown, data: RecordData, etag: string): Promise<Versioned> {
    const r = await requestRaw<RecordData>('PUT', recordPath(slug, id), data, etag)
    return { record: r.data, etag: r.etag }
  },
  remove: (slug: string, id: unknown, etag: string) =>
    request<void>('DELETE', recordPath(slug, id), undefined, etag),
  bulkUpdate: (slug: string, items: BulkTarget[], changes: RecordData) =>
    request<{ updated: number; results: RecordData[] }>(
      'PATCH',
      `/models/${encodeURIComponent(slug)}/records/bulk`,
      { items, changes },
    ),
  bulkDelete: (slug: string, items: BulkTarget[]) =>
    request<{ deleted: number }>('DELETE', `/models/${encodeURIComponent(slug)}/records/bulk`, { items }),
  audit: (page: number) => request<AuditPage>('GET', `/audit?page=${page}&per_page=25`),
  /** `null` when the project did not mount the jobs dashboard (the server then answers with the UI shell). */
  jobs: () => request<JobsOverview | null>('GET', '/jobs'),
  jobRuns: (queue: string, status: JobStatus, page: number) =>
    request<JobRuns>('GET', `/jobs/runs?queue=${encodeURIComponent(queue)}&status=${status}&page=${page}`),
  /** Revive a dead run. The version token goes on the wire quoted, as the admin's `If-Match` rules require. */
  retryJob: (queue: string, taskId: string, version: string) =>
    request<{ queue: string; task_id: string; status: string }>(
      'POST',
      '/jobs/retry',
      { queue, task_id: taskId },
      `"${version}"`,
    ),
  users: () => request<{ results: AdminUser[] }>('GET', '/users'),
  createUser: (username: string, password: string) => request<AdminUser>('POST', '/users', { username, password }),
  async user(id: number): Promise<{ user: AdminUser; etag: string }> {
    const r = await requestRaw<AdminUser>('GET', `/users/${id}`)
    return { user: r.data, etag: r.etag }
  },
  updateUser: (id: number, user: Pick<AdminUser, 'is_active' | 'grants'>, etag: string) =>
    request<AdminUser>('PUT', `/users/${id}`, user, etag),
  resetPassword: (id: number, new_password: string, etag: string) =>
    request<void>('PUT', `/users/${id}/password`, { new_password }, etag),
  groups: () => request<{ results: AdminGroup[] }>('GET', '/groups'),
  createGroup: (name: string) => request<AdminGroup>('POST', '/groups', { name }),
  async group(id: number): Promise<{ group: AdminGroup; etag: string }> {
    const r = await requestRaw<AdminGroup>('GET', `/groups/${id}`)
    return { group: r.data, etag: r.etag }
  },
  updateGroup: (id: number, body: { grants: AdminGroup['grants']; members: number[] }, etag: string) =>
    request<AdminGroup>('PUT', `/groups/${id}`, body, etag),
  deleteGroup: (id: number, etag: string) => request<void>('DELETE', `/groups/${id}`, undefined, etag),
  tokens: () => request<{ results: AdminToken[] }>('GET', '/tokens'),
  /** The response carries the plaintext `token` exactly once; it is never retrievable again. */
  createToken: (body: { username: string; name: string; ttl_seconds: number }) =>
    request<AdminToken & { token: string }>('POST', '/tokens', body),
  async token(id: number): Promise<{ token: AdminToken; etag: string }> {
    const r = await requestRaw<AdminToken>('GET', `/tokens/${id}`)
    return { token: r.data, etag: r.etag }
  },
  /** The ETag comes from the single-token GET (the list endpoint carries none). */
  revokeToken: (id: number, etag: string) => request<void>('DELETE', `/tokens/${id}`, undefined, etag),
  sessions: () => request<{ results: AdminSession[] }>('GET', '/sessions'),
  async adminSession(id: number): Promise<{ session: AdminSession; etag: string }> {
    const r = await requestRaw<AdminSession>('GET', `/sessions/${id}`)
    return { session: r.data, etag: r.etag }
  },
  /** The ETag comes from the single-session GET (the list endpoint carries none). */
  revokeSession: (id: number, etag: string) => request<void>('DELETE', `/sessions/${id}`, undefined, etag),
  async account(): Promise<string> {
    return (await requestRaw<AdminUser>('GET', '/account')).etag
  },
  changePassword: (current_password: string, new_password: string, etag: string) =>
    request<void>('PUT', '/account/password', { current_password, new_password }, etag),
}

const recordPath = (slug: string, id: unknown) =>
  `/models/${encodeURIComponent(slug)}/records/${encodeURIComponent(String(id))}`
