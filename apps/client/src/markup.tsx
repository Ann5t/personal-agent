import { memo } from 'react'
import Markdown from 'react-markdown'
import gfm from 'remark-gfm'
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

export const Markup = memo(function Markup({ text, message }: { text: string; message?: string }) {
  return (
    <div className="markup">
      <Markdown
        remarkPlugins={[gfm]}
        skipHtml
        components={{
          pre: ({ node, children }) => {
            const code = node?.children[0]
            const language = code?.type === 'element' ? String(code.properties.className) : ''
            const first = code?.type === 'element' ? code.children[0] : null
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
