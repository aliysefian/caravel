import { useState, type FormEvent } from 'react'
import { api } from '@/api'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

export function PasswordDialog({ onClose }: { onClose: () => void }) {
  const [current, setCurrent] = useState('')
  const [next, setNext] = useState('')
  const [error, setError] = useState('')
  const [pending, setPending] = useState(false)
  const submit = async (e: FormEvent) => {
    e.preventDefault(); setPending(true); setError('')
    try { await api.changePassword(current, next, (await api.account()).etag); onClose() }
    catch (err) { setError(err instanceof Error ? err.message : 'Could not change password.') }
    finally { setPending(false) }
  }
  return <Dialog open onOpenChange={(open) => { if (!open) onClose() }}><DialogContent>
    <DialogHeader><DialogTitle>Change password</DialogTitle><DialogDescription>Enter your current password to confirm this change.</DialogDescription></DialogHeader>
    <form className="grid gap-4" onSubmit={(e) => void submit(e)}>
      <div className="grid gap-2"><Label htmlFor="current-password">Current password</Label><Input id="current-password" type="password" autoComplete="current-password" value={current} onChange={(e) => setCurrent(e.target.value)} required /></div>
      <div className="grid gap-2"><Label htmlFor="next-password">New password</Label><Input id="next-password" type="password" autoComplete="new-password" value={next} onChange={(e) => setNext(e.target.value)} required /></div>
      {error && <Alert variant="destructive" role="alert"><AlertDescription>{error}</AlertDescription></Alert>}
      <Button type="submit" disabled={pending}>Change password</Button>
    </form>
  </DialogContent></Dialog>
}
