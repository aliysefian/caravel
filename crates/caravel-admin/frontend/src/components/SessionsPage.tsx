import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { api, type AdminSession } from '@/api'
import { Alert, AlertDescription } from '@/components/ui/alert'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'

/**
 * The caller's own sessions (M4-08): list and revoke, nothing else. Every
 * account sees only its own sessions — the server refuses another account's id
 * with a 404 — so this page is available to every staff account, not just
 * superusers. Revoking the current session signs the caller out: the server
 * destroys the row, and the next request would be a 401, so the app flips back
 * to the login screen instead of waiting for that to happen.
 */
export function SessionsPage({ onCurrentRevoked }: { onCurrentRevoked: () => void }) {
  const qc = useQueryClient()
  const sessions = useQuery({ queryKey: ['sessions'], queryFn: api.sessions })
  const [revoking, setRevoking] = useState<AdminSession | null>(null)
  const [revokeError, setRevokeError] = useState('')

  const revoke = useMutation({
    mutationFn: async (s: AdminSession) => {
      // Take a fresh read of the row's version, then present its ETag to DELETE
      // (the server's 412 is the guard).
      const { etag } = await api.adminSession(s.id)
      await api.revokeSession(s.id, etag)
    },
    onSuccess: (_data, revoked) => {
      setRevoking(null)
      setRevokeError('')
      if (revoked.current) {
        onCurrentRevoked()
        return
      }
      void qc.invalidateQueries({ queryKey: ['sessions'] })
    },
    onError: (e: Error) => {
      setRevoking(null)
      setRevokeError(e.message)
      void qc.invalidateQueries({ queryKey: ['sessions'] })
    },
  })

  return (
    <section aria-labelledby="sessions-title" className="grid gap-4">
      <div className="flex items-center justify-between gap-3">
        <h2 id="sessions-title" className="text-xl font-semibold">My sessions</h2>
      </div>
      <p className="text-sm text-muted-foreground">
        Sign-ins for your account. A revoked session stops working on its very next request; revoking the current
        session signs you out here and now.
      </p>
      {sessions.isError && <Alert variant="destructive" role="alert"><AlertDescription>{sessions.error.message}</AlertDescription></Alert>}
      {revokeError && <Alert variant="destructive" role="alert"><AlertDescription>{revokeError}</AlertDescription></Alert>}
      <div className="overflow-x-auto rounded-md border">
        <Table>
          <TableHeader><TableRow><TableHead>ID</TableHead><TableHead>Created</TableHead><TableHead>Last seen</TableHead><TableHead>Expires</TableHead><TableHead>Status</TableHead><TableHead><span className="sr-only">Actions</span></TableHead></TableRow></TableHeader>
          <TableBody>
            {sessions.isPending && <TableRow><TableCell colSpan={6}>Loading sessions…</TableCell></TableRow>}
            {sessions.data?.results.length === 0 && <TableRow><TableCell colSpan={6}>No sessions yet.</TableCell></TableRow>}
            {sessions.data?.results.map((s) => <TableRow key={s.id} data-testid="session-row">
              <TableCell>{s.id}</TableCell>
              <TableCell className="whitespace-nowrap">{new Date(s.created_at * 1000).toLocaleString()}</TableCell>
              <TableCell className="whitespace-nowrap">{new Date(s.last_seen_at * 1000).toLocaleString()}</TableCell>
              <TableCell className="whitespace-nowrap">{new Date(s.expires_at * 1000).toLocaleString()}</TableCell>
              <TableCell>{s.current ? 'This session' : 'Other'}</TableCell>
              <TableCell>
                <Button variant="outline" size="sm" onClick={() => setRevoking(s)} disabled={revoke.isPending}
                  aria-label={`Revoke session #${s.id}`}>Revoke</Button>
              </TableCell>
            </TableRow>)}
          </TableBody>
        </Table>
      </div>
      <AlertDialog open={revoking !== null} onOpenChange={(open) => { if (!open) setRevoking(null) }}>
        <AlertDialogContent>
          <AlertDialogHeader><AlertDialogTitle>Revoke session #{revoking?.id}?</AlertDialogTitle>
            <AlertDialogDescription>
              {revoking?.current
                ? 'This is the session you are using now: revoking it signs you out, and your next request would be refused.'
                : 'Requests presenting this session are refused from their next request.'}
            </AlertDialogDescription></AlertDialogHeader>
          <AlertDialogFooter><AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction onClick={() => { if (revoking) revoke.mutate(revoking) }}>Revoke</AlertDialogAction></AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  )
}
