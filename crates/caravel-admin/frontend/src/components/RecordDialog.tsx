import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState, type FormEvent } from 'react'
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
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { RelatedField } from '@/components/RelatedField'
import { Skeleton } from '@/components/ui/skeleton'
import { Textarea } from '@/components/ui/textarea'

type FormValues = Record<string, string | boolean>

function initial(fields: FieldMeta[], record: RecordData | null): FormValues {
  const v: FormValues = {}
  for (const f of fields) {
    const raw = record?.[f.name]
    v[f.name] = f.kind === 'boolean' ? raw === true : raw === null || raw === undefined ? '' : String(raw)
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
}: {
  model: ModelMeta
  record: RecordData | null
  onClose: () => void
}) {
  const pk = model.fields.find((f) => f.primary_key)!.name
  const id = record?.[pk]
  const isNew = record === null
  const current = useQuery({
    queryKey: ['record', model.slug, id],
    queryFn: () => api.get(model.slug, id),
    enabled: !isNew,
    staleTime: 0,
    gcTime: 0,
  })

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{isNew ? `New ${model.verbose_name.toLowerCase()}` : `Edit ${model.verbose_name.toLowerCase()}`}</DialogTitle>
          <DialogDescription>
            {isNew ? 'Fill in the fields below.' : `Changing ${model.verbose_name.toLowerCase()} ${String(id)}.`}
          </DialogDescription>
        </DialogHeader>

        {isNew ? (
          <RecordForm model={model} loaded={null} onClose={onClose} />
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
          <RecordForm
            key={current.data.etag}
            model={model}
            loaded={current.data}
            onClose={onClose}
            onReload={() => current.refetch()}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

function RecordForm({
  model,
  loaded,
  onClose,
  onReload,
}: {
  model: ModelMeta
  loaded: { record: RecordData; etag: string } | null
  onClose: () => void
  onReload?: () => void
}) {
  const qc = useQueryClient()
  const models = useQuery({ queryKey: ['models'], queryFn: api.models })
  const editable = model.fields.filter((f) => f.editable)
  const pk = model.fields.find((f) => f.primary_key)!.name
  const [values, setValues] = useState<FormValues>(() => initial(editable, loaded?.record ?? null))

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
    <form onSubmit={submit} className="grid gap-4" noValidate>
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
                ) : f.kind === 'text' ? (
                  <Textarea {...common} rows={6} value={text} onChange={(e) => set(f.name, e.target.value)} />
                ) : (
                  <Input
                    {...common}
                    type={f.kind === 'integer' ? 'number' : 'text'}
                    inputMode={f.kind === 'integer' ? 'numeric' : undefined}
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
        <Button type="button" variant="outline" onClick={onClose} disabled={save.isPending}>
          Cancel
        </Button>
        <Button type="submit" disabled={save.isPending}>
          {save.isPending ? 'Saving…' : 'Save'}
        </Button>
      </DialogFooter>
    </form>
  )
}
