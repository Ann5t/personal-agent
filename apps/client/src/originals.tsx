import { useSession } from './workspace'
import { fileLabels } from './file-labels'
import { lookup, type Compose, type Choice, type Service, type Citation } from './schema'

function accepts(service: Service | undefined, choice: Choice) {
  return (
    service?.api === 'deepseek' &&
    choice.model === 'deepseek-flash' &&
    /^(?:https:\/\/api\.deepseek\.com|http:\/\/(?:127\.0\.0\.1|localhost):\d+)(?:\/v1)?\/?$/.test(
      service.endpoint,
    )
  )
}

// Keep the user's selection tied to the actual in-memory objects. Indexing
// happens only at send time, so removing one file never selects its neighbour.
export function selectedOriginals(draft: Compose, choice: Choice, service: Service | undefined) {
  const pick = draft.originals
  if (
    !pick ||
    !service ||
    !accepts(service, choice) ||
    pick.service !== choice.service ||
    pick.model !== choice.model ||
    pick.endpoint !== service.endpoint
  )
    return undefined
  const uploads: number[] = [],
    references: number[] = []
  draft.attachments.forEach(({ file }, i) => {
    if (pick.items.includes(file)) uploads.push(i)
  })
  draft.references.forEach((ref, i) => {
    if (pick.items.includes(ref)) references.push(i)
  })
  if (!uploads.length && !references.length) return undefined
  return { service: pick.service, model: pick.model, endpoint: pick.endpoint, uploads, references }
}

export function OriginalChoice() {
  const { info, choice, draft, update } = useSession()
  const { service } = lookup(info, choice)
  if (!service || !accepts(service, choice)) return null
  const options = [
    ...draft.attachments.map(({ file }) => ({ file, name: file.name })),
    ...draft.references.map((ref) => ({ file: ref, name: ref.title })),
  ].filter(({ name }) =>
    /\.(?:pdf|docx?|pptx?|xlsx?|epub|mobi|txt|md|markdown|csv|tsv|tex|jsonl?|ya?ml|xml|toml|js|jsx|tsx?|py|rs|h|c|cpp|java|go|log|html?|css|sql|sh)$/i.test(
      name,
    ),
  )
  if (!options.length) return null
  const labels = fileLabels(options.map((o) => o.name))
  const previous = selectedOriginals(draft, choice, service)
  const picked = previous ? draft.originals!.items : []
  const count = (previous?.uploads.length || 0) + (previous?.references.length || 0)
  function toggle(file: File | Citation, enabled: boolean) {
    const items = enabled ? [...picked, file] : picked.filter((f) => f !== file)
    update({
      originals: items.length
        ? { service: choice.service, model: choice.model, endpoint: service!.endpoint, items }
        : undefined,
    })
  }
  return (
    <details className="goal-money original-choice">
      <summary>{count ? '服务解析 · ' + count + ' 份原件' : '整份文件解析（可选）'}</summary>
      <p className="hint">
        默认由助手按需读取。勾选后，发送本条时将整份原件交给 {service.name}{' '}
        解析，可能另行计费。即使只引用一页也会传整份。
      </p>
      <p className="hint">本轮结束会请求删除服务端副本。上传时也会设定过期时间。本地原件保留。</p>
      {options.map(({ file }, i) => (
        <label key={i} className="check">
          <input
            type="checkbox"
            checked={picked.includes(file)}
            disabled={count >= 20 && !picked.includes(file)}
            onChange={(e) => toggle(file, e.target.checked)}
          />
          <span>{labels[i]}</span>
        </label>
      ))}
    </details>
  )
}
