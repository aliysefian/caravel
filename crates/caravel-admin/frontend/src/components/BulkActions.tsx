import { useMutation, useQueries, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import {
  api,
  ApiRequestError,
  isConflict,
  type FieldMeta,
  type MatchQuery,
  type ModelMeta,
  type RecordData,
} from '@/api'
import { Alert, AlertDescription } from '@/components/ui/alert'
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { RelatedField } from '@/components/RelatedField'
import { Textarea } from '@/components/ui/textarea'

function message(error: Error): string {
  if (error instanceof ApiRequestError) {
    const detail = Object.values(error.fields).flat().join(' ')
    if (detail) return detail
  }
  return error.message
}

function payload(field: FieldMeta, value: string, setNull: boolean): RecordData {
  if (setNull) return { [field.name]: null }
  if (field.kind === 'boolean') return { [field.name]: value === 'true' }
  if (field.kind === 'integer') return { [field.name]: value === '' ? '' : Number(value) }
  if (field.kind === 'json') {
    try {
      return { [field.name]: JSON.parse(value) }
    } catch {
      return { [field.name]: value }
    }
  }
  if (field.kind === 'datetime' && value !== '') {
    const parsed = new Date(value)
    return { [field.name]: Number.isNaN(parsed.getTime()) ? value : parsed.toISOString() }
  }
  return { [field.name]: value }
}

/** What a bulk operation covers: rows picked on the page, or every record matching the list's search and filters. */
export type BulkSelection =
  | { kind: 'rows'; rows: RecordData[] }
  | { kind: 'matching'; query: MatchQuery }

/**
 * The selection as it is on the server *now*: its size, and the ETags that make the write conditional on exactly
 * that. What the dialog counts is what gets written, or nothing is.
 */
function useSelection(model: ModelMeta, selection: BulkSelection) {
  const pk = model.fields.find((field) => field.primary_key)!.name
  const rows = selection.kind === 'rows' ? selection.rows : []
  const records = useQueries({
    queries: rows.map((row) => ({
      queryKey: ['record', model.slug, row[pk], 'bulk'],
      queryFn: () => api.get(model.slug, row[pk]),
      staleTime: 0,
      gcTime: 0,
    })),
  })
  const query = selection.kind === 'matching' ? selection.query : null
  const set = useQuery({
    queryKey: ['record', model.slug, 'matching', query],
    queryFn: () => api.matching(model.slug, query!),
    enabled: query !== null,
    staleTime: 0,
    gcTime: 0,
    // The number the user is confirming never changes on its own.
    refetchOnReconnect: false,
  })
  const items = () => rows.map((row, index) => ({ id: row[pk], etag: records[index].data!.etag }))
  const queries = query ? [set] : records
  const count = query ? set.data?.count : rows.length
  return {
    /** Unknown until the server has counted the matches. */
    count,
    label: `${query ? 'matching' : 'selected'} ${(count === 1 ? model.verbose_name : model.verbose_name_plural).toLowerCase()}`,
    loading: queries.some((q) => q.isPending || q.isFetching),
    error: queries.find((q) => q.isError)?.error,
    /** Only a set can be counted again in place; picked rows have to be picked again. */
    recount: query ? () => void set.refetch() : undefined,
    update: (changes: RecordData): Promise<unknown> => query
      ? api.updateMatching(model.slug, query, changes, set.data!.etag)
      : api.bulkUpdate(model.slug, items(), changes),
    remove: (): Promise<unknown> => query
      ? api.deleteMatching(model.slug, query, set.data!.etag)
      : api.bulkDelete(model.slug, items()),
  }
}

function SelectionAlerts({ selection, error, done, onRecount }: {
  selection: ReturnType<typeof useSelection>
  error: Error | null
  /** Past participle for "nothing was …". */
  done: string
  onRecount: () => void
}) {
  const conflict = isConflict(error)
  return (
    <>
      {selection.error && (
        <Alert variant="destructive" role="alert">
          <AlertDescription>
            {selection.recount ? selection.error.message : `Could not load every selected record. ${selection.error.message}`}
          </AlertDescription>
        </Alert>
      )}
      {error && (
        <Alert variant="destructive" role="alert" data-testid={conflict ? 'conflict-alert' : undefined}>
          <AlertDescription className="grid gap-2">
            <span>
              {!conflict
                ? message(error)
                : selection.recount
                  ? `The matching records changed after they were counted. Nothing was ${done}.`
                  : `At least one selected record changed. Nothing was ${done}; close and select the records again.`}
            </span>
            {conflict && selection.recount && (
              <Button type="button" variant="outline" size="sm" className="w-fit" onClick={onRecount}>Count again</Button>
            )}
          </AlertDescription>
        </Alert>
      )}
    </>
  )
}

export function BulkUpdateDialog({
  model,
  selection: covers,
  onClose,
}: {
  model: ModelMeta
  selection: BulkSelection
  onClose: (updated: boolean) => void
}) {
  const editable = model.fields.filter((field) => field.editable)
  const [fieldName, setFieldName] = useState(editable[0]?.name ?? '')
  const [value, setValue] = useState('')
  const [setNull, setSetNull] = useState(false)
  const selection = useSelection(model, covers)
  const qc = useQueryClient()
  const models = useQuery({ queryKey: ['models'], queryFn: api.models })
  const field = editable.find((candidate) => candidate.name === fieldName)
  const related = field?.foreign_key
    ? models.data?.models.find((candidate) => candidate.slug === field.foreign_key?.model)
    : undefined

  const update = useMutation({
    mutationFn: () => selection.update(payload(field!, value, setNull)),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['records', model.slug] }),
        qc.invalidateQueries({ queryKey: ['choices', model.slug] }),
      ])
      onClose(true)
    },
  })
  const ready = !!selection.count && !selection.loading && !selection.error && !isConflict(update.error)

  return (
    <Dialog open onOpenChange={(open) => !open && !update.isPending && onClose(false)}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Update {selection.count ?? '…'} {selection.label}?</DialogTitle>
          <DialogDescription>
            Choose one field and value. The update is atomic: if any of these records changed or is invalid, none are updated.
          </DialogDescription>
        </DialogHeader>
        <SelectionAlerts selection={selection} error={update.error} done="updated"
          onRecount={() => { update.reset(); selection.recount?.() }} />
        {editable.length === 0 ? (
          <Alert role="alert"><AlertDescription>This model has no editable fields.</AlertDescription></Alert>
        ) : field && (
          <div className="grid gap-4">
            <div className="grid gap-2">
              <Label htmlFor="bulk-field">Field</Label>
              <select
                id="bulk-field"
                className="flex h-9 w-full rounded-md border border-input bg-transparent px-3 py-1 text-sm shadow-sm outline-none focus-visible:ring-1 focus-visible:ring-ring"
                value={fieldName}
                onChange={(event) => {
                  setFieldName(event.target.value)
                  setValue('')
                  setSetNull(false)
                }}
              >
                {editable.map((candidate) => <option key={candidate.name} value={candidate.name}>{candidate.label}</option>)}
              </select>
            </div>
            <div className="grid gap-2">
              <Label htmlFor="bulk-value">New value</Label>
              {related ? (
                <RelatedField
                  target={related}
                  value={value}
                  nullable={field.nullable}
                  onChange={setValue}
                  id="bulk-value"
                  name={field.name}
                  invalid={false}
                  errorId="bulk-value-error"
                />
              ) : field.kind === 'enum' ? (
                <select
                  id="bulk-value"
                  className="flex h-9 w-full rounded-md border border-input bg-transparent px-3 py-1 text-sm shadow-sm outline-none focus-visible:ring-1 focus-visible:ring-ring"
                  value={value}
                  onChange={(event) => setValue(event.target.value)}
                  disabled={setNull}
                >
                  <option value="">Select a value</option>
                  {field.choices.map((choice) => <option key={choice.value} value={choice.value}>{choice.label}</option>)}
                </select>
              ) : field.kind === 'boolean' ? (
                <select
                  id="bulk-value"
                  className="flex h-9 w-full rounded-md border border-input bg-transparent px-3 py-1 text-sm shadow-sm outline-none focus-visible:ring-1 focus-visible:ring-ring"
                  value={value}
                  onChange={(event) => setValue(event.target.value)}
                  disabled={setNull}
                >
                  <option value="">Select a value</option>
                  <option value="true">Yes</option>
                  <option value="false">No</option>
                </select>
              ) : field.kind === 'text' || field.kind === 'json' ? (
                <Textarea id="bulk-value" rows={5} value={value} onChange={(event) => setValue(event.target.value)} disabled={setNull} />
              ) : (
                <Input
                  id="bulk-value"
                  type={field.kind === 'integer' || field.kind === 'decimal' ? 'number' : field.kind === 'date' ? 'date' : field.kind === 'time' ? 'time' : field.kind === 'datetime' ? 'datetime-local' : 'text'}
                  step={field.kind === 'decimal' ? 'any' : undefined}
                  value={value}
                  onChange={(event) => setValue(event.target.value)}
                  disabled={setNull}
                />
              )}
              {field.nullable && (
                <div className="flex items-center gap-2">
                  <Checkbox id="bulk-null" checked={setNull} onCheckedChange={(checked) => setSetNull(checked === true)} />
                  <Label htmlFor="bulk-null">Set to null</Label>
                </div>
              )}
            </div>
          </div>
        )}
        <DialogFooter>
          <Button type="button" variant="outline" onClick={() => onClose(false)} disabled={update.isPending}>Cancel</Button>
          <Button
            type="button"
            onClick={() => update.mutate()}
            disabled={!field || !ready || update.isPending || (!setNull && value === '')}
          >
            {update.isPending ? 'Updating…' : `Update ${selection.count ?? ''}`}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

export function BulkDeleteDialog({
  model,
  selection: covers,
  onClose,
}: {
  model: ModelMeta
  selection: BulkSelection
  onClose: (deleted: boolean) => void
}) {
  const selection = useSelection(model, covers)
  const qc = useQueryClient()
  const remove = useMutation({
    mutationFn: () => selection.remove(),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['records', model.slug] }),
        qc.invalidateQueries({ queryKey: ['choices', model.slug] }),
      ])
      onClose(true)
    },
  })
  const ready = !!selection.count && !selection.loading && !selection.error && !isConflict(remove.error)

  return (
    <AlertDialog open onOpenChange={(open) => !open && !remove.isPending && onClose(false)}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>Delete {selection.count ?? '…'} {selection.label}?</AlertDialogTitle>
          <AlertDialogDescription>
            These records will be permanently deleted. If any of them changed or cannot be deleted, nothing is deleted.
          </AlertDialogDescription>
        </AlertDialogHeader>
        <SelectionAlerts selection={selection} error={remove.error} done="deleted"
          onRecount={() => { remove.reset(); selection.recount?.() }} />
        <AlertDialogFooter>
          <AlertDialogCancel disabled={remove.isPending}>Cancel</AlertDialogCancel>
          <Button
            variant="destructive"
            onClick={() => remove.mutate()}
            disabled={!ready || remove.isPending}
          >
            {remove.isPending ? 'Deleting…' : `Delete ${selection.count ?? ''}`}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
