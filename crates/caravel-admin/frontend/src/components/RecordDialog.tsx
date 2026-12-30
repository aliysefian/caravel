import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useState, type FormEvent } from 'react'
import {
  api,
  ApiRequestError,
  isConflict,
  NON_FIELD,
  type ModelMeta,
  type RecordData,
  type Versioned,
} from '@/api'
import { FileFields, FileLink } from '@/components/FileFields'
import { MergePanel } from '@/components/MergePanel'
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
import { compare, initial, isFile, mergedValues, toPayload, type Choices, type FormValues } from '@/lib/recordForm'

const isGone = (e: unknown) => e instanceof ApiRequestError && e.status === 404
const focusOnMount = (element: HTMLElement | null) => element?.focus()

/**
 * Create (record === null) or edit a record. Editing always loads the *current*
 * version first and sends its ETag back, so a save can never silently overwrite
 * a change someone else made in the meantime. When someone did, the form shows
 * how the versions differ and continues from the current one.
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
    // The form takes over from here; a version loaded behind its back would help nobody.
    refetchOnReconnect: false,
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
        ) : current.data === undefined ? (
          <Alert variant="destructive" role="alert">
            <AlertDescription>
              {isGone(current.error)
                ? 'This record no longer exists. It may have been deleted.'
                : `Could not load the record. ${current.error?.message}`}
            </AlertDescription>
          </Alert>
        ) : (
          readOnly ? (
            <div className="grid gap-3">
              <dl className="grid gap-3">
                {model.fields.map((field) => (
                  <div key={field.name} className="grid grid-cols-[minmax(0,8rem)_minmax(0,1fr)] gap-3 text-sm">
                    <dt className="text-muted-foreground">{field.label}</dt>
                    <dd className="min-w-0 break-words">
                      {isFile(field) && current.data.record[field.name] != null
                        ? <FileLink slug={model.slug} id={id} field={field} value={current.data.record[field.name]} />
                        : String(current.data.record[field.name] ?? '—')}
                    </dd>
                  </div>
                ))}
              </dl>
              <Button type="button" variant="outline" onClick={onClose}>Close</Button>
            </div>
          ) : (
            <RecordForm model={model} loaded={current.data} onClose={onClose}
              onRequestClose={requestClose} onDirtyChange={setDirty} />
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
}: {
  model: ModelMeta
  loaded: Versioned | null
  onClose: () => void
  onRequestClose: () => void
  onDirtyChange: (dirty: boolean) => void
}) {
  const qc = useQueryClient()
  const models = useQuery({ queryKey: ['models'], queryFn: api.models })
  const editable = model.fields.filter((f) => f.editable)
  const pk = model.fields.find((f) => f.primary_key)!.name
  /** The version the form edits, and whose ETag a save sends. A merge replaces it with the current one. */
  const [base, setBase] = useState(loaded)
  const [values, setValues] = useState<FormValues>(() => initial(editable, loaded?.record ?? null))
  const [merge, setMerge] = useState<{ latest: Versioned; choices: Choices } | null>(null)
  const [merged, setMerged] = useState(false)
  const baseline = initial(editable, base?.record ?? null)
  const dirty = Object.keys(baseline).some((key) => values[key] !== baseline[key])
  useEffect(() => onDirtyChange(dirty), [dirty, onDirtyChange])

  const files = model.fields.filter(isFile)
  /** A file was refused because of someone else's change: the same situation as a refused save. */
  const [fileConflict, setFileConflict] = useState(false)

  const latest = useMutation({ mutationFn: () => api.get(model.slug, base!.record[pk]) })
  const startMerge = () => latest.mutate(undefined, { onSuccess: (current) => setMerge({ latest: current, choices: {} }) })
  const save = useMutation({
    mutationFn: () => {
      const payload = toPayload(editable, values, base?.record ?? null)
      return base
        ? api.update(model.slug, base.record[pk], payload, base.etag).then(() => undefined)
        : api.create(model.slug, payload).then(() => undefined)
    },
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['records', model.slug] }),
        qc.invalidateQueries({ queryKey: ['choices', model.slug] }),
      ])
      onClose()
    },
    onError: (error) => {
      if (isConflict(error)) startMerge()
    },
  })
  /** Continue from the current version with `next` in the form. */
  const rebase = (current: Versioned, next: FormValues) => {
    setBase(current)
    setValues(next)
    setMerge(null)
    setFileConflict(false)
    save.reset()
    latest.reset()
  }
  /** Discards what the user entered, so only on request. */
  const loadLatest = () => latest.mutate(undefined, {
    onSuccess: (current) => {
      rebase(current, initial(editable, current.record))
      setMerged(false)
    },
    // Deleted meanwhile: back to the form, which still holds what the user entered.
    onError: (error) => { if (isGone(error)) setMerge(null) },
  })
  const diffs = merge ? compare(model.fields, base!.record, values, merge.latest.record) : []
  const unsettled = diffs.some((d) => d.outcome === 'conflict' && !merge?.choices[d.field.name])
  const finishMerge = () => {
    if (!merge || unsettled) return
    rebase(merge.latest, mergedValues(editable, values, merge.latest.record, diffs, merge.choices))
    setMerged(true)
  }

  const gone = base !== null && (isGone(save.error) || isGone(latest.error))
  const conflict = (isConflict(save.error) || fileConflict) && !gone
  const errors = save.error instanceof ApiRequestError ? save.error.fields : {}
  const generalMessages = conflict || gone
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
    if (merge) finishMerge()
    else save.mutate()
  }
  const set = (name: string, v: string | boolean) => setValues((s) => ({ ...s, [name]: v }))

  return (
    <form onSubmit={submit} onKeyDown={(e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
        e.preventDefault()
        if (!save.isPending && !latest.isPending && !merge && !gone) save.mutate()
      }
    }} className="grid gap-4" noValidate>
      {gone && (
        <Alert variant="destructive" role="alert" data-testid="gone-alert">
          <AlertDescription>
            This {model.verbose_name.toLowerCase()} no longer exists, or you can no longer open it. Your changes cannot
            be saved. They are still below, so that you can copy them.
          </AlertDescription>
        </Alert>
      )}
      {conflict && (
        <Alert variant="destructive" role="alert" data-testid="conflict-alert">
          <AlertDescription className="grid gap-2">
            <span>
              Someone else changed this {model.verbose_name.toLowerCase()} after you opened it. Your changes were
              not saved; they are still here.{' '}
              {latest.isError
                ? `The current version could not be loaded. ${latest.error.message}`
                : merge
                  ? 'Combine them below, or load the latest version and discard them.'
                  : 'Loading the current version…'}
            </span>
            <div className="flex flex-wrap gap-2">
              {latest.isError && !merge && (
                <Button type="button" variant="outline" size="sm" onClick={startMerge}>Try again</Button>
              )}
              <Button type="button" variant="outline" size="sm" onClick={loadLatest}>
                Load latest version
              </Button>
            </div>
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

      {merged && !merge && (
        <p ref={focusOnMount} tabIndex={-1} className="rounded-md border p-3 text-sm outline-none" data-testid="merged-note">
          Your changes are combined with the current version. Nothing is saved yet: check the fields, then save.
        </p>
      )}
      {merge ? (
        <MergePanel diffs={diffs} choices={merge.choices} models={models.data?.models ?? []}
          onChoose={(field, side) => setMerge({ ...merge, choices: { ...merge.choices, [field]: side } })} />
      ) : editable.map((f) => {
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

      {files.length > 0 && !merge && (base === null ? (
        <p className="text-sm text-muted-foreground">
          {files.map((f) => f.label).join(' and ')}: save the {model.verbose_name.toLowerCase()} first, then open it
          again to add files.
        </p>
      ) : (
        <FileFields slug={model.slug} id={base.record[pk]} fields={files} version={base}
          disabled={save.isPending || latest.isPending || gone || conflict}
          onSaved={(next) => {
            // Only the file differs from the version the form edits, so what the user entered stays as it is.
            setBase(next)
            void qc.invalidateQueries({ queryKey: ['records', model.slug] })
          }}
          onConflict={() => { setFileConflict(true); startMerge() }} />
      ))}

      <DialogFooter>
        <Button type="button" variant="outline" onClick={onRequestClose} disabled={save.isPending}>
          Cancel
        </Button>
        {merge ? (
          <Button type="submit" disabled={unsettled}>Continue with these values</Button>
        ) : (
          <Button type="submit" disabled={save.isPending || latest.isPending || gone}>
            {save.isPending ? 'Saving…' : 'Save'}
          </Button>
        )}
      </DialogFooter>
    </form>
  )
}
