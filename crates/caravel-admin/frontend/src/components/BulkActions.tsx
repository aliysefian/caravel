import { useMutation, useQueries, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import {
  api,
  ApiRequestError,
  isConflict,
  type BulkTarget,
  type FieldMeta,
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

function targets(model: ModelMeta, rows: RecordData[], loaded: ({ etag: string } | undefined)[]): BulkTarget[] {
  const pk = model.fields.find((field) => field.primary_key)!.name
  return rows.map((row, index) => ({ id: row[pk], etag: loaded[index]!.etag }))
}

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

function useCurrent(model: ModelMeta, rows: RecordData[]) {
  const pk = model.fields.find((field) => field.primary_key)!.name
  return useQueries({
    queries: rows.map((row) => ({
      queryKey: ['record', model.slug, row[pk], 'bulk'],
      queryFn: () => api.get(model.slug, row[pk]),
      staleTime: 0,
      gcTime: 0,
    })),
  })
}

export function BulkUpdateDialog({
  model,
  rows,
  onClose,
}: {
  model: ModelMeta
  rows: RecordData[]
  onClose: (updated: boolean) => void
}) {
  const editable = model.fields.filter((field) => field.editable)
  const [fieldName, setFieldName] = useState(editable[0]?.name ?? '')
  const [value, setValue] = useState('')
  const [setNull, setSetNull] = useState(false)
  const current = useCurrent(model, rows)
  const qc = useQueryClient()
  const models = useQuery({ queryKey: ['models'], queryFn: api.models })
  const field = editable.find((candidate) => candidate.name === fieldName)
  const loaded = current.map((query) => query.data)
  const loading = current.some((query) => query.isPending || query.isFetching)
  const loadError = current.find((query) => query.isError)?.error
  const related = field?.foreign_key
    ? models.data?.models.find((candidate) => candidate.slug === field.foreign_key?.model)
    : undefined

  const update = useMutation({
    mutationFn: () => api.bulkUpdate(model.slug, targets(model, rows, loaded), payload(field!, value, setNull)),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['records', model.slug] }),
        qc.invalidateQueries({ queryKey: ['choices', model.slug] }),
      ])
      onClose(true)
    },
  })

  return (
    <Dialog open onOpenChange={(open) => !open && !update.isPending && onClose(false)}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Update {rows.length} selected {rows.length === 1 ? model.verbose_name.toLowerCase() : model.verbose_name_plural.toLowerCase()}?</DialogTitle>
          <DialogDescription>
            Choose one field and value. The update is atomic: if any selected record changed or is invalid, none are updated.
          </DialogDescription>
        </DialogHeader>
        {loadError && (
          <Alert variant="destructive" role="alert">
            <AlertDescription>Could not load every selected record. {loadError.message}</AlertDescription>
          </Alert>
        )}
        {update.isError && (
          <Alert variant="destructive" role="alert" data-testid={isConflict(update.error) ? 'conflict-alert' : undefined}>
            <AlertDescription>
              {isConflict(update.error)
                ? 'At least one selected record changed. Nothing was updated; close and select the records again.'
                : message(update.error)}
            </AlertDescription>
          </Alert>
        )}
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
            disabled={!field || loading || !!loadError || update.isPending || (!setNull && value === '')}
          >
            {update.isPending ? 'Updating…' : `Update ${rows.length}`}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

export function BulkDeleteDialog({
  model,
  rows,
  onClose,
}: {
  model: ModelMeta
  rows: RecordData[]
  onClose: (deleted: boolean) => void
}) {
  const current = useCurrent(model, rows)
  const qc = useQueryClient()
  const loaded = current.map((query) => query.data)
  const loading = current.some((query) => query.isPending || query.isFetching)
  const loadError = current.find((query) => query.isError)?.error
  const remove = useMutation({
    mutationFn: () => api.bulkDelete(model.slug, targets(model, rows, loaded)),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['records', model.slug] }),
        qc.invalidateQueries({ queryKey: ['choices', model.slug] }),
      ])
      onClose(true)
    },
  })

  return (
    <AlertDialog open onOpenChange={(open) => !open && !remove.isPending && onClose(false)}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>Delete {rows.length} selected {rows.length === 1 ? model.verbose_name.toLowerCase() : model.verbose_name_plural.toLowerCase()}?</AlertDialogTitle>
          <AlertDialogDescription>
            These records will be permanently deleted. If any selected record changed or cannot be deleted, nothing is deleted.
          </AlertDialogDescription>
        </AlertDialogHeader>
        {loadError && (
          <Alert variant="destructive" role="alert">
            <AlertDescription>Could not load every selected record. {loadError.message}</AlertDescription>
          </Alert>
        )}
        {remove.isError && (
          <Alert variant="destructive" role="alert" data-testid={isConflict(remove.error) ? 'conflict-alert' : undefined}>
            <AlertDescription>
              {isConflict(remove.error)
                ? 'At least one selected record changed. Nothing was deleted; close and select the records again.'
                : message(remove.error)}
            </AlertDescription>
          </Alert>
        )}
        <AlertDialogFooter>
          <AlertDialogCancel disabled={remove.isPending}>Cancel</AlertDialogCancel>
          <Button
            variant="destructive"
            onClick={() => remove.mutate()}
            disabled={loading || !!loadError || remove.isPending}
          >
            {remove.isPending ? 'Deleting…' : `Delete ${rows.length}`}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
