import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { api } from '@/api'
import type { JobQueue, JobRun, JobStatus } from '@/api'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'

const STATUSES: { value: JobStatus; label: string }[] = [
  { value: 'done', label: 'Done' },
  { value: 'failed', label: 'Failed' },
  { value: 'running', label: 'Running' },
  { value: 'pending', label: 'Pending' },
]

const time = (secs: number | null) => (secs === null ? '—' : new Date(secs * 1000).toLocaleString())

/** The part of a queue name after the application's namespace: the job's Rust type. */
const shortName = (queue: string) => queue.split(':').slice(1).join(':') || queue

/** Read-only background-jobs dashboard (superusers only; the server enforces that). */
export function JobsPage() {
  const overview = useQuery({ queryKey: ['jobs'], queryFn: api.jobs, refetchInterval: 10_000 })
  const [selected, setSelected] = useState<string | null>(null)
  const data = overview.data
  const queue = data?.queues.find((q) => q.name === selected) ?? data?.queues[0]

  return (
    <section aria-labelledby="jobs-title" className="grid gap-4">
      <h2 id="jobs-title" className="text-xl font-semibold">
        Jobs
      </h2>
      {overview.isError && (
        <Alert variant="destructive" role="alert">
          <AlertDescription>Could not load the jobs. {overview.error.message}</AlertDescription>
        </Alert>
      )}
      {overview.isPending ? (
        <Skeleton className="h-24 w-full" />
      ) : data === null ? (
        <p className="text-muted-foreground">
          The jobs dashboard is not enabled. Start the server with <code>--redis-url</code> and mount the dashboard
          in your project.
        </p>
      ) : data ? (
        <>
          <QueueTable queues={data.queues} active={queue?.name} onSelect={setSelected} />
          {data.schedules.length > 0 && (
            <div className="overflow-x-auto rounded-md border">
              <Table aria-label="Schedules">
                <TableHeader>
                  <TableRow>
                    <TableHead>Schedule</TableHead>
                    <TableHead>Cron (UTC)</TableHead>
                    <TableHead>Next run</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {data.schedules.map((s) => (
                    <TableRow key={s.name}>
                      <TableCell>{s.name}</TableCell>
                      <TableCell>
                        <code>{s.cron}</code>
                      </TableCell>
                      <TableCell className="whitespace-nowrap">{time(s.next_run)}</TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
          )}
          {queue && <Runs key={queue.name} queue={queue.name} />}
        </>
      ) : null}
    </section>
  )
}

function QueueTable({
  queues,
  active,
  onSelect,
}: {
  queues: JobQueue[]
  active: string | undefined
  onSelect: (name: string) => void
}) {
  return (
    <div className="overflow-x-auto rounded-md border">
      <Table aria-label="Queues">
        <TableHeader>
          <TableRow>
            <TableHead>Queue</TableHead>
            <TableHead>Pending</TableHead>
            <TableHead>Running</TableHead>
            <TableHead>Done</TableHead>
            <TableHead>Failed</TableHead>
            <TableHead>Workers</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {queues.length === 0 ? (
            <TableRow>
              <TableCell colSpan={6} className="h-24 text-center text-muted-foreground">
                No queues yet. Queues appear once a worker has started on them.
              </TableCell>
            </TableRow>
          ) : (
            queues.map((q) => (
              <TableRow key={q.name} data-state={q.name === active ? 'selected' : undefined}>
                <TableCell>
                  <button
                    type="button"
                    className="text-left font-medium underline-offset-4 hover:underline focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none"
                    aria-current={q.name === active ? 'true' : undefined}
                    onClick={() => onSelect(q.name)}
                  >
                    {shortName(q.name)}
                  </button>
                </TableCell>
                <TableCell>{q.pending}</TableCell>
                <TableCell>{q.running}</TableCell>
                <TableCell>{q.done}</TableCell>
                <TableCell>{q.failed}</TableCell>
                <TableCell>{q.workers.length}</TableCell>
              </TableRow>
            ))
          )}
        </TableBody>
      </Table>
    </div>
  )
}

function Runs({ queue }: { queue: string }) {
  const qc = useQueryClient()
  const [status, setStatus] = useState<JobStatus>('done')
  const [page, setPage] = useState(1)
  const [mutationError, setMutationError] = useState('')
  const q = useQuery({
    queryKey: ['jobs', 'runs', queue, status, page],
    queryFn: () => api.jobRuns(queue, status, page),
    placeholderData: keepPreviousData,
    refetchInterval: 10_000,
  })
  const runs = q.data?.runs ?? []
  // Retry is only possible from the dead set, so the button shows on failed/killed runs.
  const retry = useMutation({
    mutationFn: (run: JobRun) => api.retryJob(queue, run.id, run.version),
    onSuccess: () => {
      setMutationError('')
      void qc.invalidateQueries({ queryKey: ['jobs'] })
    },
    onError: (e: Error) => setMutationError(e.message),
  })

  return (
    <div className="grid gap-2">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="mr-2 font-medium">Runs of {shortName(queue)}</h3>
        <div role="group" aria-label="Run status" className="flex flex-wrap gap-1">
          {STATUSES.map((s) => (
            <Button
              key={s.value}
              size="sm"
              variant={s.value === status ? 'default' : 'outline'}
              aria-pressed={s.value === status}
              onClick={() => {
                setStatus(s.value)
                setPage(1)
              }}
            >
              {s.label}
            </Button>
          ))}
        </div>
      </div>
      {q.isError && (
        <Alert variant="destructive" role="alert">
          <AlertDescription>Could not load the runs. {q.error.message}</AlertDescription>
        </Alert>
      )}
      {mutationError !== '' && (
        <Alert variant="destructive" role="alert">
          <AlertDescription>Could not retry the run. {mutationError}</AlertDescription>
        </Alert>
      )}
      <div className="overflow-x-auto rounded-md border">
        <Table aria-label="Runs">
          <TableHeader>
            <TableRow>
              <TableHead>Job</TableHead>
              <TableHead>Status</TableHead>
              <TableHead>Attempts</TableHead>
              <TableHead>Enqueued</TableHead>
              <TableHead>Finished</TableHead>
              <TableHead>Duration</TableHead>
              <TableHead>Error</TableHead>
              <TableHead className="text-right">Actions</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {q.isPending ? (
              <TableRow>
                <TableCell colSpan={8}>
                  <Skeleton className="h-6 w-full" />
                </TableCell>
              </TableRow>
            ) : runs.length === 0 ? (
              <TableRow>
                <TableCell colSpan={8} className="h-24 text-center text-muted-foreground">
                  No {status} runs.
                </TableCell>
              </TableRow>
            ) : (
              runs.map((r) => (
                <TableRow key={r.id}>
                  <TableCell className="font-mono text-xs">{r.id}</TableCell>
                  <TableCell>{r.status}</TableCell>
                  <TableCell>{r.attempts ?? '—'}</TableCell>
                  <TableCell className="whitespace-nowrap">{time(r.enqueued_at)}</TableCell>
                  <TableCell className="whitespace-nowrap">{time(r.finished_at)}</TableCell>
                  <TableCell>{r.duration_secs === null ? '—' : `${r.duration_secs}s`}</TableCell>
                  {/* Rendered as text; error strings come from job handlers. */}
                  <TableCell className="max-w-md text-xs break-words whitespace-pre-wrap">{r.error ?? '—'}</TableCell>
                  <TableCell className="text-right">
                    {r.status === 'Failed' || r.status === 'Killed' ? (
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={retry.isPending}
                        aria-label={`Retry run ${r.id}`}
                        onClick={() => retry.mutate(r)}
                      >
                        Retry
                      </Button>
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
      <nav aria-label="Run pagination" className="flex items-center justify-end gap-2 text-sm">
        <Button variant="outline" size="sm" disabled={page <= 1} onClick={() => setPage((p) => p - 1)}>
          Previous
        </Button>
        <span>Page {page}</span>
        <Button
          variant="outline"
          size="sm"
          disabled={!q.data || q.data.runs.length < q.data.page_size}
          onClick={() => setPage((p) => p + 1)}
        >
          Next
        </Button>
      </nav>
    </div>
  )
}
