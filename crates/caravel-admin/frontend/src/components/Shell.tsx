import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { KeyRound, Mail, LogOut, Menu, Moon, ShieldCheck, Sun } from 'lucide-react'
import { useState } from 'react'
import { api } from '@/api'
import { AuditPage } from '@/components/AuditPage'
import { GroupsPage } from '@/components/GroupsPage'
import { JobsPage } from '@/components/JobsPage'
import { ModelPage } from '@/components/ModelPage'
import { EmailDialog } from '@/components/EmailDialog'
import { PasswordDialog } from '@/components/PasswordDialog'
import { SecurityDialog } from '@/components/SecurityDialog'
import { SessionsPage } from '@/components/SessionsPage'
import { TokensPage } from '@/components/TokensPage'
import { UsersPage } from '@/components/UsersPage'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Skeleton } from '@/components/ui/skeleton'
import { useHashRoute } from '@/hooks/useHashRoute'
import { useTheme } from '@/hooks/useTheme'
import { cn } from '@/lib/utils'
import type { ModelMeta } from '@/api'

const AUDIT_ROUTE = '_/audit'
const USERS_ROUTE = '_/users'
const GROUPS_ROUTE = '_/groups'
const TOKENS_ROUTE = '_/tokens'
const JOBS_ROUTE = '_/jobs'
const SESSIONS_ROUTE = '_/sessions'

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
    // Personal, not superuser-gated: every staff account manages own sessions.
    { key: SESSIONS_ROUTE, label: 'My sessions' },
    ...(showAudit ? [{ key: AUDIT_ROUTE, label: 'Audit log' }] : []),
    ...(showAudit ? [{ key: USERS_ROUTE, label: 'Users and permissions' }] : []),
    ...(showAudit ? [{ key: GROUPS_ROUTE, label: 'Groups' }] : []),
    ...(showAudit ? [{ key: TOKENS_ROUTE, label: 'API tokens' }] : []),
    ...(showAudit ? [{ key: JOBS_ROUTE, label: 'Jobs' }] : []),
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
  const [theme, toggleTheme] = useTheme()
  const [menuOpen, setMenuOpen] = useState(false)
  const [passwordOpen, setPasswordOpen] = useState(false)
  const [emailOpen, setEmailOpen] = useState(false)
  const [securityOpen, setSecurityOpen] = useState(false)
  const models = useQuery({ queryKey: ['models'], queryFn: api.models })
  const signOutLocally = () => {
    // Drop cached data first, then flip the (still observed) session query,
    // so App re-renders to the login screen. qc.clear() would detach it.
    qc.removeQueries({ queryKey: ['records'] })
    qc.removeQueries({ queryKey: ['record'] })
    qc.removeQueries({ queryKey: ['choices'] })
    qc.removeQueries({ queryKey: ['models'] })
    qc.removeQueries({ queryKey: ['sessions'] })
    qc.setQueryData(['session'], null)
  }
  const logout = useMutation({
    mutationFn: api.logout,
    onSettled: signOutLocally,
  })

  const list = models.data?.models ?? []
  const perms = models.data?.permissions
  const isSuper = perms?.is_superuser ?? false
  const auditActive = isSuper && route.slug === AUDIT_ROUTE
  const usersActive = isSuper && route.slug === USERS_ROUTE
  const groupsActive = isSuper && route.slug === GROUPS_ROUTE
  const tokensActive = isSuper && route.slug === TOKENS_ROUTE
  const jobsActive = isSuper && route.slug === JOBS_ROUTE
  // Own sessions are personal: every staff account has this page, no gate.
  const sessionsActive = route.slug === SESSIONS_ROUTE
  const special = auditActive || usersActive || groupsActive || tokensActive || jobsActive || sessionsActive
  const active = special ? undefined : (list.find((m) => m.slug === route.slug) ?? list[0])
  const activeKey = auditActive
    ? AUDIT_ROUTE
    : usersActive
      ? USERS_ROUTE
      : groupsActive
        ? GROUPS_ROUTE
        : tokensActive
          ? TOKENS_ROUTE
          : jobsActive
            ? JOBS_ROUTE
            : sessionsActive
              ? SESSIONS_ROUTE
              : (active?.slug ?? '')

  const select = (slug: string) => {
    navigate(slug)
    setMenuOpen(false)
  }

  return (
    <div className="flex min-h-screen flex-col">
      <header className="flex items-center gap-1 border-b px-3 py-3 sm:gap-2 sm:px-4">
        <Button variant="ghost" size="icon" className="md:hidden" aria-label="Open navigation" onClick={() => setMenuOpen(true)}>
          <Menu />
        </Button>
        <h1 className="min-w-0 truncate text-lg font-semibold">Caravel admin</h1>
        <div className="ml-auto flex items-center gap-1 text-sm sm:gap-2 md:gap-3">
          <Button variant="ghost" size="icon" aria-label={`Switch to ${theme === 'dark' ? 'light' : 'dark'} theme`}
            title={`Switch to ${theme === 'dark' ? 'light' : 'dark'} theme`} onClick={toggleTheme}>
            {theme === 'dark' ? <Sun /> : <Moon />}
          </Button>
          <span className="hidden text-muted-foreground sm:inline" data-testid="current-user">
            {username}
          </span>
          <Button variant="ghost" size="icon" aria-label="Change password" title="Change password" onClick={() => setPasswordOpen(true)}><KeyRound /></Button>
          <Button variant="ghost" size="icon" aria-label="Email address" title="Email address" onClick={() => setEmailOpen(true)}><Mail /></Button>
          <Button variant="ghost" size="icon" aria-label="Two-factor login" title="Two-factor login" onClick={() => setSecurityOpen(true)}><ShieldCheck /></Button>
          <Button variant="outline" size="sm" onClick={() => logout.mutate()} disabled={logout.isPending}>
            <LogOut /> <span className="hidden sm:inline">Sign out</span>
          </Button>
        </div>
      </header>
      {passwordOpen && <PasswordDialog onClose={() => setPasswordOpen(false)} />}
      {emailOpen && <EmailDialog onClose={() => setEmailOpen(false)} />}
      {securityOpen && <SecurityDialog onClose={() => setSecurityOpen(false)} />}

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
          ) : usersActive ? (
            <UsersPage models={list} currentUser={username} />
          ) : groupsActive ? (
            <GroupsPage models={list} />
          ) : tokensActive ? (
            <TokensPage />
          ) : jobsActive ? (
            <JobsPage />
          ) : sessionsActive ? (
            <SessionsPage onCurrentRevoked={signOutLocally} />
          ) : active ? (
            <ModelPage
              key={active.slug}
              model={active}
              actions={perms?.models[active.slug] ?? []}
              recordId={route.slug === active.slug ? route.recordId : null}
              navigateRecord={(id) => navigate(active.slug, id)}
            />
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
