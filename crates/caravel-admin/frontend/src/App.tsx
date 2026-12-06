import { useQuery } from '@tanstack/react-query'
import { Login } from '@/components/Login'
import { Shell } from '@/components/Shell'
import { Skeleton } from '@/components/ui/skeleton'
import { api } from '@/api'

export default function App() {
  const session = useQuery({ queryKey: ['session'], queryFn: api.session })

  if (session.isPending) {
    return (
      <div className="p-8" role="status" aria-live="polite">
        <span className="sr-only">Loading…</span>
        <Skeleton className="h-8 w-48" />
      </div>
    )
  }
  if (session.isError) {
    return (
      <div className="p-8" role="alert">
        Could not reach the server. Reload to try again.
      </div>
    )
  }
  return session.data ? <Shell username={session.data.user.username} /> : <Login />
}
