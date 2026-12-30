import { useQuery } from '@tanstack/react-query'
import { useId } from 'react'
import { api, type FieldMeta, type ModelMeta } from '@/api'
import { recordLabel } from '@/components/RelatedField'
import { displayText, type Choices, type FieldDiff, type Outcome } from '@/lib/recordForm'

const focusOnMount = (element: HTMLElement | null) => element?.focus()

const RESOLVED: Record<Exclude<Outcome, 'conflict'>, string> = {
  mine: 'Only you changed this. Your value is kept.',
  theirs: 'Only someone else changed this. The current value is used.',
  same: 'You both made the same change.',
  readonly: 'Someone else changed this. You cannot edit it here.',
}

/** Always a text node: the values are user-controlled. */
function Value({ id, field, raw, models }: { id?: string; field: FieldMeta; raw: unknown; models: ModelMeta[] }) {
  const target = raw == null ? undefined : models.find((m) => m.slug === field.foreign_key?.model)
  const related = useQuery({
    queryKey: ['choices', target?.slug, String(raw)],
    queryFn: () => api.choices(target!.slug, [String(raw)]),
    enabled: target !== undefined,
  }).data?.[0]
  const text = target && related ? `${recordLabel(target, related)} (#${String(raw)})` : displayText(field, raw)
  if (text === null || text === '') {
    return <span id={id} className="text-sm text-muted-foreground italic">{text === null ? 'No value' : 'Empty text'}</span>
  }
  const long = text.length > 300 || text.split('\n').length > 8
  return (
    // A long value scrolls, so it must be reachable by keyboard.
    <pre id={id} tabIndex={long ? 0 : undefined}
      className="max-h-40 overflow-y-auto font-sans text-sm break-words whitespace-pre-wrap">{text}</pre>
  )
}

/**
 * What to do about a record that someone else changed while it was being edited: every field that differs, with the
 * value the user started from, their own and the current one. Only real conflicts ask for a choice.
 */
export function MergePanel({ diffs, choices, onChoose, models }: {
  diffs: FieldDiff[]
  choices: Choices
  onChoose: (field: string, side: 'mine' | 'theirs') => void
  models: ModelMeta[]
}) {
  const id = useId()
  const conflicts = diffs.filter((d) => d.outcome === 'conflict')
  const resolved = diffs.filter((d) => d.outcome !== 'conflict')
  const open = conflicts.filter((d) => !choices[d.field.name]).length

  return (
    <section aria-labelledby={`${id}-title`} className="grid gap-4" data-testid="merge-panel">
      <div className="grid gap-1">
        <h3 id={`${id}-title`} ref={focusOnMount} tabIndex={-1} className="font-semibold outline-none">
          Compare the changes
        </h3>
        <p className="text-sm text-muted-foreground" aria-live="polite">
          {conflicts.length === 0
            ? 'No field was changed by both of you.'
            : open === 0
              ? 'Every conflict is settled.'
              : `${open} of ${conflicts.length} conflicting field${conflicts.length === 1 ? '' : 's'} still need${open === 1 ? 's' : ''} your choice.`}
        </p>
      </div>

      {conflicts.map(({ field, base, mine, theirs }) => (
        <fieldset key={field.name} className="grid min-w-0 gap-3 rounded-md border p-3" data-testid={`merge-${field.name}`}>
          <legend className="px-1 text-sm font-medium">{field.label}: changed by both</legend>
          <div className="grid gap-1">
            <span className="text-xs text-muted-foreground">You started from</span>
            <Value field={field} raw={base} models={models} />
          </div>
          {([['mine', 'Use your value', mine], ['theirs', 'Use the current value', theirs]] as const).map(([side, label, raw]) => (
            <div key={side} className="grid gap-1">
              <label className="flex items-center gap-2 text-sm font-medium">
                <input type="radio" name={`${id}-${field.name}`} className="accent-primary" checked={choices[field.name] === side}
                  aria-describedby={`${id}-${field.name}-${side}`} onChange={() => onChoose(field.name, side)} />
                {label}
              </label>
              <div className="pl-6"><Value id={`${id}-${field.name}-${side}`} field={field} raw={raw} models={models} /></div>
            </div>
          ))}
        </fieldset>
      ))}

      {resolved.length > 0 && (
        <div className="grid gap-2">
          <h4 className="text-sm font-medium">Resolved automatically</h4>
          <ul className="grid gap-2">
            {resolved.map(({ field, outcome, base, mine, theirs }) => (
              <li key={field.name} className="grid gap-2 rounded-md border p-3" data-testid={`merge-${field.name}`}>
                <p className="text-sm">
                  <span className="font-medium">{field.label}.</span> {RESOLVED[outcome as keyof typeof RESOLVED]}
                </p>
                <dl className="grid gap-2 sm:grid-cols-3">
                  {([['You started from', base], ['Your value', mine], ['Current value', theirs]] as const).map(([label, raw]) => (
                    <div key={label} className="min-w-0">
                      <dt className="text-xs text-muted-foreground">{label}</dt>
                      <dd><Value field={field} raw={raw} models={models} /></dd>
                    </div>
                  ))}
                </dl>
              </li>
            ))}
          </ul>
        </div>
      )}
    </section>
  )
}
