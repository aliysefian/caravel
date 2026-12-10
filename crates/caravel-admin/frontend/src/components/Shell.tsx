import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { LogOut, Menu } from 'lucide-react'
import { useState } from 'react'
import { api } from '@/api'
import { AuditPage } from '@/components/AuditPage'
import { ModelPage } from '@/components/ModelPage'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Skeleton } from '@/components/ui/skeleton'
import { useHashRoute } from '@/hooks/useHashRoute'
import { cn } from '@/lib/utils'
import type { ModelMeta } from '@/api'

const AUDIT_ROUTE = '_/audit'

function Nav({
  models,
  active,
  onSelect,
  showAudit,
}: {
  models: ModelMeta[]
  active: string
  onSelect: (slug: string) => void
  showAudit: boolean
}) {
  const items = [
    ...models.map((m) => ({ key: m.slug, label: m.verbose_name_plural })),
    ...(showAudit ? [{ key: AUDIT_ROUTE, label: 'Audit log' }] : []),
  ]
  return (
    <nav aria-label="Models" className="grid gap-1">
      {items.map((m) => (
        <button
          key={m.key}
          type="button"
          onClick={() => onSelect(m.key)}
          aria-current={m.key === active ? 'page' : undefined}
          className={cn(
            'rounded-md px-3 py-2 text-left text-sm font-medium transition-colors hover:bg-accent focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none',
            m.key === active && 'bg-accent text-accent-foreground',
          )}
        >
          {m.label}
        </button>
      ))}
    </nav>
  )
}

export function Shell({ username }: { username: string }) {
  const qc = useQueryClient()
  const [route, navigate] = useHashRoute()
  const [menuOpen, setMenuOpen] = useState(false)
  const models = useQuery({ queryKey: ['models'], queryFn: api.models })
  const logout = useMutation({
    mutationFn: api.logout,
    onSettled: () => {
      // Drop cached data first, then flip the (still observed) session query,
      // so App re-renders to the login screen. qc.clear() would detach it.
      qc.removeQueries({ queryKey: ['records'] })
      qc.removeQueries({ queryKey: ['record'] })
      qc.removeQueries({ queryKey: ['choices'] })
      qc.removeQueries({ queryKey: ['models'] })
      qc.setQueryData(['session'], null)
    },
  })

  const list = models.data?.models ?? []
  const perms = models.data?.permissions
  const isSuper = perms?.is_superuser ?? false
  const auditActive = isSuper && route === AUDIT_ROUTE
  const active = auditActive ? undefined : (list.find((m) => m.slug === route) ?? list[0])
  const activeKey = auditActive ? AUDIT_ROUTE : (active?.slug ?? '')

  const select = (slug: string) => {
    navigate(slug)
    setMenuOpen(false)
  }

  return (
    <div className="flex min-h-screen flex-col">
      <header className="flex items-center gap-2 border-b px-4 py-3">
        <Button variant="ghost" size="icon" className="md:hidden" aria-label="Open navigation" onClick={() => setMenuOpen(true)}>
          <Menu />
        </Button>
        <h1 className="text-lg font-semibold">Caravel admin</h1>
        <div className="ml-auto flex items-center gap-3 text-sm">
          <span className="text-muted-foreground" data-testid="current-user">
            {username}
          </span>
          <Button variant="outline" size="sm" onClick={() => logout.mutate()} disabled={logout.isPending}>
            <LogOut /> Sign out
          </Button>
        </div>
      </header>

      <Sheet open={menuOpen} onOpenChange={setMenuOpen}>
        <SheetContent side="left" className="w-64">
          <SheetHeader>
            <SheetTitle>Models</SheetTitle>
            <SheetDescription className="sr-only">Choose a model to manage</SheetDescription>
          </SheetHeader>
          <div className="px-4">
            <Nav models={list} active={activeKey} onSelect={select} showAudit={isSuper} />
          </div>
        </SheetContent>
      </Sheet>

      <div className="flex flex-1">
        <aside className="hidden w-56 shrink-0 border-r p-3 md:block">
          {models.isPending ? (
            <div className="grid gap-2" role="status">
              <span className="sr-only">Loading models…</span>
              <Skeleton className="h-8" />
            </div>
          ) : (
            <Nav models={list} active={activeKey} onSelect={select} showAudit={isSuper} />
          )}
        </aside>
        <main className="min-w-0 flex-1 p-4 md:p-6">
          {models.isError ? (
            <Alert variant="destructive" role="alert">
              <AlertDescription>Could not load the model list.</AlertDescription>
            </Alert>
          ) : auditActive ? (
            <AuditPage />
          ) : active ? (
            <ModelPage key={active.slug} model={active} actions={perms?.models[active.slug] ?? []} />
          ) : models.isSuccess ? (
            <p className="text-muted-foreground">
              {isSuper
                ? 'No models are registered in this admin.'
                : 'You do not have access to any models. Ask an administrator to grant you permissions.'}
            </p>
          ) : null}
        </main>
      </div>
    </div>
  )
}
