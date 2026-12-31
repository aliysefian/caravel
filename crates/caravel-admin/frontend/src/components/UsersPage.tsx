import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState, type FormEvent } from 'react'
import { api, type AdminUser, type ModelMeta } from '@/api'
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

const actions = ['view', 'add', 'change', 'delete'] as const

export function UsersPage({ models, currentUser }: { models: ModelMeta[]; currentUser: string }) {
  const qc = useQueryClient()
  const users = useQuery({ queryKey: ['users'], queryFn: api.users })
  const [selected, setSelected] = useState<number | null>(null)
  const [creating, setCreating] = useState(false)
  const [error, setError] = useState('')
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [email, setEmail] = useState('')
  const create = useMutation({
    mutationFn: () => api.createUser(username, password, email.trim() || null),
    onSuccess: () => { void qc.invalidateQueries({ queryKey: ['users'] }); setCreating(false); setUsername(''); setPassword(''); setEmail(''); setError('') },
    onError: (e: Error) => setError(e.message),
  })

  return (
    <section aria-labelledby="users-title" className="grid gap-4">
      <div className="flex items-center justify-between gap-3">
        <h2 id="users-title" className="text-xl font-semibold">Users and permissions</h2>
        <Button onClick={() => setCreating(true)}>Add user</Button>
      </div>
      {users.isError && <Alert variant="destructive" role="alert"><AlertDescription>{users.error.message}</AlertDescription></Alert>}
      <div className="overflow-x-auto rounded-md border">
        <Table>
          <TableHeader><TableRow><TableHead>Username</TableHead><TableHead>Status</TableHead><TableHead>Role</TableHead><TableHead>Two-factor</TableHead><TableHead>Grants</TableHead><TableHead><span className="sr-only">Actions</span></TableHead></TableRow></TableHeader>
          <TableBody>
            {users.isPending && <TableRow><TableCell colSpan={6}>Loading users…</TableCell></TableRow>}
            {users.data?.results.map((u) => <TableRow key={u.id}>
              <TableCell>{u.username}</TableCell><TableCell>{u.is_active ? 'Active' : 'Inactive'}</TableCell>
              <TableCell>{u.is_superuser ? 'Superuser' : 'User'}</TableCell>
              <TableCell>{u.totp_enabled ? 'On' : 'Off'}</TableCell>
              <TableCell>{u.grants.length}</TableCell>
              <TableCell><Button variant="outline" size="sm" onClick={() => setSelected(u.id)} aria-label={`Manage ${u.username}`}>Manage</Button></TableCell>
            </TableRow>)}
          </TableBody>
        </Table>
      </div>
      <Dialog open={creating} onOpenChange={setCreating}>
        <DialogContent>
          <DialogHeader><DialogTitle>Add user</DialogTitle><DialogDescription>New accounts have no permissions until granted.</DialogDescription></DialogHeader>
          <form onSubmit={(e: FormEvent) => { e.preventDefault(); create.mutate() }} className="grid gap-4">
            <div className="grid gap-2"><Label htmlFor="new-username">Username</Label><Input id="new-username" value={username} onChange={(e) => setUsername(e.target.value)} required /></div>
            <div className="grid gap-2"><Label htmlFor="new-password">Password</Label><Input id="new-password" type="password" autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} required /></div>
            <div className="grid gap-2"><Label htmlFor="new-email">Email (optional)</Label><Input id="new-email" type="email" autoComplete="off" value={email} onChange={(e) => setEmail(e.target.value)} aria-describedby="new-email-help" />
              <p id="new-email-help" className="text-muted-foreground text-sm">Password reset links are mailed here.</p></div>
            {error && <Alert variant="destructive" role="alert"><AlertDescription>{error}</AlertDescription></Alert>}
            <Button type="submit" disabled={create.isPending}>Create user</Button>
          </form>
        </DialogContent>
      </Dialog>
      {selected !== null && <ManageUser key={selected} id={selected} models={models} currentUser={currentUser}
        onClose={() => setSelected(null)} onSaved={() => void qc.invalidateQueries({ queryKey: ['users'] })} />}
    </section>
  )
}

