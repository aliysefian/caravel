export const repo = 'https://github.com/aliysefian/caravel'
export const href = (path = '') =>
  `${import.meta.env.BASE_URL.replace(/\/$/, '')}/${path.replace(/^\//, '')}`
export const navigation = [
  ['Documentation', 'tutorial/introduction/'],
  ['Guides', 'guides/rest-framework/'],
  ['API Reference', 'reference/api/'],
  ['Examples', 'guides/blog-example/'],
] as const
