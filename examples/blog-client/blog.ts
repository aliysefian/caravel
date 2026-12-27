import { fileURLToPath } from 'node:url'

/** The blog binary: `BLOG_BIN`, or the workspace's release build. */
export const BLOG_BIN = process.env.BLOG_BIN ?? fileURLToPath(new URL('../../target/release/blog', import.meta.url))
