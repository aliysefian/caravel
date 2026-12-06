import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { api } from '@/api'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'

/** Read-only audit trail (superusers only; the server enforces that). */
export function AuditPage() {
  const [page, setPage] = useState(1)
  const q = useQuery({ queryKey: ['audit', page], queryFn: () => api.audit(page), placeholderData: keepPreviousData })
  const data = q.data
  const totalPages = data ? Math.max(1, Math.ceil(data.total / data.per_page)) : 1

  return (
    <section aria-labelledby="audit-title" className="grid gap-4">
      <h2 id="audit-title" className="text-xl font-semibold">
        Audit log
      </h2>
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
                  No activity recorded yet.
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
        <span>
          Page {page} of {totalPages}
        </span>
        <Button variant="outline" size="sm" disabled={page >= totalPages} onClick={() => setPage((p) => p + 1)}>
          Next
        </Button>
      </nav>
    </section>
  )
}
