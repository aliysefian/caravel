import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { api } from '@/api'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useDebounced } from '@/hooks/useDebounced'

const NO_FILTERS = { username: '', model: '', event: '', from: '', to: '' }

/** The framework's events, as suggestions only: applications add their own. */
const EVENTS = [
  'login', 'login_failed', 'logout', 'create', 'update', 'delete', 'user_created', 'user_updated', 'superuser_created',
  'permission_granted', 'permission_revoked', 'password_changed', 'password_reset', 'reset_token_created', 'reset_token_requested', 'email_changed', 'group_created', 'group_updated', 'group_deleted',
  'group_permission_granted', 'group_permission_revoked', 'group_joined', 'group_left', 'token_created',
  'token_revoked', 'token_expired_use', 'session_revoked', 'job_retry', 'job_cancel', 'audit_pruned',
]

/** A `datetime-local` value (this browser's time zone, to the minute) as the server wants it. */
function instant(local: string, seconds: string): string {
  const parsed = new Date(`${local}:${seconds}`)
  return local === '' || Number.isNaN(parsed.getTime()) ? '' : parsed.toISOString()
}

/** Read-only audit trail (superusers only; the server enforces that). */
export function AuditPage() {
  const [page, setPage] = useState(1)
  const [inputs, setInputs] = useState(NO_FILTERS)
  const filters = useDebounced(inputs)
  const params = {
    username: filters.username.trim(),
    model: filters.model.trim(),
    event: filters.event.trim(),
    // Entries carry seconds: the chosen last minute is included in full.
    from: instant(filters.from, '00'),
    to: instant(filters.to, '59'),
  }
  const models = useQuery({ queryKey: ['models'], queryFn: api.models })
  const q = useQuery({
    queryKey: ['audit', page, params],
    queryFn: () => api.audit(page, params),
    placeholderData: keepPreviousData,
  })
  const data = q.data
  const totalPages = data ? Math.max(1, Math.ceil(data.total / data.per_page)) : 1
  const filtered = Object.values(params).some((value) => value !== '')
  const set = (name: keyof typeof NO_FILTERS, value: string) => {
    setInputs((current) => ({ ...current, [name]: value }))
    setPage(1)
  }
  const text = (name: 'username' | 'model' | 'event', label: string, maxLength: number, list?: string) => (
    <div className="grid gap-1">
      <Label htmlFor={`audit-${name}`}>{label}</Label>
      <Input id={`audit-${name}`} className="w-44" value={inputs[name]} maxLength={maxLength} list={list}
        autoComplete="off" spellCheck={false} onChange={(e) => set(name, e.target.value)} />
    </div>
  )
  const time = (name: 'from' | 'to', label: string) => (
    <div className="grid gap-1">
      <Label htmlFor={`audit-${name}`}>{label}</Label>
      <Input id={`audit-${name}`} type="datetime-local" className="w-52" value={inputs[name]}
        aria-describedby="audit-time-note" onChange={(e) => set(name, e.target.value)} />
    </div>
  )

  return (
    <section aria-labelledby="audit-title" className="grid gap-4">
      <h2 id="audit-title" className="text-xl font-semibold">
        Audit log
      </h2>
      <div role="search" aria-label="Audit log filters" className="grid gap-2">
        <div className="flex flex-wrap items-end gap-4">
          {text('username', 'Who (exact username)', 150)}
          {text('model', 'Model', 100, 'audit-models')}
          {text('event', 'Event', 40, 'audit-events')}
          {time('from', 'From')}
          {time('to', 'To')}
          <Button type="button" variant="outline" disabled={Object.values(inputs).every((value) => value === '')}
            onClick={() => { setInputs(NO_FILTERS); setPage(1) }}>
            Clear all
          </Button>
        </div>
        <p id="audit-time-note" className="text-xs text-muted-foreground">
          Times are in your time zone ({Intl.DateTimeFormat().resolvedOptions().timeZone}). Both the first and the
          last minute are included.
        </p>
        <datalist id="audit-models">
          {models.data?.models.map((m) => <option key={m.slug} value={m.slug}>{m.verbose_name_plural}</option>)}
        </datalist>
        <datalist id="audit-events">
          {EVENTS.map((event) => <option key={event} value={event} />)}
        </datalist>
      </div>
      {q.isError && (
        <Alert variant="destructive" role="alert">
          <AlertDescription>Could not load the audit log. {q.error.message}</AlertDescription>
        </Alert>
      )}
      <div className="overflow-x-auto rounded-md border">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>When</TableHead>
              <TableHead>Who</TableHead>
              <TableHead>Event</TableHead>
              <TableHead>Target</TableHead>
              <TableHead>Details</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {q.isPending ? (
              <TableRow>
                <TableCell colSpan={5}>
                  <Skeleton className="h-6 w-full" />
                </TableCell>
              </TableRow>
            ) : data && data.results.length === 0 ? (
              <TableRow>
                <TableCell colSpan={5} className="h-24 text-center text-muted-foreground">
                  {filtered ? 'No entries match these filters.' : 'No activity recorded yet.'}
                </TableCell>
              </TableRow>
            ) : (
              data?.results.map((e) => (
                <TableRow key={e.id}>
                  <TableCell className="whitespace-nowrap">{new Date(e.at * 1000).toLocaleString()}</TableCell>
                  <TableCell>{e.username}</TableCell>
                  <TableCell>{e.event}</TableCell>
                  <TableCell>{e.model ? `${e.model}${e.record_id !== null ? ` #${e.record_id}` : ''}` : '—'}</TableCell>
                  <TableCell className="max-w-md">
                    {e.detail ? (
                      <details>
                        <summary className="cursor-pointer text-sm text-muted-foreground">Show</summary>
                        {/* Rendered as text; values are user-controlled. */}
                        <pre className="mt-1 text-xs break-words whitespace-pre-wrap">{JSON.stringify(e.detail, null, 2)}</pre>
                      </details>
                    ) : (
                      '—'
                    )}
                  </TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>
      <nav aria-label="Pagination" className="flex items-center justify-end gap-2 text-sm">
        <Button variant="outline" size="sm" disabled={page <= 1} onClick={() => setPage((p) => p - 1)}>
          Previous
        </Button>
        <span aria-live="polite">
          {data && `${data.total} ${data.total === 1 ? 'entry' : 'entries'}. `}Page {page} of {totalPages}
        </span>
        <Button variant="outline" size="sm" disabled={page >= totalPages} onClick={() => setPage((p) => p + 1)}>
          Next
        </Button>
      </nav>
    </section>
  )
}
