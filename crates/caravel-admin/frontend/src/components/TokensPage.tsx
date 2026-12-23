import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState, type FormEvent } from 'react'
import { api, type AdminToken } from '@/api'
import { Alert, AlertDescription } from '@/components/ui/alert'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from '@/components/ui/table'

/** 90 days, matching the CLI's `createtoken` default; the server bounds the TTL at 10 years. */
const DEFAULT_TTL_SECS = 7_776_000
const MAX_TTL_SECS = 315_360_000

function statusOf(t: AdminToken, now: number): string {
  if (t.revoked_at !== null) return 'Revoked'
  if (t.expires_at <= now) return 'Expired'
  return 'Active'
}

/**
 * Bearer / API tokens for REST clients and scripts (ADR-0021). Superusers only;
 * the server enforces that. A token acts as its owner — the owner's grants are
 * loaded on every request — so revoking a token or deactivating its owner stops
 * it immediately, and the secret exists exactly once, in the creation response.
 */
export function TokensPage() {
  const qc = useQueryClient()
  const tokens = useQuery({ queryKey: ['tokens'], queryFn: api.tokens })
  const users = useQuery({ queryKey: ['users'], queryFn: api.users })
  const [creating, setCreating] = useState(false)
  const [username, setUsername] = useState('')
  const [name, setName] = useState('')
  const [ttl, setTtl] = useState(String(DEFAULT_TTL_SECS))
  const [error, setError] = useState('')
  const [revokeError, setRevokeError] = useState('')
  /** The plaintext of a just-created token: shown here, exactly once, never again. */
  const [secret, setSecret] = useState<(AdminToken & { token: string }) | null>(null)
  const [revoking, setRevoking] = useState<AdminToken | null>(null)
  const [copied, setCopied] = useState(false)

  const create = useMutation({
    mutationFn: () => api.createToken({ username, name, ttl_seconds: Number(ttl) }),
    onSuccess: (t) => {
      void qc.invalidateQueries({ queryKey: ['tokens'] })
      setCreating(false)
      setUsername(''); setName(''); setTtl(String(DEFAULT_TTL_SECS)); setError('')
      setSecret(t)
    },
    onError: (e: Error) => setError(e.message),
  })

  const revoke = useMutation({
    mutationFn: async (t: AdminToken) => {
      // The list endpoint carries no per-row ETags: fetch the token's current
      // version, then present its ETag to DELETE (the server's 412 is the guard).
      const { etag } = await api.token(t.id)
      await api.revokeToken(t.id, etag)
    },
    onSuccess: () => { setRevoking(null); setRevokeError(''); void qc.invalidateQueries({ queryKey: ['tokens'] }) },
    onError: (e: Error) => {
      setRevoking(null)
      setRevokeError(e.message)
      void qc.invalidateQueries({ queryKey: ['tokens'] })
    },
  })

  const owners = new Map((users.data?.results ?? []).map((u) => [u.id, u.username]))
  const now = Math.floor(Date.now() / 1000)

  const copySecret = async () => {
    if (!secret) return
    try {
      await navigator.clipboard.writeText(secret.token)
      setCopied(true)
    } catch {
      /* clipboard unavailable: the secret is on screen and selectable */
    }
  }

  return (
    <section aria-labelledby="tokens-title" className="grid gap-4">
      <div className="flex items-center justify-between gap-3">
        <h2 id="tokens-title" className="text-xl font-semibold">API tokens</h2>
        <Button onClick={() => setCreating(true)}>New token</Button>
      </div>
      <p className="text-sm text-muted-foreground">
        Bearer tokens for REST clients and scripts: a token acts as its owner — their grants apply on every request —
        and stops working when it expires, is revoked, or its owner is deactivated. The secret is shown exactly once,
        when it is created.
      </p>
      {tokens.isError && <Alert variant="destructive" role="alert"><AlertDescription>{tokens.error.message}</AlertDescription></Alert>}
      {revokeError && <Alert variant="destructive" role="alert"><AlertDescription>{revokeError}</AlertDescription></Alert>}
      <div className="overflow-x-auto rounded-md border">
        <Table>
          <TableHeader><TableRow><TableHead>ID</TableHead><TableHead>Name</TableHead><TableHead>Owner</TableHead><TableHead>Created</TableHead><TableHead>Expires</TableHead><TableHead>Last used</TableHead><TableHead>Status</TableHead><TableHead><span className="sr-only">Actions</span></TableHead></TableRow></TableHeader>
          <TableBody>
            {tokens.isPending && <TableRow><TableCell colSpan={8}>Loading tokens…</TableCell></TableRow>}
            {tokens.data?.results.length === 0 && <TableRow><TableCell colSpan={8}>No tokens yet.</TableCell></TableRow>}
            {tokens.data?.results.map((t) => <TableRow key={t.id}>
              <TableCell>{t.id}</TableCell>
              <TableCell>{t.name}</TableCell>
              <TableCell>{owners.get(t.user_id) ?? t.user_id}</TableCell>
              <TableCell className="whitespace-nowrap">{new Date(t.created_at * 1000).toLocaleString()}</TableCell>
              <TableCell className="whitespace-nowrap">{new Date(t.expires_at * 1000).toLocaleString()}</TableCell>
              <TableCell className="whitespace-nowrap">{t.last_used_at === null ? '—' : new Date(t.last_used_at * 1000).toLocaleString()}</TableCell>
              <TableCell>{statusOf(t, now)}</TableCell>
              <TableCell>
                <Button variant="outline" size="sm" onClick={() => setRevoking(t)} disabled={t.revoked_at !== null}
                  aria-label={`Revoke token #${t.id}`}>Revoke</Button>
              </TableCell>
            </TableRow>)}
          </TableBody>
        </Table>
      </div>
      <Dialog open={creating} onOpenChange={setCreating}>
        <DialogContent>
          <DialogHeader><DialogTitle>New token</DialogTitle><DialogDescription>
            The secret is shown exactly once, right after creation, and is never stored: copy it now.
          </DialogDescription></DialogHeader>
          <form onSubmit={(e: FormEvent) => { e.preventDefault(); create.mutate() }} className="grid gap-4">
            <div className="grid gap-2"><Label htmlFor="new-token-username">Username</Label>
              <Input id="new-token-username" value={username} onChange={(e) => setUsername(e.target.value)} required autoComplete="off" /></div>
            <div className="grid gap-2"><Label htmlFor="new-token-name">Name</Label>
              <Input id="new-token-name" value={name} onChange={(e) => setName(e.target.value)} required placeholder="e.g. deploy-key" maxLength={100} /></div>
            <div className="grid gap-2"><Label htmlFor="new-token-ttl">Lifetime (seconds)</Label>
              <Input id="new-token-ttl" type="number" value={ttl} onChange={(e) => setTtl(e.target.value)} required min={1} max={MAX_TTL_SECS} />
              <p className="text-xs text-muted-foreground">1–{MAX_TTL_SECS.toLocaleString()} seconds; the default is 90 days.</p></div>
            {error && <Alert variant="destructive" role="alert"><AlertDescription>{error}</AlertDescription></Alert>}
            <Button type="submit" disabled={create.isPending}>Create token</Button>
          </form>
        </DialogContent>
      </Dialog>
      <Dialog open={secret !== null} onOpenChange={(open) => { if (!open) { setSecret(null); setCopied(false) } }}>
        <DialogContent>
          <DialogHeader><DialogTitle>New token</DialogTitle><DialogDescription>
            {secret
              ? `Token #${secret.id} '${secret.name}' was created for its owner. This is the only time the secret is shown — it is not stored and cannot be retrieved again.`
              : ''}
          </DialogDescription></DialogHeader>
          {secret && <div className="grid gap-4">
            <code className="block overflow-x-auto rounded-md border bg-muted p-3 text-sm break-all" data-testid="token-secret">
              {secret.token}
            </code>
            <div className="flex flex-wrap gap-2">
              <Button variant="outline" onClick={copySecret}>{copied ? 'Copied' : 'Copy secret'}</Button>
              <Button onClick={() => { setSecret(null); setCopied(false) }}>Done</Button>
            </div>
          </div>}
        </DialogContent>
      </Dialog>
      <AlertDialog open={revoking !== null} onOpenChange={(open) => { if (!open) setRevoking(null) }}>
        <AlertDialogContent>
          <AlertDialogHeader><AlertDialogTitle>Revoke token #{revoking?.id} '{revoking?.name}'?</AlertDialogTitle>
            <AlertDialogDescription>
              Requests presenting this token are refused from their next request. The owner's sessions and grants are
              not affected.
            </AlertDialogDescription></AlertDialogHeader>
          <AlertDialogFooter><AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction onClick={() => { if (revoking) revoke.mutate(revoking) }}>Revoke</AlertDialogAction></AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  )
}