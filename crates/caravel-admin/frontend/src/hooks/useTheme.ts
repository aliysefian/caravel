import { useEffect, useState } from 'react'

const KEY = 'caravel-admin-theme'

function savedTheme(): 'light' | 'dark' {
  try {
    return window.localStorage.getItem(KEY) === 'dark' ? 'dark' : 'light'
  } catch {
    return 'light'
  }
}

export function useTheme() {
  const [theme, setTheme] = useState(savedTheme)
  useEffect(() => {
    document.documentElement.classList.toggle('dark', theme === 'dark')
    document.documentElement.style.colorScheme = theme
    try {
      window.localStorage.setItem(KEY, theme)
    } catch {
      // Private browsing can deny storage; the current choice still applies.
    }
  }, [theme])
  return [theme, () => setTheme((current) => current === 'dark' ? 'light' : 'dark')] as const
}
