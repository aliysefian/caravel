// The edit form's state and its three-way merge. Everything here follows the field metadata; nothing knows a model.
import type { FieldMeta, RecordData } from '@/api'

export type FormValues = Record<string, string | boolean>

export const isFile = (field: FieldMeta) => field.kind === 'file' || field.kind === 'image'

/** The readable end of a storage key: `posts/cover/2026/12/<32 hex digits>-sunset.png`. */
export const fileName = (key: unknown) => String(key).split('/').pop()!.replace(/^[0-9a-f]{32}-/, '')

function localDateTime(raw: unknown): string {
  const parsed = new Date(String(raw))
  if (Number.isNaN(parsed.getTime())) return String(raw)
  const shifted = new Date(parsed.getTime() - parsed.getTimezoneOffset() * 60_000)
  return shifted.toISOString().slice(0, 16)
}

export function initial(fields: FieldMeta[], record: RecordData | null): FormValues {
  const v: FormValues = {}
  for (const f of fields) {
    const raw = record?.[f.name]
    v[f.name] = f.kind === 'boolean'
      ? raw === true
      : raw === null || raw === undefined
        ? ''
        : f.kind === 'json'
          ? JSON.stringify(raw, null, 2)
          : f.kind === 'datetime'
            ? localDateTime(raw)
            : String(raw)
  }
  return v
}

/**
 * Convert form state to a JSON payload; the server remains the authority on validity. `source` is the record the
 * form was filled from: a date-time input holds minutes, so an untouched one is sent back as it came, seconds
 * included.
 */
export function toPayload(fields: FieldMeta[], values: FormValues, source: RecordData | null): RecordData {
  const out: RecordData = {}
  for (const f of fields) {
    const v = values[f.name]
    if (f.kind === 'boolean') {
      out[f.name] = v === true
    } else if (v === '') {
      if (f.nullable) out[f.name] = null
      else if (f.kind !== 'integer') out[f.name] = '' // let the server say "blank"
      // empty non-nullable integer: omit so the server reports "required"
    } else if (f.kind === 'integer') {
      out[f.name] = Number(v)
    } else if (f.kind === 'json') {
      try {
        out[f.name] = JSON.parse(String(v))
      } catch {
        out[f.name] = v
      }
    } else if (f.kind === 'datetime') {
      const untouched = source?.[f.name] != null && v === localDateTime(source[f.name])
      out[f.name] = untouched ? source[f.name] : new Date(String(v)).toISOString()
    } else {
      out[f.name] = v
    }
  }
  return out
}

/**
 * How one field that differs between the three versions is settled. Changed on one side only: that side wins.
 * Changed on both to different values: `conflict`, which only the user can settle. `readonly`: changed by someone
 * else and not editable here, so it is shown but never sent.
 */
export type Outcome = 'conflict' | 'mine' | 'theirs' | 'same' | 'readonly'

export interface FieldDiff {
  field: FieldMeta
  outcome: Outcome
  base: unknown
  mine: unknown
  theirs: unknown
}

const same = (a: unknown, b: unknown) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null)

/** The fields that differ between what the user started from, what they entered and what is stored now. */
export function compare(fields: FieldMeta[], base: RecordData, values: FormValues, latest: RecordData): FieldDiff[] {
  return fields.flatMap((field): FieldDiff[] => {
    const [was, theirs] = [base[field.name], latest[field.name]]
    const theyChanged = !same(was, theirs)
    if (!field.editable) return theyChanged ? [{ field, outcome: 'readonly', base: was, mine: was, theirs }] : []
    const value = values[field.name]
    const untouched = value === initial([field], base)[field.name]
    const mine = untouched ? was : toPayload([field], values, base)[field.name]
    const iChanged = !same(was, mine)
    if (!iChanged && !theyChanged) return []
    const agree = same(mine, theirs) || value === initial([field], latest)[field.name]
    const outcome = !iChanged ? 'theirs' : !theyChanged ? 'mine' : agree ? 'same' : 'conflict'
    return [{ field, outcome, base: was, mine, theirs }]
  })
}

export type Choices = Record<string, 'mine' | 'theirs'>

/** The form after the merge: the current version, plus the user's value wherever it won. */
export function mergedValues(
  editable: FieldMeta[], values: FormValues, latest: RecordData, diffs: FieldDiff[], choices: Choices,
): FormValues {
  const out = initial(editable, latest)
  for (const { field, outcome } of diffs) {
    if (outcome === 'mine' || (outcome === 'conflict' && choices[field.name] === 'mine')) {
      out[field.name] = values[field.name]
    }
  }
  return out
}

/** A value as text for reading; `null` when there is none. */
export function displayText(field: FieldMeta, raw: unknown): string | null {
  if (raw === null || raw === undefined) return null
  if (field.kind === 'boolean') return raw === true ? 'Yes' : 'No'
  if (field.kind === 'enum') return field.choices.find((choice) => choice.value === raw)?.label ?? String(raw)
  if (field.kind === 'json') return JSON.stringify(raw, null, 2)
  if (isFile(field)) return fileName(raw)
  if (field.kind === 'datetime') {
    const parsed = new Date(String(raw))
    return Number.isNaN(parsed.getTime()) ? String(raw) : parsed.toLocaleString()
  }
  return String(raw)
}
