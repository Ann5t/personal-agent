// Names are presentation, not identity. Use the same order as the request
// (new uploads, then existing references) when distinguishing duplicates.
export function fileLabels(names: string[]) {
  const counts = new Map<string, number>()
  for (const n of names) counts.set(n, (counts.get(n) || 0) + 1)
  const seen = new Map<string, number>()
  return names.map((n) => {
    if (counts.get(n) === 1) return n
    const at = (seen.get(n) || 0) + 1
    seen.set(n, at)
    return at + ' · ' + n
  })
}
