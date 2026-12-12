import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useState, type FormEvent } from 'react'
import {
  api,
  ApiRequestError,
  isConflict,
  NON_FIELD,
  type FieldMeta,
  type ModelMeta,
  type RecordData,
} from '@/api'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { AlertDialog, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter,
  AlertDialogHeader, AlertDialogTitle } from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { RelatedField } from '@/components/RelatedField'
import { Skeleton } from '@/components/ui/skeleton'
import { Textarea } from '@/components/ui/textarea'

type FormValues = Record<string, string | boolean>

function localDateTime(raw: unknown): string {
  const parsed = new Date(String(raw))
  if (Number.isNaN(parsed.getTime())) return String(raw)
  const shifted = new Date(parsed.getTime() - parsed.getTimezoneOffset() * 60_000)
  return shifted.toISOString().slice(0, 16)
}

function initial(fields: FieldMeta[], record: RecordData | null): FormValues {
  const v: FormValues = {}
  for (const f of fields) {
    const raw = record?.[f.name]
    v[f.name] = f.kind === 'boolean'
      ? raw === true
      : raw === null || raw === undefined
        ? ''
        : f.kind === 'json'
          ? JSON.stringify(raw, null, 2)
          : f.kind === 'datetime'
            ? localDateTime(raw)
            : String(raw)
  }
  return v
}

/** Convert form state to a JSON payload; the server remains the authority on validity. */
function toPayload(fields: FieldMeta[], values: FormValues): RecordData {
  const out: RecordData = {}
  for (const f of fields) {
    const v = values[f.name]
    if (f.kind === 'boolean') {
      out[f.name] = v === true
    } else if (v === '') {
      if (f.nullable) out[f.name] = null
      else if (f.kind !== 'integer') out[f.name] = '' // let the server say "blank"
      // empty non-nullable integer: omit so the server reports "required"
    } else if (f.kind === 'integer') {
      out[f.name] = Number(v)
    } else if (f.kind === 'json') {
      try {
        out[f.name] = JSON.parse(String(v))
      } catch {
        out[f.name] = v
      }
    } else if (f.kind === 'datetime') {
      out[f.name] = new Date(String(v)).toISOString()
    } else {
      out[f.name] = v
    }
  }
  return out
}

/**
 * Create (record === null) or edit a record. Editing always loads the *current*
 * version first and sends its ETag back, so a save can never silently overwrite
 * a change someone else made in the meantime.
 */
export function RecordDialog({
  model,
  record,
  onClose,
  readOnly = false,
}: {
  model: ModelMeta
  record: RecordData | null
  onClose: () => void
  readOnly?: boolean
}) {
  const pk = model.fields.find((f) => f.primary_key)!.name
  const id = record?.[pk]
  const isNew = record === null
  const [dirty, setDirty] = useState(false)
  const [confirmClose, setConfirmClose] = useState(false)
  const requestClose = () => dirty ? setConfirmClose(true) : onClose()
  useEffect(() => {
    if (!dirty) return
    const warn = (event: BeforeUnloadEvent) => { event.preventDefault() }
    window.addEventListener('beforeunload', warn)
    return () => window.removeEventListener('beforeunload', warn)
  }, [dirty])
  const current = useQuery({
    queryKey: ['record', model.slug, id],
    queryFn: () => api.get(model.slug, id),
    enabled: !isNew,
    staleTime: 0,
    gcTime: 0,
  })

  return (
    <Dialog open onOpenChange={(o) => !o && requestClose()}>
      <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-xl" onEscapeKeyDown={(e) => confirmClose && e.preventDefault()}>
        <DialogHeader>
          <DialogTitle>{isNew ? `New ${model.verbose_name.toLowerCase()}` : `${readOnly ? 'View' : 'Edit'} ${model.verbose_name.toLowerCase()}`}</DialogTitle>
          <DialogDescription>
            {isNew ? 'Fill in the fields below.' : `Changing ${model.verbose_name.toLowerCase()} ${String(id)}.`}
          </DialogDescription>
        </DialogHeader>

        {isNew ? (
          <RecordForm model={model} loaded={null} onClose={onClose} onRequestClose={requestClose} onDirtyChange={setDirty} />
        ) : current.isPending ? (
          <div role="status" className="grid gap-3">
            <span className="sr-only">Loading the latest version…</span>
            <Skeleton className="h-9" />
            <Skeleton className="h-24" />
          </div>
        ) : current.isError ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>
              {current.error instanceof ApiRequestError && current.error.status === 404
                ? 'This record no longer exists. It may have been deleted.'
                : `Could not load the record. ${current.error.message}`}
            </AlertDescription>
          </Alert>
        ) : (
          // key: when "Load latest version" refetches, the form is rebuilt from the new data.
          readOnly ? (
            <div className="grid gap-3">
              <dl className="grid gap-3">
                {model.fields.map((field) => (
                  <div key={field.name} className="grid grid-cols-[minmax(0,8rem)_minmax(0,1fr)] gap-3 text-sm">
                    <dt className="text-muted-foreground">{field.label}</dt>
                    <dd className="min-w-0 break-words">{String(current.data.record[field.name] ?? '—')}</dd>
                  </div>
                ))}
              </dl>
              <Button type="button" variant="outline" onClick={onClose}>Close</Button>
            </div>
          ) : (
            <RecordForm key={current.data.etag} model={model} loaded={current.data} onClose={onClose}
              onRequestClose={requestClose} onDirtyChange={setDirty} onReload={() => current.refetch()} />
          )
        )}
      </DialogContent>
      <AlertDialog open={confirmClose} onOpenChange={setConfirmClose}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Discard your changes?</AlertDialogTitle>
            <AlertDialogDescription>The edits in this form have not been saved.</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Keep editing</AlertDialogCancel>
            <Button variant="destructive" onClick={onClose}>Discard changes</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Dialog>
  )
}

