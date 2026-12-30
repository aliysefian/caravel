import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useState, type FormEvent } from 'react'
import { api, type TotpEnrolment } from '@/api'
import { CodeField, EMPTY_CODE, secondFactor } from '@/components/CodeField'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

/**
 * Two-factor login of the signed-in account: off -> secret shown -> confirmed
 * with a code -> recovery codes shown once -> on. The server keeps the rules;
 * the secret and the recovery codes live only in this component's state.
 */
export function SecurityDialog({ onClose }: { onClose: () => void }) {
  const qc = useQueryClient()
  const status = useQuery({ queryKey: ['totp'], queryFn: api.totp, staleTime: 0, gcTime: 0 })
  const [enrolment, setEnrolment] = useState<{ enrolment: TotpEnrolment; etag: string } | null>(null)
  const [codes, setCodes] = useState<string[] | null>(null)

  const changed = () => {
    void qc.invalidateQueries({ queryKey: ['totp'] })
    void qc.invalidateQueries({ queryKey: ['users'] })
    void qc.invalidateQueries({ queryKey: ['sessions'] })
  }

  return (
    // The recovery codes cannot be shown again: only the button closes the dialog while they are on screen.
    <Dialog open onOpenChange={(open) => { if (!open && !codes) onClose() }}>
      <DialogContent className="max-h-[90vh] overflow-y-auto" showCloseButton={!codes}>
        <DialogHeader>
          <DialogTitle>Two-factor login</DialogTitle>
          <DialogDescription>
            Signing in then needs your password and a code from an authenticator app.
          </DialogDescription>
        </DialogHeader>
        {status.isError && <ErrorMessage id="totp-status-error" message={status.error.message} />}
        {codes ? <RecoveryCodes codes={codes} onDone={onClose} />
          : enrolment ? <Confirm {...enrolment} onEnabled={(c) => { setCodes(c); setEnrolment(null); changed() }} />
          : !status.data ? (status.isPending && <p role="status">Loading…</p>)
          : status.data.enabled
            ? <Disable remaining={status.data.recovery_codes_remaining} onDisabled={() => { changed(); onClose() }} />
            : <Start onStarted={setEnrolment} />}
      </DialogContent>
    </Dialog>
  )
}

function ErrorMessage({ id, message }: { id: string; message: string }) {
  return <Alert variant="destructive" role="alert"><AlertDescription id={id}>{message}</AlertDescription></Alert>
}

function PasswordField({ value, onChange }: { value: string; onChange: (value: string) => void }) {
  return (
    <div className="grid gap-2">
      <Label htmlFor="totp-password">Current password</Label>
      <Input id="totp-password" type="password" autoComplete="current-password" value={value}
        onChange={(e) => onChange(e.target.value)} required autoFocus />
    </div>
  )
}

function Start({ onStarted }: { onStarted: (e: { enrolment: TotpEnrolment; etag: string }) => void }) {
  const [password, setPassword] = useState('')
  const start = useMutation({ mutationFn: () => api.startTotp(password), onSuccess: onStarted })
  return (
    <form className="grid gap-4" onSubmit={(e: FormEvent) => { e.preventDefault(); start.mutate() }}>
      <p className="text-sm">Two-factor login is off.</p>
      <PasswordField value={password} onChange={setPassword} />
      {start.isError && <ErrorMessage id="totp-start-error" message={start.error.message} />}
      <Button type="submit" disabled={start.isPending || !password}>Set up</Button>
    </form>
  )
}

