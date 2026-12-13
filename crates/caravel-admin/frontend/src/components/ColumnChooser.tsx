import { Columns3 } from 'lucide-react'
import type { FieldMeta } from '@/api'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog'
import { Label } from '@/components/ui/label'

export function ColumnChooser({ fields, visible, onChange }: {
  fields: FieldMeta[]
  visible: string[]
  onChange: (names: string[]) => void
}) {
  const selected = new Set(visible)
  const toggle = (field: FieldMeta, checked: boolean) => {
    const next = new Set(selected)
    if (checked) next.add(field.name)
    else next.delete(field.name)
    for (const item of fields) if (item.primary_key) next.add(item.name)
    onChange(fields.filter((item) => next.has(item.name)).map((item) => item.name))
  }

  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button type="button" variant="outline" size="icon" aria-label="Choose columns" title="Choose columns">
          <Columns3 />
        </Button>
      </DialogTrigger>
      <DialogContent className="sm:max-w-sm">
        <DialogHeader>
          <DialogTitle>Visible columns</DialogTitle>
          <DialogDescription className="sr-only">Choose which fields appear in this list.</DialogDescription>
        </DialogHeader>
        <div className="grid gap-3">
          {fields.map((field) => (
            <div key={field.name} className="flex items-center gap-3">
              <Checkbox
                id={`column-${field.name}`}
                checked={selected.has(field.name)}
                disabled={field.primary_key}
                onCheckedChange={(checked) => toggle(field, checked === true)}
              />
              <Label htmlFor={`column-${field.name}`} className="flex-1">
                {field.label}
              </Label>
            </div>
          ))}
        </div>
      </DialogContent>
    </Dialog>
  )
}
