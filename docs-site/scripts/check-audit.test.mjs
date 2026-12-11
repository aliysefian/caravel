import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { assess } from './check-audit.mjs'

const allowlist = JSON.parse(readFileSync(new URL('../audit-allowlist.json', import.meta.url)))
const vulnerability = (id, severity = 'moderate') => ({
  via: [{ name: 'css-what', severity, url: `https://github.com/advisories/${id}` }],
})
const report = (extra = {}) => ({
  vulnerabilities: Object.fromEntries([
    ...allowlist.accepted.map(({ id }) => [id, vulnerability(id)]),
    ...Object.entries(extra),
  ]),
  metadata: { vulnerabilities: { total: allowlist.accepted.length + Object.keys(extra).length } },
})

test('rejects a new vulnerability, including a transitive one', () => {
  assert.deepEqual(assess(report(), allowlist).unexpected, [])
  const novel = assess(report({ new: vulnerability('GHSA-1111-2222-3333') }), allowlist)
  assert.deepEqual(
    novel.unexpected.map(([key]) => key),
    ['css-what:GHSA-1111-2222-3333'],
  )
})

test('rejects severity increases and stale exceptions', () => {
  assert.equal(
    assess(
      report({ [allowlist.accepted[0].id]: vulnerability(allowlist.accepted[0].id, 'high') }),
      allowlist,
    ).unexpected.length,
    1,
  )
  const withoutOne = report()
  delete withoutOne.vulnerabilities[allowlist.accepted[0].id]
  assert.deepEqual(assess(withoutOne, allowlist).stale, [`css-what:${allowlist.accepted[0].id}`])
})
