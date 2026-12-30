import { keepPreviousData, useMutation, useQueries, useQuery } from '@tanstack/react-query'
import { tableFeatures, useTable, type ColumnDef } from '@tanstack/react-table'
import { ArrowDown, ArrowUp, ArrowUpDown, Download, Eye, Pencil, Plus, Trash2 } from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { api, ApiRequestError, type FieldMeta, type ModelMeta, type RecordData } from '@/api'
import { BulkDeleteDialog, BulkUpdateDialog, type BulkSelection } from '@/components/BulkActions'
import { ColumnChooser } from '@/components/ColumnChooser'
import { DeleteDialog } from '@/components/DeleteDialog'
import { RecordDialog } from '@/components/RecordDialog'
import { FileLink } from '@/components/FileFields'
import { recordLabel } from '@/components/RelatedField'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Skeleton } from '@/components/ui/skeleton'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'
import { isFile } from '@/lib/recordForm'
import { useDebounced } from '@/hooks/useDebounced'

const PER_PAGE = 25
const features = tableFeatures({})
const rangeKinds = new Set<FieldMeta['kind']>(['integer', 'date', 'time', 'datetime', 'decimal'])

function rangeInputType(kind: FieldMeta['kind']) {
  if (kind === 'date') return 'date'
  if (kind === 'time') return 'time'
  if (kind === 'datetime') return 'text'
  return 'number'
}

function initialColumns(model: ModelMeta) {
  const key = `caravel.admin.columns.${model.slug}`
  let saved: unknown = null
  try {
    saved = JSON.parse(localStorage.getItem(key) ?? 'null')
  } catch {
    saved = null
  }
  const allowed = new Set(model.fields.map((field) => field.name))
  const selected = Array.isArray(saved) ? saved.filter((name): name is string => typeof name === 'string' && allowed.has(name)) : []
  if (selected.length === 0) return model.fields.map((field) => field.name)
  for (const field of model.fields) if (field.primary_key && !selected.includes(field.name)) selected.unshift(field.name)
  return selected
}

