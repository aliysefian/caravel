import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { api, ApiRequestError, isConflict, NON_FIELD, type ModelMeta, type RecordData } from '@/api'
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'

/** Prefer the server's specific reason (e.g. "still referenced by other records") over the generic summary. */
function deleteMessage(e: Error): string {
  if (e instanceof ApiRequestError) {
    const detail = [...(e.fields[NON_FIELD] ?? [])].join(' ')
    if (detail) return detail
  }
  return e.message || 'Could not delete the record.'
}

/**
 * Confirms deletion of the *current* version of the record: it is re-read when the
 * dialog opens and the delete is conditional on that version's ETag, so what the
 * user confirmed is exactly what gets deleted.
 */
export function DeleteDialog({
  model,
  record,
  onClose,
}: {
  model: ModelMeta
  record: RecordData
  onClose: (deleted: boolean) => void
}) {
  const qc = useQueryClient()
  const pk = model.fields.find((f) => f.primary_key)!.name
  const current = useQuery({
    queryKey: ['record', model.slug, record[pk]],
    queryFn: () => api.get(model.slug, record[pk]),
    staleTime: 0,
    gcTime: 0,
  })
  const del = useMutation({
    mutationFn: () => api.remove(model.slug, record[pk], current.data!.etag),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['records', model.slug] }),
        qc.invalidateQueries({ queryKey: ['choices', model.slug] }),
      ])
      onClose(true)
    },
  })
  const shown = current.data?.record ?? record
  const label = String(shown[model.fields.find((f) => f.searchable)?.name ?? pk])
  const gone = current.error instanceof ApiRequestError && current.error.status === 404

  return (
    <AlertDialog open onOpenChange={(o) => !o && !del.isPending && onClose(false)}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>Delete {model.verbose_name.toLowerCase()}?</AlertDialogTitle>
          <AlertDialogDescription>
            “{label}” will be permanently deleted. This cannot be undone.
          </AlertDialogDescription>
        </AlertDialogHeader>
        {gone && (
          <Alert variant="destructive" role="alert">
            <AlertDescription>This record no longer exists. It may have been deleted already.</AlertDescription>
          </Alert>
        )}
        {isConflict(del.error) && (
          <Alert variant="destructive" role="alert" data-testid="conflict-alert">
            <AlertDescription className="grid gap-2">
              <span>Someone changed this record after you opened this dialog. Nothing was deleted.</span>
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="w-fit"
                onClick={() => {
                  del.reset()
                  void current.refetch()
                }}
              >
                Load latest version
              </Button>
            </AlertDescription>
          </Alert>
        )}
        {del.isError && !isConflict(del.error) && (
          <Alert variant="destructive" role="alert">
            <AlertDescription>{deleteMessage(del.error)}</AlertDescription>
          </Alert>
        )}
        <AlertDialogFooter>
          <AlertDialogCancel disabled={del.isPending}>Cancel</AlertDialogCancel>
          <Button
            variant="destructive"
            onClick={() => del.mutate()}
            disabled={del.isPending || !current.data || current.isFetching}
          >
            {del.isPending ? 'Deleting…' : 'Delete'}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
