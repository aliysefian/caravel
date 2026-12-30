import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useState, type FormEvent } from 'react'
import { api, ApiRequestError } from '@/api'
import { CodeField, EMPTY_CODE, secondFactor } from '@/components/CodeField'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

export function Login() {
  const qc = useQueryClient()
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const [challenge, setChallenge] = useState<string | null>(null)
  const [expired, setExpired] = useState(false)
  const login = useMutation({
    mutationFn: () => api.login(username, password),
    onSuccess: (s) => {
      setPassword('')
      setExpired(false)
      if ('challenge' in s) setChallenge(s.challenge)
      else qc.setQueryData(['session'], s)
    },
  })

  const message = (() => {
    const e = login.error
    if (!e) return expired ? 'Please sign in again: the sign-in took too long or your account changed.' : null
    if (e instanceof ApiRequestError && e.status === 401) return 'Invalid username or password.'
    if (e instanceof ApiRequestError && e.status === 429) return 'Too many attempts. Please wait and try again.'
    return 'Sign-in failed. Please try again.'
  })()

  const submit = (ev: FormEvent) => {
    ev.preventDefault()
    login.mutate()
  }

  return (
    <main className="flex min-h-screen items-center justify-center p-4">
      <Card className="w-full max-w-sm">
        <CardHeader>
          <CardTitle>Caravel admin</CardTitle>
          <CardDescription>
            {challenge === null ? 'Sign in with your administrator account.' : 'Two-factor login: one more step.'}
          </CardDescription>
        </CardHeader>
        <CardContent>
          {challenge !== null ? (
            <SecondStep challenge={challenge} onBack={(ended) => { setChallenge(null); setExpired(ended) }} />
          ) : <form onSubmit={submit} className="grid gap-4" noValidate>
            {message && (
              <Alert variant="destructive" role="alert">
                <AlertDescription>{message}</AlertDescription>
              </Alert>
            )}
            <div className="grid gap-2">
              <Label htmlFor="username">Username</Label>
              <Input
                id="username"
                name="username"
                autoComplete="username"
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                required
                autoFocus
              />
            </div>
            <div className="grid gap-2">
              <Label htmlFor="password">Password</Label>
              <Input
                id="password"
                name="password"
                type="password"
                autoComplete="current-password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                required
              />
            </div>
            <Button type="submit" disabled={login.isPending || !username || !password}>
              {login.isPending ? 'Signing in…' : 'Sign in'}
            </Button>
          </form>}
        </CardContent>
      </Card>
    </main>
  )
}

/** The code after the password. `onBack(true)` when the server no longer accepts this sign-in. */
function SecondStep({ challenge, onBack }: { challenge: string; onBack: (ended: boolean) => void }) {
  const qc = useQueryClient()
  const [input, setInput] = useState(EMPTY_CODE)
  const verify = useMutation({
    mutationFn: () => api.loginTotp(challenge, secondFactor(input)),
    onSuccess: (s) => qc.setQueryData(['session'], s),
    onError: (e) => {
      setInput({ ...input, value: '' })
      if (e instanceof ApiRequestError && e.status === 401) onBack(true)
    },
  })
  const message = (() => {
    const e = verify.error
    if (!e) return null
    if (e instanceof ApiRequestError && e.status === 403) {
      return input.recovery
        ? 'This recovery code is wrong or was used before.'
        : 'This code is wrong or was used before. Wait for the next one and try again.'
    }
    if (e instanceof ApiRequestError && e.status === 429) return 'Too many attempts. Please wait and try again.'
    return 'Sign-in failed. Please try again.'
  })()

  return (
    <form className="grid gap-4" noValidate onSubmit={(ev) => { ev.preventDefault(); verify.mutate() }}>
      {message && (
        <Alert variant="destructive" role="alert">
          <AlertDescription id="second-step-error">{message}</AlertDescription>
        </Alert>
      )}
      <CodeField id="second-step-code" input={input} onChange={(next) => {
        if (next.recovery !== input.recovery) verify.reset()
        setInput(next)
      }} errorId={message ? 'second-step-error' : undefined} autoFocus />
      <Button type="submit" disabled={verify.isPending || !input.value}>
        {verify.isPending ? 'Signing in…' : 'Sign in'}
      </Button>
      <Button type="button" variant="ghost" onClick={() => onBack(false)}>Back</Button>
    </form>
  )
}
