import { memo } from 'react'
import Markdown from 'react-markdown'
import gfm from 'remark-gfm'
import type { Citation } from './schema'
import { PreviewButton } from './preview'
import { CodeAction } from './runs'

export function isWeb(url?: string): url is string {
  if (!url || !/^https?:\/\//i.test(url)) return false
  try {
    const parsed = new URL(url)
    return !!parsed.hostname && !parsed.username && !parsed.password
  } catch {
    return false
  }
}

function annotations(text: string, links: Citation[]) {
  const refs = links.filter((c) => c.anchors?.length && isWeb(c.url))
  if (!refs.length) return []
  const points = new Set(refs.flatMap((c) => c.anchors!))
  const offsets = new Map<number, number>()
  let i = 0,
    pos = 0
  for (const ch of text) {
    pos += ch.length
    if (points.has(++i)) offsets.set(i, pos)
    if (offsets.size === points.size) break
  }
  return refs.map((c) => ({ ...c, ends: c.anchors!.map((n) => offsets.get(n) || 0) }))
}

export const Markup = memo(function Markup({
  text,
  message,
  links = [],
}: {
  text: string
  message?: string
  links?: Citation[]
}) {
  const notes = annotations(text, links)
  return (
    <div className="markup">
      <Markdown
        remarkPlugins={[gfm]}
        skipHtml
        components={{
          p: ({ node, children }) => {
            const { start, end } = node?.position || {}
            const from = start?.offset ?? 0,
              to = end?.offset ?? text.length
            return (
              <p>
                {children}
                {notes
                  .filter((c) => c.ends.some((at) => at > from && at <= to))
                  .map((c) => (
                    <a
                      className="inline-source"
                      key={c.url}
                      aria-label={'原文 ' + c.title}
                      href={c.url}
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      {new URL(c.url).hostname.replace(/^www\./, '')}
                    </a>
                  ))}
              </p>
            )
          },
          pre: ({ node, children }) => {
            const code = node?.children[0]
            const language = code?.type === 'element' ? String(code.properties.className) : ''
            const first = code?.type === 'element' ? code.children[0] : null
            if (message && /^language-html?$/i.test(language) && first?.type === 'text') {
              return (
                <div className="python-block">
                  <PreviewButton
                    source={{ type: 'answer', message, html: first.value.replace(/\n$/, '') }}
                  />
                  <pre>{children}</pre>
                </div>
              )
            }
            return message &&
              /^language-(py|python|python3)$/i.test(language) &&
              first?.type === 'text' ? (
              <div className="python-block">
                <CodeAction message={message} code={first.value.replace(/\n$/, '')} />
                <pre>{children}</pre>
              </div>
            ) : (
              <pre>{children}</pre>
            )
          },
          a: ({ href, children }) =>
            isWeb(href) ? (
              <a href={href} target="_blank" rel="noopener noreferrer">
                {children}
              </a>
            ) : (
              <span>{children}</span>
            ),
          img: ({ src, alt }) =>
            isWeb(src) ? (
              <a href={src} target="_blank" rel="noopener noreferrer">
                {alt || '查看原图'}
              </a>
            ) : null,
          table: ({ children }) => (
            <div className="table-scroll">
              <table>{children}</table>
            </div>
          ),
          input: ({ checked }) => <span>{checked ? '☑' : '☐'}</span>,
        }}
      >
        {text}
      </Markdown>
    </div>
  )
})
