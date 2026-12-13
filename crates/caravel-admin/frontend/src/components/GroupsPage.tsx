import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState, type FormEvent } from 'react'
import { api, type AdminGroup, type ModelMeta } from '@/api'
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

/** Groups bundle model grants; members get them in addition to their direct grants (ADR-0020). Superusers only. */
export function GroupsPage({ models }: { models: ModelMeta[] }) {
  const qc = useQueryClient()
  const groups = useQuery({ queryKey: ['groups'], queryFn: api.groups })
  const [selected, setSelected] = useState<number | null>(null)
  const [creating, setCreating] = useState(false)
  const [name, setName] = useState('')
  const [error, setError] = useState('')
  const create = useMutation({
    mutationFn: () => api.createGroup(name),
    onSuccess: () => { void qc.invalidateQueries({ queryKey: ['groups'] }); setCreating(false); setName(''); setError('') },
    onError: (e: Error) => setError(e.message),
  })
  const refresh = () => void qc.invalidateQueries({ queryKey: ['groups'] })

  return (
    <section aria-labelledby="groups-title" className="grid gap-4">
      <div className="flex items-center justify-between gap-3">
        <h2 id="groups-title" className="text-xl font-semibold">Groups</h2>
        <Button onClick={() => setCreating(true)}>Add group</Button>
      </div>
      <p className="text-sm text-muted-foreground">A member's permissions are their direct grants plus every grant of each group they belong to. Changes take effect on the member's next request.</p>
      {groups.isError && <Alert variant="destructive" role="alert"><AlertDescription>{groups.error.message}</AlertDescription></Alert>}
      <div className="overflow-x-auto rounded-md border">
        <Table>
          <TableHeader><TableRow><TableHead>Name</TableHead><TableHead>Grants</TableHead><TableHead>Members</TableHead><TableHead><span className="sr-only">Actions</span></TableHead></TableRow></TableHeader>
          <TableBody>
            {groups.isPending && <TableRow><TableCell colSpan={4}>Loading groups…</TableCell></TableRow>}
            {groups.data?.results.length === 0 && <TableRow><TableCell colSpan={4}>No groups yet.</TableCell></TableRow>}
            {groups.data?.results.map((g) => <TableRow key={g.id}>
              <TableCell>{g.name}</TableCell>
              <TableCell>{g.grants.length}</TableCell>
              <TableCell>{g.members.map((m) => m.username).join(', ') || '—'}</TableCell>
              <TableCell><Button variant="outline" size="sm" onClick={() => setSelected(g.id)} aria-label={`Manage ${g.name}`}>Manage</Button></TableCell>
            </TableRow>)}
          </TableBody>
        </Table>
      </div>
      <Dialog open={creating} onOpenChange={setCreating}>
        <DialogContent>
          <DialogHeader><DialogTitle>Add group</DialogTitle><DialogDescription>Names are 1–100 characters of a–z, 0–9, "_" or "-". A new group has no grants and no members.</DialogDescription></DialogHeader>
          <form onSubmit={(e: FormEvent) => { e.preventDefault(); create.mutate() }} className="grid gap-4">
            <div className="grid gap-2"><Label htmlFor="new-group-name">Name</Label><Input id="new-group-name" value={name} onChange={(e) => setName(e.target.value)} required /></div>
            {error && <Alert variant="destructive" role="alert"><AlertDescription>{error}</AlertDescription></Alert>}
            <Button type="submit" disabled={create.isPending}>Create group</Button>
          </form>
        </DialogContent>
      </Dialog>
      {selected !== null && <ManageGroup key={selected} id={selected} models={models} onClose={() => setSelected(null)} onSaved={refresh} />}
    </section>
  )
}

