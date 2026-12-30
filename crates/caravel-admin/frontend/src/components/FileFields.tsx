import { useMutation } from '@tanstack/react-query'
import { FileText, Trash2, Upload } from 'lucide-react'
import { useRef, useState } from 'react'
import { api, ApiRequestError, isConflict, type FieldMeta, type RecordData, type Versioned } from '@/api'
import { Button } from '@/components/ui/button'
import { fileName, isFile } from '@/lib/recordForm'

const size = (bytes: number) =>
  bytes >= 1024 * 1024 ? `${+(bytes / 1024 / 1024).toFixed(1)} MB` : `${Math.max(1, Math.round(bytes / 1024))} KB`

/** A link to a stored file. Images open in the browser, everything else is downloaded. */
export function FileLink({ slug, id, field, value }: { slug: string; id: unknown; field: FieldMeta; value: unknown }) {
  return (
    <a href={api.fileUrl(slug, id, field.name, String(value))} target="_blank" rel="noreferrer"
      className="break-all underline underline-offset-4" onClick={(e) => e.stopPropagation()}>
      {fileName(value)}
    </a>
  )
}

/**
 * The files of an existing record. Unlike the rest of the form each change is saved at once: a file is sent on its
 * own, with the ETag of the version the form edits, and the answer becomes that version.
 */
export function FileFields({ slug, id, fields, version, disabled, onSaved, onConflict }: {
  slug: string
  id: unknown
  fields: FieldMeta[]
  version: Versioned
  disabled: boolean
  onSaved: (next: Versioned) => void
  onConflict: () => void
}) {
  const [busy, setBusy] = useState(false)
  return fields.filter(isFile).map((field) => (
    <FileInput key={field.name} slug={slug} id={id} field={field} version={version} disabled={disabled || busy}
      onBusy={setBusy} onSaved={onSaved} onConflict={onConflict} />
  ))
}

function FileInput({ slug, id, field, version, disabled, onBusy, onSaved, onConflict }: {
  slug: string
  id: unknown
  field: FieldMeta
  version: { record: RecordData; etag: string }
  disabled: boolean
  onBusy: (busy: boolean) => void
  onSaved: (next: Versioned) => void
  onConflict: () => void
}) {
  const input = useRef<HTMLInputElement>(null)
  const [tooLarge, setTooLarge] = useState<string | null>(null)
  const [done, setDone] = useState('')
  const change = useMutation({
    /** `null` removes the file. */
    mutationFn: (file: File | null) => api.setFile(slug, id, field.name, file, version.etag),
    onMutate: () => { onBusy(true); setDone('') },
    onSuccess: (next, file) => {
      setDone(file ? `${field.label} saved.` : `${field.label} removed.`)
      onSaved(next)
    },
    onError: (e) => { if (isConflict(e)) onConflict() },
    onSettled: () => onBusy(false),
  })
  const value = version.record[field.name]
  const label = field.label.toLowerCase()
  const htmlId = `file-${field.name}`
  const failure = change.error
  const error = tooLarge ?? (failure && !isConflict(failure)
    ? (failure instanceof ApiRequestError && failure.fields.file?.join(' ')) || failure.message
    : null)
  const pick = (file: File | undefined) => {
    if (!file) return
    // Only a courtesy; the server enforces the limit.
    const over = field.max_bytes !== null && file.size > field.max_bytes
    setTooLarge(over ? `This file is ${size(file.size)}. At most ${size(field.max_bytes!)} are allowed.` : null)
    if (!over) change.mutate(file)
  }

  return (
    <div className="grid gap-2" data-testid={htmlId} role="group" aria-labelledby={`${htmlId}-label`}>
      <p id={`${htmlId}-label`} className="text-sm font-medium">{field.label}</p>
      {value != null && (
        <div className="flex items-center gap-3 rounded-md border p-2 text-sm">
          {field.kind === 'image'
            ? <img src={api.fileUrl(slug, id, field.name, String(value))} alt={`Current ${label}`}
                className="h-16 max-w-32 rounded object-contain" />
            : <FileText aria-hidden="true" className="size-5 shrink-0" />}
          <span className="min-w-0 flex-1"><FileLink slug={slug} id={id} field={field} value={value} /></span>
          <Button type="button" variant="ghost" size="sm" disabled={disabled} onClick={() => change.mutate(null)}
            aria-label={`Remove ${label}`}>
            <Trash2 aria-hidden="true" /> Remove
          </Button>
        </div>
      )}
      <input ref={input} id={htmlId} type="file" className="sr-only" tabIndex={-1} aria-label={`Choose ${label}`}
        accept={field.accept.map((e) => (e === 'jpg' ? '.jpg,.jpeg' : `.${e}`)).join(',')}
        disabled={disabled}
        onChange={(e) => {
          pick(e.target.files?.[0])
          // The same file can be chosen again after an error.
          e.target.value = ''
        }} />
      <div className="flex flex-wrap items-center gap-3">
        <Button type="button" variant="outline" size="sm" disabled={disabled} onClick={() => input.current?.click()}
          aria-describedby={`${htmlId}-hint${error ? ` ${htmlId}-error` : ''}`}>
          <Upload aria-hidden="true" />
          {change.isPending ? 'Saving…' : value == null ? `Upload ${label}` : `Replace ${label}`}
        </Button>
        <span id={`${htmlId}-hint`} className="text-xs text-muted-foreground">
          {field.accept.join(', ')}{field.max_bytes !== null && `, at most ${size(field.max_bytes)}`}. Saved at once.
        </span>
      </div>
      <p role="status" className="sr-only">{done}</p>
      {error && <p id={`${htmlId}-error`} role="alert" className="text-sm text-destructive">{error}</p>}
    </div>
  )
}
