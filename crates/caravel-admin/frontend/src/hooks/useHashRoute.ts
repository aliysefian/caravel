import { useEffect, useState } from 'react'

/** Current model slug from `#/<slug>`; empty string when none. */
export function useHashRoute(): [string, (slug: string) => void] {
  const read = () => decodeURIComponent(window.location.hash.replace(/^#\/?/, ''))
  const [slug, setSlug] = useState(read)
  useEffect(() => {
    const on = () => setSlug(read())
    window.addEventListener('hashchange', on)
    return () => window.removeEventListener('hashchange', on)
  }, [])
  return [slug, (s) => (window.location.hash = `#/${encodeURIComponent(s)}`)]
}