function ManageUser({ id, models, currentUser, onClose, onSaved }: {
  id: number; models: ModelMeta[]; currentUser: string; onClose: () => void; onSaved: () => void
}) {
  const qc = useQueryClient()
  const query = useQuery({ queryKey: ['user', id], queryFn: () => api.user(id) })
  const [draft, setDraft] = useState<AdminUser | null>(null)
  const [password, setPassword] = useState('')
  const [error, setError] = useState('')
  const u = draft ?? query.data?.user
  const save = useMutation({
    mutationFn: async () => {
      if (!query.data || !u) return
      await api.updateUser(id, { is_active: u.is_active, grants: u.grants, email: u.email?.trim() || null }, query.data.etag)
    },
    onSuccess: async () => { await qc.invalidateQueries({ queryKey: ['user', id] }); onSaved(); onClose() },
    onError: (e: Error) => setError(e.message),
  })
  const reset = useMutation({
    mutationFn: async () => { if (query.data) await api.resetPassword(id, password, query.data.etag) },
    onSuccess: async () => { await qc.invalidateQueries({ queryKey: ['user', id] }); setPassword(''); onSaved(); onClose() },
    onError: (e: Error) => setError(e.message),
  })
  const resetTotp = useMutation({
    mutationFn: async () => { if (query.data) await api.resetTotp(id, query.data.etag) },
    onSuccess: async () => { await qc.invalidateQueries({ queryKey: ['user', id] }); onSaved(); onClose() },
    onError: (e: Error) => setError(e.message),
  })
  const [confirmingTotp, setConfirmingTotp] = useState(false)
  const toggle = (model: string, action: string, checked: boolean) => {
    if (!u) return
    setDraft({ ...u, grants: checked ? [...u.grants, { model, action }]
      : u.grants.filter((g) => g.model !== model || g.action !== action) })
  }
  return <Dialog open onOpenChange={(open) => { if (!open) onClose() }}>
    <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-xl">
      <DialogHeader><DialogTitle>Manage {u?.username ?? 'user'}</DialogTitle><DialogDescription>Changes take effect on the next request.</DialogDescription></DialogHeader>
      {query.isError && <Alert variant="destructive" role="alert"><AlertDescription>{query.error.message}</AlertDescription></Alert>}
      {u && <div className="grid gap-5">
        <label className="flex items-center gap-2 text-sm"><input type="checkbox" checked={u.is_active}
          disabled={u.username === currentUser} onChange={(e) => setDraft({ ...u, is_active: e.target.checked })} /> Active</label>
        <div className="grid gap-2"><Label htmlFor="user-email">Email</Label>
          <Input id="user-email" type="email" autoComplete="off" value={u.email ?? ''} onChange={(e) => setDraft({ ...u, email: e.target.value })} aria-describedby="user-email-help" />
          <p id="user-email-help" className="text-muted-foreground text-sm">Password reset links are mailed here. Whoever reads this mailbox can take over the account.</p></div>
        {!u.is_superuser && <fieldset className="grid gap-3"><legend className="text-sm font-semibold">Model permissions</legend>
          {models.map((m) => <fieldset key={m.slug} className="border-t pt-2"><legend className="mb-2 text-sm font-medium">{m.verbose_name_plural}</legend>
            <div className="flex flex-wrap gap-3">{actions.map((a) => <label key={a} className="flex items-center gap-1 text-sm capitalize">
              <input type="checkbox" checked={u.grants.some((g) => g.model === m.slug && g.action === a)}
                onChange={(e) => toggle(m.slug, a, e.target.checked)} />{a}</label>)}</div></fieldset>)}
        </fieldset>}
        {error && <Alert variant="destructive" role="alert"><AlertDescription>{error}</AlertDescription></Alert>}
        <Button onClick={() => save.mutate()} disabled={save.isPending}>Save account</Button>
        <form className="grid gap-2 border-t pt-4" onSubmit={(e) => { e.preventDefault(); reset.mutate() }}>
          <Label htmlFor="reset-password">Reset password</Label>
          <Input id="reset-password" type="password" autoComplete="new-password" value={password}
            onChange={(e) => setPassword(e.target.value)} required />
          <Button type="submit" variant="outline" disabled={reset.isPending}>Set new password</Button>
        </form>
        {u.totp_enabled && u.username !== currentUser && <div className="grid gap-2 border-t pt-4">
          <Button variant="outline" onClick={() => setConfirmingTotp(true)} disabled={resetTotp.isPending}>Reset two-factor login</Button>
          <AlertDialog open={confirmingTotp} onOpenChange={setConfirmingTotp}>
            <AlertDialogContent>
              <AlertDialogHeader><AlertDialogTitle>Reset two-factor login of {u.username}?</AlertDialogTitle>
                <AlertDialogDescription>The account is signed out everywhere, and its password alone is then enough to sign in.</AlertDialogDescription></AlertDialogHeader>
              <AlertDialogFooter><AlertDialogCancel>Cancel</AlertDialogCancel>
                <AlertDialogAction onClick={() => resetTotp.mutate()}>Reset</AlertDialogAction></AlertDialogFooter>
            </AlertDialogContent>
          </AlertDialog>
        </div>}
      </div>}
    </DialogContent>
  </Dialog>
}
