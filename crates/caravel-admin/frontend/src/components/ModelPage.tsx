import { keepPreviousData, useQueries, useQuery } from '@tanstack/react-query'
import { tableFeatures, useTable, type ColumnDef } from '@tanstack/react-table'
import { ArrowDown, ArrowUp, ArrowUpDown, Eye, Pencil, Plus, Trash2 } from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { api, type FieldMeta, type ModelMeta, type RecordData } from '@/api'
import { DeleteDialog } from '@/components/DeleteDialog'
import { RecordDialog } from '@/components/RecordDialog'
import { recordLabel } from '@/components/RelatedField'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { useDebounced } from '@/hooks/useDebounced'

const PER_PAGE = 25
const features = tableFeatures({})

function CellValue({ field, value, related }: { field: FieldMeta; value: unknown; related?: string }) {
  if (value === null || value === undefined) return <span className="text-muted-foreground">—</span>
  if (field.kind === 'boolean') return <Badge variant={value ? 'default' : 'secondary'}>{value ? 'Yes' : 'No'}</Badge>
  const text = related ? `${related} (#${String(value)})` : String(value)
  return (
    <span className={field.kind === 'text' ? 'block max-w-md truncate' : undefined} title={field.kind === 'text' ? text : undefined}>
      {text}
    </span>
  )
}

