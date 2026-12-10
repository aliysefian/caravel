// Shared by Astro, content syncing and deployment checks.
export const site = process.env.SITE_URL || 'https://aliysefian.github.io'
export const base = (process.env.SITE_BASE ?? '/caravel').replace(/^\/*|\/*$/g, '')
export const basePath = base ? `/${base}` : ''
export const repo = 'https://github.com/aliysefian/caravel'

export function withBase(path = '') {
  return `${basePath}/${path.replace(/^\/+/, '')}`
}