function RecordForm({
  model,
  loaded,
  onClose,
  onRequestClose,
  onDirtyChange,
  onReload,
}: {
  model: ModelMeta
  loaded: { record: RecordData; etag: string } | null
  onClose: () => void
  onRequestClose: () => void
  onDirtyChange: (dirty: boolean) => void
  onReload?: () => void
}) {
  const qc = useQueryClient()
  const models = useQuery({ queryKey: ['models'], queryFn: api.models })
  const editable = model.fields.filter((f) => f.editable)
  const pk = model.fields.find((f) => f.primary_key)!.name
  const [values, setValues] = useState<FormValues>(() => initial(editable, loaded?.record ?? null))
  const baseline = initial(editable, loaded?.record ?? null)
  const dirty = Object.keys(baseline).some((key) => values[key] !== baseline[key])
  useEffect(() => onDirtyChange(dirty), [dirty, onDirtyChange])

  const save = useMutation({
    mutationFn: () => {
      const payload = toPayload(editable, values)
      return loaded
        ? api.update(model.slug, loaded.record[pk], payload, loaded.etag).then(() => undefined)
        : api.create(model.slug, payload).then(() => undefined)
    },
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['records', model.slug] }),
        qc.invalidateQueries({ queryKey: ['choices', model.slug] }),
      ])
      onClose()
    },
  })

  const conflict = isConflict(save.error)
  const errors = save.error instanceof ApiRequestError ? save.error.fields : {}
  const generalMessages = conflict
    ? []
    : [
        ...(errors[NON_FIELD] ?? []),
        ...(save.error && !(save.error instanceof ApiRequestError && save.error.code === 'validation_error')
          ? [save.error.message]
          : []),
      ]
  const invalidCount = Object.keys(errors).filter((k) => k !== NON_FIELD).length

  const submit = (e: FormEvent) => {
    e.preventDefault()
    save.mutate()
  }
  const set = (name: string, v: string | boolean) => setValues((s) => ({ ...s, [name]: v }))

  return (
    <form onSubmit={submit} onKeyDown={(e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
        e.preventDefault()
        if (!save.isPending) save.mutate()
      }
    }} className="grid gap-4" noValidate>
      {conflict && (
        <Alert variant="destructive" role="alert" data-testid="conflict-alert">
          <AlertDescription className="grid gap-2">
            <span>
              Someone else changed this {model.verbose_name.toLowerCase()} after you opened it. Your changes were
              not saved.
            </span>
            {onReload && (
              <Button type="button" variant="outline" size="sm" className="w-fit" onClick={onReload}>
                Load latest version
              </Button>
            )}
          </AlertDescription>
        </Alert>
      )}
      {(generalMessages.length > 0 || invalidCount > 0) && (
        <Alert variant="destructive" role="alert">
          <AlertDescription>
            {generalMessages.length > 0
              ? generalMessages.join(' ')
              : `Please correct ${invalidCount} field${invalidCount === 1 ? '' : 's'} below.`}
          </AlertDescription>
        </Alert>
      )}

      {editable.map((f) => {
        const id = `field-${f.name}`
        const errId = `${id}-error`
        const fieldErrors = errors[f.name]
        const invalid = !!fieldErrors?.length
        const common = {
          id,
          name: f.name,
          'aria-invalid': invalid || undefined,
          'aria-describedby': invalid ? errId : undefined,
        }
        const text = values[f.name] as string
        return (
          <div key={f.name} className="grid gap-2">
            {f.kind === 'boolean' ? (
              <div className="flex items-center gap-2">
                <Checkbox {...common} checked={values[f.name] === true} onCheckedChange={(c) => set(f.name, c === true)} />
                <Label htmlFor={id}>{f.label}</Label>
              </div>
            ) : (
              <>
                <Label htmlFor={id}>
                  {f.label}
                  {!f.nullable && <span aria-hidden="true"> *</span>}
                </Label>
                {f.foreign_key && models.data?.models.find((m) => m.slug === f.foreign_key?.model) ? (
                  <RelatedField
                    target={models.data.models.find((m) => m.slug === f.foreign_key?.model)!}
                    value={text}
                    nullable={f.nullable}
                    onChange={(v) => set(f.name, v)}
                    id={id}
                    name={f.name}
                    invalid={invalid}
                    errorId={errId}
                  />
                ) : f.kind === 'enum' ? (
                  <select
                    {...common}
                    className="flex h-9 w-full rounded-md border border-input bg-transparent px-3 py-1 text-sm shadow-sm outline-none focus-visible:ring-1 focus-visible:ring-ring"
                    value={text}
                    onChange={(e) => set(f.name, e.target.value)}
                  >
                    {f.nullable && <option value="">None</option>}
                    {f.choices.map((choice) => (
                      <option key={choice.value} value={choice.value}>{choice.label}</option>
                    ))}
                  </select>
                ) : f.kind === 'text' || f.kind === 'json' ? (
                  <Textarea {...common} rows={6} value={text} onChange={(e) => set(f.name, e.target.value)}
                    maxLength={f.max_length ?? undefined} />
                ) : (
                  <Input
                    {...common}
                    type={f.kind === 'integer' || f.kind === 'decimal' ? 'number' : f.kind === 'date' ? 'date' : f.kind === 'time' ? 'time' : f.kind === 'datetime' ? 'datetime-local' : 'text'}
                    inputMode={f.kind === 'integer' ? 'numeric' : f.kind === 'decimal' ? 'decimal' : undefined}
                    step={f.kind === 'decimal' ? 'any' : undefined}
                    min={f.kind !== 'datetime' ? f.min_value ?? undefined : undefined}
                    max={f.kind !== 'datetime' ? f.max_value ?? undefined : undefined}
                    value={text}
                    onChange={(e) => set(f.name, e.target.value)}
                    // Convenience only; the server enforces the limit.
                    maxLength={f.max_length ?? undefined}
                  />
                )}
                {f.max_length !== null && (
                  <p className="text-xs text-muted-foreground">
                    {text.length} / {f.max_length}
                  </p>
                )}
              </>
            )}
            {invalid && (
              <p id={errId} role="alert" className="text-sm text-destructive">
                {fieldErrors.join(' ')}
              </p>
            )}
          </div>
        )
      })}

      <DialogFooter>
        <Button type="button" variant="outline" onClick={onRequestClose} disabled={save.isPending}>
          Cancel
        </Button>
        <Button type="submit" disabled={save.isPending}>
          {save.isPending ? 'Saving…' : 'Save'}
        </Button>
      </DialogFooter>
    </form>
  )
}