function CellValue({ field, value, related, slug, id }: {
  field: FieldMeta
  value: unknown
  related?: string
  slug: string
  id: unknown
}) {
  if (value === null || value === undefined) return <span className="text-muted-foreground">—</span>
  if (field.kind === 'boolean') return <Badge variant={value ? 'default' : 'secondary'}>{value ? 'Yes' : 'No'}</Badge>
  if (isFile(field)) return <FileLink slug={slug} id={id} field={field} value={value} />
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
  const [filters, setFilters] = useState<Record<string, string[]>>({})
  const [ranges, setRanges] = useState<Record<string, { gte?: string; lte?: string }>>({})
  const [visibleColumns, setVisibleColumns] = useState<string[]>(() => initialColumns(model))
  const [editing, setEditing] = useState<'new' | null>(null)
  const [deleting, setDeleting] = useState<RecordData | null>(null)
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set())
  /** Every match is selected: the query it was counted for, and the server's count. */
  const [matching, setMatching] = useState<{ key: string; count: number } | null>(null)
  const [bulkAction, setBulkAction] = useState<'update' | 'delete' | null>(null)
  const [exportNote, setExportNote] = useState<string | null>(null)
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

  useEffect(() => {
    localStorage.setItem(`caravel.admin.columns.${model.slug}`, JSON.stringify(visibleColumns))
  }, [model.slug, visibleColumns])

  const visibleFields = model.fields.filter((field) => visibleColumns.includes(field.name))
  const params = { page, perPage: PER_PAGE, sort, search, filters, ranges }
  const query = useQuery({
    queryKey: ['records', model.slug, params],
    queryFn: () => api.list(model.slug, params),
    placeholderData: keepPreviousData,
  })
  const models = useQuery({ queryKey: ['models'], queryFn: api.models })
  const data = query.data
  const selectable = can('change') || can('delete')
  const pageIds = (data?.results ?? []).map((record) => String(record[pk.name])).join('\0')
  useEffect(() => {
    const visible = new Set(pageIds ? pageIds.split('\0') : [])
    setSelectedIds((current) => new Set([...current].filter((id) => visible.has(id))))
  }, [pageIds])
  const matchQuery = { search, filters, ranges }
  const matchKey = JSON.stringify(matchQuery)
  // Another search or filter is another set: the selection does not carry over.
  const everyMatch = matching?.key === matchKey ? matching : null
  const selectMatching = useMutation({
    mutationFn: async () => ({ key: matchKey, count: (await api.matching(model.slug, matchQuery)).count }),
    onSuccess: setMatching,
  })
  const { reset: resetSelectMatching } = selectMatching
  useEffect(() => {
    setMatching(null)
    resetSelectMatching()
  }, [matchKey, resetSelectMatching])
  const isSelected = (id: string) => everyMatch !== null || selectedIds.has(id)
  const selectedRows = (data?.results ?? []).filter((record) => isSelected(String(record[pk.name])))
  const allSelected = Boolean(data?.results.length) && selectedRows.length === data?.results.length
  const selection: BulkSelection = everyMatch
    ? { kind: 'matching', query: matchQuery }
    : { kind: 'rows', rows: selectedRows }
  const selectRows = (ids: string[]) => {
    setMatching(null)
    resetSelectMatching()
    setSelectedIds(new Set(ids))
  }
  const bulkOpen = bulkAction !== null && (everyMatch !== null || selectedRows.length > 0)
  const references = visibleFields.filter((f) => f.foreign_key && models.data?.models.some((m) => m.slug === f.foreign_key?.model))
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
  const isFiltered = search !== '' || Object.values(filters).some((values) => values.length > 0) ||
    Object.values(ranges).some((range) => Boolean(range.gte || range.lte))

  const toggleSort = (name: string) => {
    setPage(1)
    setSort((s) => (s === name ? `-${name}` : s === `-${name}` ? null : name))
  }

  const exportAll = async () => {
    setExportNote(null)
    try {
      const truncated = await api.exportRecords(model.slug, { sort, search, filters, ranges })
      if (truncated) {
        setExportNote('The export was capped at the maximum number of records. Narrow the search or filters to export fewer.')
      }
    } catch (e) {
      setExportNote(e instanceof ApiRequestError ? e.message : 'Export failed.')
    }
  }

  const columns = useMemo<ColumnDef<typeof features, RecordData>[]>(
    () =>
      visibleFields.map((f) => ({
        id: f.name,
        accessorFn: (row: RecordData) => row[f.name],
        header: f.label,
        cell: (ctx: { getValue: () => unknown; row: { original: RecordData } }) => (
          <CellValue field={f} value={ctx.getValue()} slug={model.slug} id={ctx.row.original[pk.name]} />
        ),
      })) as ColumnDef<typeof features, RecordData>[],
    [visibleFields, model.slug, pk.name],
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
        {(everyMatch !== null || selectedRows.length > 0) && (
          <div className="flex flex-wrap items-center gap-2" role="toolbar" aria-label="Selected records">
            <span className="text-sm text-muted-foreground" aria-live="polite">
              {everyMatch ? `All ${everyMatch.count} matching selected` : `${selectedRows.length} selected`}
            </span>
            {!everyMatch && allSelected && data && data.total > data.results.length && (
              <Button variant="link" size="sm" disabled={selectMatching.isPending || query.isPlaceholderData}
                onClick={() => selectMatching.mutate()}>
                Select all {data.total} matching
              </Button>
            )}
            {everyMatch && <Button variant="link" size="sm" onClick={() => selectRows([])}>Clear selection</Button>}
            {can('change') && <Button variant="outline" size="sm" onClick={() => setBulkAction('update')}>Update selected</Button>}
            {can('delete') && <Button variant="destructive" size="sm" onClick={() => setBulkAction('delete')}>Delete selected</Button>}
          </div>
        )}
        <div className="ml-auto flex items-center gap-2">
          <Button variant="outline" onClick={exportAll}>
            <Download /> Export
          </Button>
          <ColumnChooser fields={model.fields} visible={visibleColumns} onChange={setVisibleColumns} />
          {can('add') && (
            <Button onClick={() => setEditing('new')}>
              <Plus /> New {model.verbose_name.toLowerCase()}
            </Button>
          )}
        </div>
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
              {f.kind === 'boolean' || f.kind === 'enum' ? (
                <div role="group" aria-labelledby={`filter-${f.name}`} className="flex flex-wrap gap-1">
                  {([
                    ['', 'All'],
                    ...(f.kind === 'boolean'
                      ? [['true', 'Yes'], ['false', 'No']]
                      : f.choices.map((choice) => [choice.value, choice.label])),
                  ] as [string, string][]).map(([v, label]) => (
                    <Button
                      key={v}
                      type="button"
                      size="sm"
                      variant={v === '' ? (filters[f.name]?.length ? 'outline' : 'default') : filters[f.name]?.includes(v) ? 'default' : 'outline'}
                      aria-pressed={v === '' ? !filters[f.name]?.length : Boolean(filters[f.name]?.includes(v))}
                      onClick={() => {
                        setFilters((current) => {
                          if (v === '') return { ...current, [f.name]: [] }
                          const values = current[f.name] ?? []
                          return {
                            ...current,
                            [f.name]: values.includes(v) ? values.filter((value) => value !== v) : [...values, v],
                          }
                        })
                        setPage(1)
                      }}
                    >
                      {label}
                    </Button>
                  ))}
                </div>
              ) : rangeKinds.has(f.kind) ? (
                <div role="group" aria-labelledby={`filter-${f.name}`} className="flex gap-1">
                  {(['gte', 'lte'] as const).map((bound) => (
                    <Input
                      key={bound}
                      type={rangeInputType(f.kind)}
                      step={f.kind === 'integer' ? '1' : f.kind === 'decimal' ? 'any' : undefined}
                      aria-label={`${f.label} ${bound === 'gte' ? 'from' : 'to'}`}
                      placeholder={f.kind === 'datetime' ? (bound === 'gte' ? 'From (RFC 3339)' : 'To (RFC 3339)') : bound === 'gte' ? 'From' : 'To'}
                      className="w-36"
                      value={ranges[f.name]?.[bound] ?? ''}
                      onChange={(e) => {
                        setRanges((current) => ({
                          ...current,
                          [f.name]: { ...current[f.name], [bound]: e.target.value },
                        }))
                        setPage(1)
                      }}
                    />
                  ))}
                </div>
              ) : (
                <Input
                  aria-labelledby={`filter-${f.name}`}
                  className="w-40"
                  value={filters[f.name]?.[0] ?? ''}
                  onChange={(e) => {
                    setFilters((current) => ({ ...current, [f.name]: e.target.value ? [e.target.value] : [] }))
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

      {selectMatching.isError && (
        <Alert variant="destructive" role="alert">
          <AlertDescription>{selectMatching.error.message}</AlertDescription>
        </Alert>
      )}

      {exportNote && (
        <Alert role="alert">
          <AlertDescription>{exportNote}</AlertDescription>
        </Alert>
      )}

      <div className="overflow-x-auto rounded-md border">
        <Table aria-busy={query.isFetching}>
          <TableHeader>
            <TableRow>
              {selectable && (
                <TableHead className="w-10">
                  <Checkbox
                    aria-label="Select all records on this page"
                    checked={allSelected ? true : selectedRows.length > 0 ? 'indeterminate' : false}
                    onCheckedChange={(checked) => {
                      selectRows(checked === true ? (data?.results ?? []).map((record) => String(record[pk.name])) : [])
                    }}
                  />
                </TableHead>
              )}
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
                  <TableCell colSpan={visibleFields.length + 1 + (selectable ? 1 : 0)}>
                    <Skeleton className="h-6 w-full" />
                  </TableCell>
                </TableRow>
              ))
            ) : data && data.results.length === 0 ? (
              <TableRow>
                <TableCell colSpan={visibleFields.length + 1 + (selectable ? 1 : 0)} className="h-32 text-center text-muted-foreground">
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
                <TableRow key={row.id} data-testid={`row-${row.id}`} data-state={isSelected(row.id) ? 'selected' : undefined}>
                  {selectable && (
                    <TableCell>
                      <Checkbox
                        aria-label={`Select ${model.verbose_name} ${row.id}`}
                        checked={isSelected(row.id)}
                        onCheckedChange={(checked) => {
                          const others = selectedRows.map((record) => String(record[pk.name])).filter((id) => id !== row.id)
                          selectRows(checked === true ? [...others, row.id] : others)
                        }}
                      />
                    </TableCell>
                  )}
                  {row.getAllCells().map((cell) => (
                    <TableCell key={cell.id}>
                      <CellValue
                        field={fieldByName(cell.column.id)}
                        value={row.original[cell.column.id]}
                        slug={model.slug}
                        id={row.id}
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
      {bulkOpen && bulkAction === 'update' && (
        <BulkUpdateDialog
          model={model}
          selection={selection}
          onClose={(updated) => {
            setBulkAction(null)
            if (!updated) return
            selectRows([])
            if (everyMatch) setPage(1)
          }}
        />
      )}
      {bulkOpen && bulkAction === 'delete' && (
        <BulkDeleteDialog
          model={model}
          selection={selection}
          onClose={(deleted) => {
            setBulkAction(null)
            if (!deleted) return
            selectRows([])
            if (everyMatch) setPage(1)
            else if (data && data.results.length === selectedRows.length && page > 1) setPage(page - 1)
          }}
        />
      )}
    </section>
  )
}
