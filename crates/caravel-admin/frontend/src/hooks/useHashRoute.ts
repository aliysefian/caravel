import { useEffect, useState } from 'react'

export interface AdminRoute {
  slug: string
  recordId: string | null
}

/** Superuser pages that are not models. */
const SPECIAL_ROUTES = new Set(['_/audit', '_/users', '_/groups'])

/** Hash URLs remain readable and work on a static embedded admin page. */
export function useHashRoute(): [AdminRoute, (slug: string, recordId?: string | null) => void] {
  const read = (): AdminRoute => {
    const raw = window.location.hash.replace(/^#\/?/, '')
    if (SPECIAL_ROUTES.has(raw)) return { slug: raw, recordId: null }
    const parts = raw.split('/')
    if (parts.length > 2) return { slug: '', recordId: null }
    try {
      return { slug: decodeURIComponent(parts[0]), recordId: parts[1] ? decodeURIComponent(parts[1]) : null }
    } catch {
      return { slug: '', recordId: null }
    }
  }
  const [route, setRoute] = useState(read)
  useEffect(() => {
    const on = () => setRoute(read())
    window.addEventListener('hashchange', on)
    return () => window.removeEventListener('hashchange', on)
  }, [])
  return [route, (slug, recordId) => {
    window.location.hash = SPECIAL_ROUTES.has(slug)
      ? `#/${slug}`
      : `#/${encodeURIComponent(slug)}${recordId == null ? '' : `/${encodeURIComponent(recordId)}`}`
  }]
}