function Confirm({ enrolment, etag, onEnabled }: {
  enrolment: TotpEnrolment; etag: string; onEnabled: (codes: string[]) => void
}) {
  const [code, setCode] = useState('')
  const confirm = useMutation({
    mutationFn: () => api.confirmTotp(code, etag),
    onSuccess: (r) => onEnabled(r.recovery_codes),
    onError: () => setCode(''),
  })
  return (
    <form className="grid gap-4" onSubmit={(e: FormEvent) => { e.preventDefault(); confirm.mutate() }}>
      <p className="text-sm">Scan this with your authenticator app, or type the key into it.</p>
      {enrolment.qr && (
        // White in both themes, with the four-module margin scanners need.
        <svg role="img" aria-label="QR code for your authenticator app" shapeRendering="crispEdges"
          viewBox={`-4 -4 ${enrolment.qr.size + 8} ${enrolment.qr.size + 8}`} className="size-48 justify-self-center">
          <rect x="-4" y="-4" width="100%" height="100%" fill="#fff" />
          <path d={enrolment.qr.path} fill="#000" />
        </svg>
      )}
      <div className="grid gap-1">
        <span id="totp-key-label" className="text-sm font-medium">Key</span>
        <code aria-labelledby="totp-key-label" className="rounded-md border bg-muted p-2 text-sm break-all" data-testid="totp-secret">
          {enrolment.secret.match(/.{1,4}/g)?.join(' ')}
        </code>
      </div>
      <div className="grid gap-2">
        <Label htmlFor="totp-code">Code</Label>
        <Input id="totp-code" name="code" autoComplete="one-time-code" inputMode="numeric" maxLength={64} value={code}
          onChange={(e) => setCode(e.target.value)} required autoFocus
          aria-invalid={confirm.isError || undefined} aria-describedby={confirm.isError ? 'totp-confirm-error' : undefined} />
      </div>
      {confirm.isError && <ErrorMessage id="totp-confirm-error" message={confirm.error.message} />}
      <p className="text-xs text-muted-foreground">Your other sessions are signed out when you enable it.</p>
      <Button type="submit" disabled={confirm.isPending || !code}>Enable</Button>
    </form>
  )
}

function RecoveryCodes({ codes, onDone }: { codes: string[]; onDone: () => void }) {
  const [copied, setCopied] = useState(false)
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(codes.join('\n'))
      setCopied(true)
    } catch {
      /* clipboard unavailable: the codes are on screen and selectable */
    }
  }
  return (
    <div className="grid gap-4">
      <p className="text-sm" role="status">
        Two-factor login is on. Save these recovery codes now: they are not shown again. Each one works once in place of
        a code, for when you do not have your device.
      </p>
      <ul className="grid grid-cols-1 gap-1 rounded-md border bg-muted p-3 font-mono text-sm sm:grid-cols-2" data-testid="recovery-codes">
        {codes.map((c) => <li key={c}>{c}</li>)}
      </ul>
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" onClick={() => void copy()}>{copied ? 'Copied' : 'Copy codes'}</Button>
        <Button onClick={onDone}>I have saved them</Button>
      </div>
    </div>
  )
}

function Disable({ remaining, onDisabled }: { remaining: number; onDisabled: () => void }) {
  const [password, setPassword] = useState('')
  const [input, setInput] = useState(EMPTY_CODE)
  const disable = useMutation({
    mutationFn: async () => {
      const { etag } = await api.totp()
      await api.disableTotp(password, secondFactor(input), etag)
    },
    onSuccess: onDisabled,
    onError: () => setInput({ ...input, value: '' }),
  })
  return (
    <form className="grid gap-4" onSubmit={(e: FormEvent) => { e.preventDefault(); disable.mutate() }}>
      <p className="text-sm">Two-factor login is on. Unused recovery codes: {remaining}.</p>
      <PasswordField value={password} onChange={setPassword} />
      <CodeField id="totp-disable-code" input={input} onChange={setInput}
        errorId={disable.isError ? 'totp-disable-error' : undefined} />
      {disable.isError && <ErrorMessage id="totp-disable-error" message={disable.error.message} />}
      <Button type="submit" variant="destructive" disabled={disable.isPending || !password || !input.value}>
        Turn off two-factor login
      </Button>
    </form>
  )
}
