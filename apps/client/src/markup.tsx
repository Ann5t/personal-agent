import { lazy, memo, Suspense, type ComponentProps } from 'react'
export function isWeb(url?: string): url is string {
  if (!url || !/^https?:\/\//i.test(url)) return false
  try {
    const parsed = new URL(url)
    return !!parsed.hostname && !parsed.username && !parsed.password
  } catch {
    return false
  }
}

type Props = ComponentProps<typeof import('./rich-answer').default>
function Plain({ text }: Props) {
  return (
    <div className="markup">
      <span className="literal">{text}</span>
    </div>
  )
}
const Rich = lazy(() => import('./rich-answer').catch(() => ({ default: Plain })))
// Keep the original text readable while the local formatter loads, even if
// its optional bundle is unavailable. No external renderer or HTML fallback.
export const Markup = memo(function Markup(props: Props) {
  return (
    <Suspense fallback={<Plain {...props} />}>
      <Rich {...props} />
    </Suspense>
  )
})