export function ModelPage({ model, actions, recordId, navigateRecord }: {
  model: ModelMeta
  actions: string[]
  recordId: string | null
  navigateRecord: (id: string | null) => void
}) {
  const can = (a: string) => actions.includes(a)
  const pk = model.fields.find((f) => f.primary_key)!
  const [page, setPage] = useState(1)
  const [sort, setSort] = useState<string | null>(null)
  const [searchInput, setSearchInput] = useState('')
  const search = useDebounced(searchInput.trim())
  const [filters, setFilters] = useState<Record<string, string>>({})
  const [editing, setEditing] = useState<'new' | null>(null)
  const [deleting, setDeleting] = useState<RecordData | null>(null)
  const searchRef = useRef<HTMLInputElement>(null)

  const searchable = model.fields.some((f) => f.searchable)
  const filterable = model.fields.filter((f) => f.filterable)

  useEffect(() => {
    const shortcut = (event: KeyboardEvent) => {
      const target = event.target
      if (event.altKey || event.ctrlKey || event.metaKey || event.isComposing || editing || deleting || recordId !== null ||
          (target instanceof HTMLElement && (target.isContentEditable || target.closest('input, textarea, select, [role="dialog"]')))) return
      if (event.key === 'n' && actions.includes('add')) {
        event.preventDefault()
        setEditing('new')
      } else if (event.key === '/' && searchable) {
        event.preventDefault()
        searchRef.current?.focus()
      }
    }
    window.addEventListener('keydown', shortcut)
    return () => window.removeEventListener('keydown', shortcut)
  }, [actions, editing, deleting, recordId, searchable])

  const params = { page, perPage: PER_PAGE, sort, search, filters }
  const query = useQuery({
    queryKey: ['records', model.slug, params],
    queryFn: () => api.list(model.slug, params),
    placeholderData: keepPreviousData,
  })
  const models = useQuery({ queryKey: ['models'], queryFn: api.models })
  const data = query.data
  const references = model.fields.filter((f) => f.foreign_key && models.data?.models.some((m) => m.slug === f.foreign_key?.model))
  const relatedQueries = useQueries({
    queries: references.map((f) => {
      const ids = [...new Set((data?.results ?? []).map((r) => r[f.name]).filter((id) => id != null).map(String))]
      return {
        queryKey: ['choices', f.foreign_key!.model, ids],
        queryFn: () => ids.length ? api.choices(f.foreign_key!.model, ids) : Promise.resolve([] as RecordData[]),
      }
    }),
  })
  const relatedLabels = new Map<string, Map<string, string>>()
  references.forEach((f, index) => {
    const target = models.data?.models.find((m) => m.slug === f.foreign_key?.model)
    if (!target) return
    const pkName = target.fields.find((field) => field.primary_key)!.name
    relatedLabels.set(f.name, new Map((relatedQueries[index]?.data ?? []).map((r) => [String(r[pkName]), recordLabel(target, r)])))
  })
  const totalPages = data ? Math.max(1, Math.ceil(data.total / data.per_page)) : 1
  const isFiltered = search !== '' || Object.values(filters).some((v) => v !== '')

  const toggleSort = (name: string) => {
    setPage(1)
    setSort((s) => (s === name ? `-${name}` : s === `-${name}` ? null : name))
  }

  const columns = useMemo<ColumnDef<typeof features, RecordData>[]>(
    () =>
      model.fields.map((f) => ({
        id: f.name,
        accessorFn: (row: RecordData) => row[f.name],
        header: f.label,
        cell: (ctx: { getValue: () => unknown }) => <CellValue field={f} value={ctx.getValue()} />,
      })) as ColumnDef<typeof features, RecordData>[],
    [model],
  )

  const table = useTable<typeof features, RecordData>({
    features,
    columns,
    data: data?.results ?? [],
    getRowId: (r: RecordData) => String(r[pk.name]),
  })

  const fieldByName = (id: string) => model.fields.find((f) => f.name === id)!
  const ariaSort = (name: string) => (sort === name ? 'ascending' : sort === `-${name}` ? 'descending' : 'none')

  const from = data && data.total > 0 ? (data.page - 1) * data.per_page + 1 : 0
  const to = data ? Math.min(data.total, data.page * data.per_page) : 0

  return (
    <section aria-labelledby="model-title" className="grid gap-4">
      <div className="flex flex-wrap items-center gap-2">
        <h2 id="model-title" className="text-xl font-semibold">
          {model.verbose_name_plural}
        </h2>
        {data && <Badge variant="secondary">{data.total}</Badge>}
        {can('add') && (
          <Button className="ml-auto" onClick={() => setEditing('new')}>
            <Plus /> New {model.verbose_name.toLowerCase()}
          </Button>
        )}
      </div>

      {(searchable || filterable.length > 0) && (
        <div className="flex flex-wrap items-end gap-4" role="search">
          {searchable && (
            <div className="grid gap-1">
              <Label htmlFor="search">Search</Label>
              <Input
                ref={searchRef}
                id="search"
                type="search"
                className="w-64"
                placeholder={`Search ${model.verbose_name_plural.toLowerCase()}`}
                value={searchInput}
                onChange={(e) => {
                  setSearchInput(e.target.value)
                  setPage(1)
                }}
              />
            </div>
          )}
          {filterable.map((f) => (
            <div key={f.name} className="grid gap-1">
              <span id={`filter-${f.name}`} className="text-sm leading-none font-medium">
                {f.label}
              </span>
              {f.kind === 'boolean' ? (
                <div role="group" aria-labelledby={`filter-${f.name}`} className="flex gap-1">
                  {[
                    ['', 'All'],
                    ['true', 'Yes'],
                    ['false', 'No'],
                  ].map(([v, label]) => (
                    <Button
                      key={v}
                      type="button"
                      size="sm"
                      variant={(filters[f.name] ?? '') === v ? 'default' : 'outline'}
                      aria-pressed={(filters[f.name] ?? '') === v}
                      onClick={() => {
                        setFilters((s) => ({ ...s, [f.name]: v }))
                        setPage(1)
                      }}
                    >
                      {label}
                    </Button>
                  ))}
                </div>
              ) : (
                <Input
                  aria-labelledby={`filter-${f.name}`}
                  className="w-40"
                  value={filters[f.name] ?? ''}
                  onChange={(e) => {
                    setFilters((s) => ({ ...s, [f.name]: e.target.value }))
                    setPage(1)
                  }}
                />
              )}
            </div>
          ))}
        </div>
      )}

      {query.isError && (
        <Alert variant="destructive" role="alert">
          <AlertDescription>Could not load records. {query.error.message}</AlertDescription>
        </Alert>
      )}

      <div className="overflow-x-auto rounded-md border">
        <Table aria-busy={query.isFetching}>
          <TableHeader>
            <TableRow>
              {table.getHeaderGroups()[0]?.headers.map((h) => {
                const f = fieldByName(h.column.id)
                return (
                  <TableHead key={h.id} aria-sort={f.sortable ? ariaSort(f.name) : undefined}>
                    {f.sortable ? (
                      <Button variant="ghost" size="sm" className="-ml-3" onClick={() => toggleSort(f.name)}>
                        {f.label}
                        {sort === f.name ? <ArrowUp /> : sort === `-${f.name}` ? <ArrowDown /> : <ArrowUpDown className="opacity-50" />}
                      </Button>
                    ) : (
                      f.label
                    )}
                  </TableHead>
                )
              })}
              <TableHead className="text-right">Actions</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {query.isPending ? (
              Array.from({ length: 5 }, (_, i) => (
                <TableRow key={i}>
                  <TableCell colSpan={model.fields.length + 1}>
                    <Skeleton className="h-6 w-full" />
                  </TableCell>
                </TableRow>
              ))
            ) : data && data.results.length === 0 ? (
              <TableRow>
                <TableCell colSpan={model.fields.length + 1} className="h-32 text-center text-muted-foreground">
                  {isFiltered ? (
                    <>No {model.verbose_name_plural.toLowerCase()} match your search or filters.</>
                  ) : (
                    <>
                      No {model.verbose_name_plural.toLowerCase()} yet.{' '}
                      {can('add') && (
                        <Button variant="link" className="p-0" onClick={() => setEditing('new')}>
                          Create the first one
                        </Button>
                      )}
                    </>
                  )}
                </TableCell>
              </TableRow>
            ) : (
              table.getRowModel().rows.map((row) => (
                <TableRow key={row.id} data-testid={`row-${row.id}`}>
                  {row.getAllCells().map((cell) => (
                    <TableCell key={cell.id}>
                      <CellValue
                        field={fieldByName(cell.column.id)}
                        value={row.original[cell.column.id]}
                        related={relatedLabels.get(cell.column.id)?.get(String(row.original[cell.column.id]))}
                      />
                    </TableCell>
                  ))}
                  <TableCell className="text-right whitespace-nowrap">
                      {!can('change') && (
                        <Button variant="ghost" size="icon" aria-label={`View ${model.verbose_name} ${row.id}`}
                          onClick={() => navigateRecord(row.id)}><Eye /></Button>
                      )}
                      {can('change') && (
                        <Button variant="ghost" size="icon" aria-label={`Edit ${model.verbose_name} ${row.id}`} onClick={() => navigateRecord(row.id)}>
                          <Pencil />
                        </Button>
                      )}
                      {can('delete') && (
                        <Button variant="ghost" size="icon" aria-label={`Delete ${model.verbose_name} ${row.id}`} onClick={() => setDeleting(row.original)}>
                          <Trash2 />
                        </Button>
                      )}
                  </TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2 text-sm">
        <p aria-live="polite" className="text-muted-foreground">
          {data ? (data.total === 0 ? 'No results' : `Showing ${from}–${to} of ${data.total}`) : ' '}
        </p>
        <nav aria-label="Pagination" className="flex items-center gap-2">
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
      </div>

      {(editing === 'new' || recordId !== null) && (
        <RecordDialog key={recordId ?? 'new'} model={model} record={recordId === null ? null : { [pk.name]: recordId }}
          readOnly={recordId !== null && !can('change')}
          onClose={() => recordId === null ? setEditing(null) : navigateRecord(null)} />
      )}
      {deleting !== null && (
        <DeleteDialog
          model={model}
          record={deleting}
          onClose={(deleted) => {
            setDeleting(null)
            if (deleted && data && data.results.length === 1 && page > 1) setPage(page - 1)
          }}
        />
      )}
    </section>
  )
}
