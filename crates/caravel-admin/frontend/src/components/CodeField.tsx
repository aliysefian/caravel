import { useState } from 'react'
import type { SecondFactor } from '@/api'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'

/** What the user typed: a code from the app, or one of the recovery codes. */
export interface CodeInput {
  recovery: boolean
  value: string
}

export const EMPTY_CODE: CodeInput = { recovery: false, value: '' }

export const secondFactor = ({ recovery, value }: CodeInput): SecondFactor =>
  recovery ? { recovery_code: value } : { code: value }

/** One field for either kind of code, with a button to switch between them. */
export function CodeField({ id, input, onChange, errorId, autoFocus }: {
  id: string
  input: CodeInput
  onChange: (input: CodeInput) => void
  /** The element describing the current error, if there is one. */
  errorId?: string
  autoFocus?: boolean
}) {
  const { recovery, value } = input
  const [switched, setSwitched] = useState(false)
  return (
    <div className="grid gap-2">
      <Label htmlFor={id}>{recovery ? 'Recovery code' : 'Code'}</Label>
      <Input
        // A new element per kind: browsers do not re-read `autocomplete` and `inputmode` reliably.
        key={recovery ? 'recovery' : 'code'}
        id={id}
        name={recovery ? 'recovery-code' : 'code'}
        autoComplete={recovery ? 'off' : 'one-time-code'}
        inputMode={recovery ? 'text' : 'numeric'}
        autoCapitalize={recovery ? 'characters' : 'none'}
        spellCheck={false}
        maxLength={64}
        value={value}
        onChange={(e) => onChange({ recovery, value: e.target.value })}
        aria-invalid={errorId ? true : undefined}
        aria-describedby={errorId ? `${errorId} ${id}-help` : `${id}-help`}
        required
        autoFocus={autoFocus || switched}
      />
      <p id={`${id}-help`} className="text-xs text-muted-foreground">
        {recovery
          ? 'One of the codes you saved when you set up two-factor login. Each works once.'
          : 'The six digits your authenticator app shows. Each code works once.'}
      </p>
      <Button type="button" variant="link" size="sm" className="h-auto justify-self-start p-0"
        onClick={() => { setSwitched(true); onChange({ recovery: !recovery, value: '' }) }}>
        {recovery ? 'Use a code from the app' : 'Use a recovery code'}
      </Button>
    </div>
  )
}
