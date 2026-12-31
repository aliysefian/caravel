import { useQuery } from '@tanstack/react-query'
import { useState, type FormEvent } from 'react'
import { api } from '@/api'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

/** The signed-in account's own address. */
export function EmailDialog({ onClose }: { onClose: () => void }) {
  // Not kept: the ETag must be the current one each time the dialog opens.
  const account = useQuery({ queryKey: ['account'], queryFn: api.account, gcTime: 0, staleTime: 0 })
  const [draft, setDraft] = useState<string | null>(null)
  const [password, setPassword] = useState('')
  const [error, setError] = useState('')
  const [pending, setPending] = useState(false)
  const email = draft ?? account.data?.user.email ?? ''
  const submit = async (e: FormEvent) => {
    e.preventDefault()
    if (!account.data) return
    setPending(true); setError('')
    try { await api.changeEmail(password, email.trim() || null, account.data.etag); onClose() }
    catch (err) { setError(err instanceof Error ? err.message : 'Could not change the email address.') }
    finally { setPending(false) }
  }
  return <Dialog open onOpenChange={(open) => { if (!open) onClose() }}><DialogContent>
    <DialogHeader><DialogTitle>Email address</DialogTitle><DialogDescription>Password reset links are mailed here. Leave it empty to receive none.</DialogDescription></DialogHeader>
    <form className="grid gap-4" onSubmit={(e) => void submit(e)}>
      <div className="grid gap-2"><Label htmlFor="own-email">Email</Label><Input id="own-email" type="email" autoComplete="email" value={email} onChange={(e) => setDraft(e.target.value)} disabled={!account.data} /></div>
      <div className="grid gap-2"><Label htmlFor="email-password">Current password</Label><Input id="email-password" type="password" autoComplete="current-password" value={password} onChange={(e) => setPassword(e.target.value)} required /></div>
      {(error || account.isError) && <Alert variant="destructive" role="alert"><AlertDescription>{error || account.error?.message}</AlertDescription></Alert>}
      <Button type="submit" disabled={pending || !account.data}>Save</Button>
    </form>
  </DialogContent></Dialog>
}
