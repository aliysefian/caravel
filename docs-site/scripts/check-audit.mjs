import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

export function assess(report, allowlist) {
  if (report.error || !report.vulnerabilities)
    throw new Error(JSON.stringify(report.error ?? report))
  const advisories = new Map()
  for (const vulnerability of Object.values(report.vulnerabilities)) {
    for (const via of vulnerability.via) {
      if (typeof via === 'string') continue
      const id = via.url.match(/GHSA-[\w-]+$/)?.[0]
      if (!id) throw new Error(`Unknown advisory URL: ${via.url}`)
      advisories.set(`${via.name}:${id}`, { severity: via.severity })
    }
  }
  if (report.metadata.vulnerabilities.total && !advisories.size) {
    throw new Error('npm reported vulnerabilities without a concrete advisory')
  }

  const accepted = new Map(
    allowlist.accepted.map((entry) => [`${entry.package}:${entry.id}`, entry]),
  )
  const unexpected = [...advisories].filter(
    ([key, advisory]) => !accepted.has(key) || accepted.get(key).severity !== advisory.severity,
  )
  const stale = [...accepted.keys()].filter((key) => !advisories.has(key))
  return { advisories, unexpected, stale }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const allowlist = JSON.parse(readFileSync(new URL('../audit-allowlist.json', import.meta.url)))
  let output
  try {
    output = execFileSync('npm', ['audit', '--json'], { encoding: 'utf8' })
  } catch (error) {
    if (!error.stdout) throw error
    output = error.stdout
  }

  const { advisories, unexpected, stale } = assess(JSON.parse(output), allowlist)
  if (unexpected.length || stale.length) {
    console.error(
      'Unaccepted advisories:',
      unexpected.map(([key]) => key),
    )
    console.error('Stale allowlist entries:', stale)
    process.exitCode = 1
  } else {
    console.log(
      `npm audit: ${advisories.size} documented build-time advisories, no unaccepted advisories`,
    )
  }
}
