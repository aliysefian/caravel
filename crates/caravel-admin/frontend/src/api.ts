// Thin client for the Caravel admin API. Everything the UI renders is driven by
// the metadata returned from /models; nothing here knows about a specific model.

export type FieldKind = 'integer' | 'string' | 'text' | 'boolean' | 'date' | 'time' | 'datetime' | 'decimal' | 'enum' | 'uuid' | 'json' | 'file' | 'image'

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
  /** File and image fields only: the largest upload, and the extensions it may have. */
  max_bytes: number | null
  accept: string[]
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

/** The password was right and a code is still needed: nobody is signed in yet. */
export interface LoginChallenge {
  totp_required: true
  challenge: string
  expires_in: number
}

export type SecondFactor = { code: string } | { recovery_code: string }

export interface TotpStatus {
  enabled: boolean
  enabled_at: number | null
  recovery_codes_remaining: number
}

/** A new two-factor secret; it exists only in the response that created it. */
export interface TotpEnrolment {
  secret: string
  otpauth_uri: string
  /** The URI as a QR code: dark modules as an SVG path in a `size` by `size` square. */
  qr: { size: number; path: string } | null
  expires_at: number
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

/** Exact matches; the times are RFC 3339 and inclusive. */
export interface AuditFilters {
  username: string
  model: string
  event: string
  from: string
  to: string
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
  /** Where password reset links are mailed. */
  email: string | null
  is_active: boolean
  is_superuser: boolean
  totp_enabled: boolean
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
  // The browser writes the header of a form itself, with its boundary.
  const form = body instanceof FormData
  if (body !== undefined && !form) headers['Content-Type'] = 'application/json'
  if (method !== 'GET') headers['X-CSRF-Token'] = csrfToken
  let res: Response
  try {
    res = await fetch(BASE + path, {
      method,
      headers,
      body: body === undefined ? undefined : form ? body : JSON.stringify(body),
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

/** The search and filters that name a set of records, whatever its order or paging. */
export type MatchQuery = Pick<ListParams, 'search' | 'filters' | 'ranges'>

const matchingPath = (slug: string, q: MatchQuery) =>
  `/models/${encodeURIComponent(slug)}/records/bulk/matching?${listQuery({ ...q, sort: null })}`

const filePath = (slug: string, id: unknown, field: string) =>
  `/models/${encodeURIComponent(slug)}/records/${encodeURIComponent(String(id))}/files/${encodeURIComponent(field)}`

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
  async login(username: string, password: string): Promise<Session | LoginChallenge> {
    const s = await request<Session | LoginChallenge>('POST', '/login', { username, password })
    if ('csrf_token' in s) setCsrfToken(s.csrf_token)
    return s
  },
  async loginTotp(challenge: string, factor: SecondFactor): Promise<Session> {
    const s = await request<Session>('POST', '/login/totp', { challenge, ...factor })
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
  /** `key` is not needed by the server: it makes a replaced file a new address for the browser. */
  fileUrl: (slug: string, id: unknown, field: string, key: string) =>
    `${BASE}${filePath(slug, id, field)}?v=${encodeURIComponent(key)}`,
  /** Upload a file into a file or image field, or remove it (`null`). Resolves with the record's new version. */
  async setFile(slug: string, id: unknown, field: string, file: File | null, etag: string): Promise<Versioned> {
    let body: FormData | undefined
    if (file) {
      body = new FormData()
      body.append('file', file)
    }
    const saved = await requestRaw<RecordData>(file ? 'PUT' : 'DELETE', filePath(slug, id, field), body, etag)
    return { record: saved.data, etag: saved.etag }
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
  /** The number of matches, and the ETag that stands for exactly this set in this state. */
  async matching(slug: string, q: MatchQuery): Promise<{ count: number; etag: string }> {
    const r = await requestRaw<{ count: number }>('GET', matchingPath(slug, q))
    return { count: r.data.count, etag: r.etag }
  },
  updateMatching: (slug: string, q: MatchQuery, changes: RecordData, etag: string) =>
    request<{ updated: number; results: RecordData[] }>('PATCH', matchingPath(slug, q), { changes }, etag),
  deleteMatching: (slug: string, q: MatchQuery, etag: string) =>
    request<{ deleted: number }>('DELETE', matchingPath(slug, q), undefined, etag),
  /** Empty filters are left out; the server refuses them. */
  audit(page: number, filters: AuditFilters): Promise<AuditPage> {
    const q = new URLSearchParams({ page: String(page), per_page: '25' })
    for (const [name, value] of Object.entries(filters)) if (value) q.set(name, value)
    return request<AuditPage>('GET', `/audit?${q}`)
  },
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
  createUser: (username: string, password: string, email: string | null) =>
    request<AdminUser>('POST', '/users', { username, password, email }),
  async user(id: number): Promise<{ user: AdminUser; etag: string }> {
    const r = await requestRaw<AdminUser>('GET', `/users/${id}`)
    return { user: r.data, etag: r.etag }
  },
  updateUser: (id: number, user: Pick<AdminUser, 'is_active' | 'grants' | 'email'>, etag: string) =>
    request<AdminUser>('PUT', `/users/${id}`, user, etag),
  resetPassword: (id: number, new_password: string, etag: string) =>
    request<void>('PUT', `/users/${id}/password`, { new_password }, etag),
  resetTotp: (id: number, etag: string) => request<void>('DELETE', `/users/${id}/totp`, undefined, etag),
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
  async account(): Promise<{ user: AdminUser; etag: string }> {
    const r = await requestRaw<AdminUser>('GET', '/account')
    return { user: r.data, etag: r.etag }
  },
  changeEmail: (current_password: string, email: string | null, etag: string) =>
    request<void>('PUT', '/account/email', { current_password, email }, etag),
  changePassword: (current_password: string, new_password: string, etag: string) =>
    request<void>('PUT', '/account/password', { current_password, new_password }, etag),
  async totp(): Promise<TotpStatus & { etag: string }> {
    const r = await requestRaw<TotpStatus>('GET', '/account/totp')
    return { ...r.data, etag: r.etag }
  },
  async startTotp(current_password: string): Promise<{ enrolment: TotpEnrolment; etag: string }> {
    const r = await requestRaw<TotpEnrolment>('POST', '/account/totp', { current_password })
    return { enrolment: r.data, etag: r.etag }
  },
  /** The response carries the recovery codes exactly once. */
  confirmTotp: (code: string, etag: string) =>
    request<TotpStatus & { recovery_codes: string[] }>('PUT', '/account/totp', { code }, etag),
  disableTotp: (current_password: string, factor: SecondFactor, etag: string) =>
    request<void>('DELETE', '/account/totp', { current_password, ...factor }, etag),
}

const recordPath = (slug: string, id: unknown) =>
  `/models/${encodeURIComponent(slug)}/records/${encodeURIComponent(String(id))}`
