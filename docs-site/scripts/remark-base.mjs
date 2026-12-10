import { basePath } from '../site.config.mjs'

// Keep historical Markdown URLs readable in GitHub; adapt them only in site output.
export default function remarkBase() {
  return (tree) => {
    function walk(node) {
      if (typeof node.url === 'string' && /^\/caravel(?:\/|$)/.test(node.url)) {
        node.url = basePath + node.url.slice('/caravel'.length)
      }
      for (const child of node.children || []) walk(child)
    }
    walk(tree)
  }
}