function ManageGroup({ id, models, onClose, onSaved }: { id: number; models: ModelMeta[]; onClose: () => void; onSaved: () => void }) {
  const qc = useQueryClient()
  const query = useQuery({ queryKey: ['group', id], queryFn: () => api.group(id) })
  const users = useQuery({ queryKey: ['users'], queryFn: api.users })
  const [draft, setDraft] = useState<AdminGroup | null>(null)
  const [confirmDelete, setConfirmDelete] = useState(false)
  const [error, setError] = useState('')
  const g = draft ?? query.data?.group
  const done = async () => { await qc.invalidateQueries({ queryKey: ['group', id] }); onSaved(); onClose() }
  const save = useMutation({
    mutationFn: async () => {
      if (!query.data || !g) return
      await api.updateGroup(id, { grants: g.grants, members: g.members.map((m) => m.id) }, query.data.etag)
    },
    onSuccess: done,
    onError: (e: Error) => setError(e.message),
  })
  const remove = useMutation({
    mutationFn: async () => { if (query.data) await api.deleteGroup(id, query.data.etag) },
    onSuccess: done,
    onError: (e: Error) => { setConfirmDelete(false); setError(e.message) },
  })
  const toggleGrant = (model: string, action: string, checked: boolean) => {
    if (!g) return
    setDraft({ ...g, grants: checked ? [...g.grants, { model, action }] : g.grants.filter((x) => x.model !== model || x.action !== action) })
  }
  const toggleMember = (user: { id: number; username: string }, checked: boolean) => {
    if (!g) return
    setDraft({ ...g, members: checked ? [...g.members, user] : g.members.filter((m) => m.id !== user.id) })
  }
  return <Dialog open onOpenChange={(open) => { if (!open) onClose() }}>
    <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-xl">
      <DialogHeader><DialogTitle>Manage {g?.name ?? 'group'}</DialogTitle><DialogDescription>Grants and members are replaced together when you save.</DialogDescription></DialogHeader>
      {query.isError && <Alert variant="destructive" role="alert"><AlertDescription>{query.error.message}</AlertDescription></Alert>}
      {g && <div className="grid gap-5">
        <fieldset className="grid gap-3"><legend className="text-sm font-semibold">Model permissions</legend>
          {models.map((m) => <fieldset key={m.slug} className="border-t pt-2"><legend className="mb-2 text-sm font-medium">{m.verbose_name_plural}</legend>
            <div className="flex flex-wrap gap-3">{actions.map((a) => <label key={a} className="flex items-center gap-1 text-sm capitalize">
              <input type="checkbox" checked={g.grants.some((x) => x.model === m.slug && x.action === a)}
                onChange={(e) => toggleGrant(m.slug, a, e.target.checked)} />{a}</label>)}</div></fieldset>)}
        </fieldset>
        <fieldset className="grid gap-2"><legend className="text-sm font-semibold">Members</legend>
          {users.isPending && <p className="text-sm">Loading users…</p>}
          {users.data?.results.map((u) => <label key={u.id} className="flex items-center gap-2 text-sm">
            <input type="checkbox" checked={g.members.some((m) => m.id === u.id)} onChange={(e) => toggleMember({ id: u.id, username: u.username }, e.target.checked)} />
            {u.username}{u.is_superuser ? ' (superuser)' : ''}{u.is_active ? '' : ' (inactive)'}
          </label>)}
        </fieldset>
        {error && <Alert variant="destructive" role="alert"><AlertDescription>{error}</AlertDescription></Alert>}
        <div className="flex flex-wrap justify-between gap-2">
          <Button onClick={() => save.mutate()} disabled={save.isPending}>Save group</Button>
          <Button variant="destructive" onClick={() => setConfirmDelete(true)} disabled={remove.isPending}>Delete group</Button>
        </div>
      </div>}
      <AlertDialog open={confirmDelete} onOpenChange={setConfirmDelete}>
        <AlertDialogContent>
          <AlertDialogHeader><AlertDialogTitle>Delete {g?.name}?</AlertDialogTitle>
            <AlertDialogDescription>Members lose every grant this group gave them on their next request. Direct grants are not affected.</AlertDialogDescription></AlertDialogHeader>
          <AlertDialogFooter><AlertDialogCancel>Cancel</AlertDialogCancel><AlertDialogAction onClick={() => remove.mutate()}>Delete</AlertDialogAction></AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </DialogContent>
  </Dialog>
}
