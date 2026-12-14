import { isWeb } from './markup'
import { useState, useRef, useEffect } from 'react'
import { Copy, Check } from 'lucide-react'
import { Icon } from './primitives'
import { useSession } from './workspace'
import Markdown from 'react-markdown'
import gfm from 'remark-gfm'
import math from 'remark-math'
import { mathMarkdown, MathFormula } from './math'
import type { Citation } from './schema'
import { PreviewButton } from './preview'
import { CodeAction } from './runs'

function CopyCode({ text }: { text: string }) {
  const { notice } = useSession()
  const [copied, set] = useState(false)
  const reset = useRef<ReturnType<typeof setTimeout>>(undefined)
  useEffect(() => () => clearTimeout(reset.current), [])
  return (
    <Icon
      label={copied ? '已复制代码' : '复制代码'}
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(text)
          set(true)
          clearTimeout(reset.current)
          reset.current = setTimeout(() => set(false), 1800)
        } catch {
          notice('无法访问剪贴板，请长按代码选择复制。')
        }
      }}
    >
      {copied ? <Check /> : <Copy />}
    </Icon>
  )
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

export default function RichAnswer({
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
        remarkPlugins={[gfm, math]}
        skipHtml
        components={{
          code: ({ node, className, children }) => {
            if (!className?.split(' ').includes('math-inline'))
              return <code className={className}>{children}</code>
            const from = node?.position?.start.offset,
              to = node?.position?.end.offset
            const raw = text.slice(from, to)
            if (raw.startsWith('\\begin{')) return <MathFormula value={raw} display raw={raw} />
            // A pair of currency amounts such as “$5 到 $10” is prose.
            if (
              raw.startsWith('$') &&
              !raw.startsWith('$$') &&
              (/^\$\s|\s\$$/.test(raw) ||
                (/^\$\d/.test(raw) && to !== undefined && /\d/.test(text[to])))
            )
              return raw
            return (
              <MathFormula
                value={String(children).trim()}
                raw={raw}
                display={raw.startsWith('$$') || raw.startsWith('\\[')}
              />
            )
          },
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
            if (/^language-math(,math-display)?$/.test(language) && first?.type === 'text') {
              const raw = text.slice(node?.position?.start.offset, node?.position?.end.offset)
              if (raw.startsWith('$$') && !raw.trimEnd().endsWith('$$'))
                return <span className="literal">{raw}</span>
              return <MathFormula value={first.value.trim()} raw={raw} display />
            }
            if (first?.type !== 'text') return <pre>{children}</pre>
            const value = first.value.replace(/\n$/, '')
            const tag = language.replace(/^language-/, '').split(',')[0]
            const html = /^html?$/i.test(tag)
            const python = /^(py|python|python3)$/i.test(tag)
            return (
              <div className="python-block">
                <div className="code-action">
                  <span>{python ? 'Python' : html ? 'HTML' : tag}</span>
                  {message && html && (
                    <PreviewButton source={{ type: 'answer', message, html: value }} />
                  )}
                  {message && python && <CodeAction message={message} code={value} />}
                  <CopyCode text={value} />
                </div>
                <pre>{children}</pre>
              </div>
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
        {mathMarkdown(text)}
      </Markdown>
    </div>
  )
}
