import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { api, type ModelMeta, type RecordData } from '@/api'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { useDebounced } from '@/hooks/useDebounced'

export function recordLabel(model: ModelMeta, record: RecordData): string {
  const field = model.fields.find((f) => f.searchable && f.kind === 'string')
    ?? model.fields.find((f) => f.kind === 'string')
  const value = field && record[field.name]
  return value == null || value === '' ? String(record[model.fields.find((f) => f.primary_key)!.name]) : String(value)
}

export function RelatedField({
  target, value, nullable, onChange, id, name, invalid, errorId,
}: {
  target: ModelMeta
  value: string
  nullable: boolean
  onChange: (value: string) => void
  id: string
  name: string
  invalid: boolean
  errorId: string
}) {
  const [page, setPage] = useState(1)
  const [input, setInput] = useState('')
  const search = useDebounced(input.trim())
  const searchable = target.fields.some((f) => f.searchable)
  const pk = target.fields.find((f) => f.primary_key)!.name
  const records = useQuery({
    queryKey: ['records', target.slug, 'choices', page, search],
    queryFn: () => api.list(target.slug, { page, perPage: 25, sort: null, search: searchable ? search : '', filters: {}, ranges: {} }),
  })
  const selected = useQuery({
    queryKey: ['choices', target.slug, value],
    queryFn: () => api.choices(target.slug, [value]),
    enabled: value !== '',
  })
  const options = records.data?.results ?? []
  const inPage = options.some((r) => String(r[pk]) === value)
  const selectedRecord = selected.data?.[0]
  const pages = Math.max(1, Math.ceil((records.data?.total ?? 0) / 25))

  return (
    <div className="grid gap-2">
      {searchable && (
        <Input
          type="search"
          aria-label={`Search ${target.verbose_name_plural}`}
          value={input}
          onKeyDown={(e) => { if (e.key === 'Enter') e.preventDefault() }}
          onChange={(e) => { setInput(e.target.value); setPage(1) }}
        />
      )}
      <select
        id={id}
        name={name}
        aria-invalid={invalid || undefined}
        aria-describedby={invalid ? errorId : undefined}
        className="border-input bg-background h-9 w-full rounded-md border px-3 text-sm"
        value={value}
        onChange={(e) => onChange(e.target.value)}
      >
        <option value="">{nullable ? 'None' : 'Select a record'}</option>
        {value !== '' && !inPage && (
          <option value={value}>{selectedRecord ? recordLabel(target, selectedRecord) : `#${value}`}</option>
        )}
        {options.map((record) => (
          <option key={String(record[pk])} value={String(record[pk])}>
            {recordLabel(target, record)} (#{String(record[pk])})
          </option>
        ))}
      </select>
      {records.isError && <p role="alert" className="text-sm text-destructive">Could not load related records.</p>}
      {pages > 1 && (
        <div className="flex items-center justify-between gap-2 text-sm">
          <Button type="button" size="sm" variant="outline" disabled={page <= 1} onClick={() => setPage((p) => p - 1)}>Previous</Button>
          <span>{page} / {pages}</span>
          <Button type="button" size="sm" variant="outline" disabled={page >= pages} onClick={() => setPage((p) => p + 1)}>Next</Button>
        </div>
      )}
    </div>
  )
}
