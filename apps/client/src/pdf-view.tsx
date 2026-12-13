import { lazy, Suspense, type ComponentProps } from 'react'
import { Busy } from './primitives'

// A missing reader chunk must not unmount the chat or the original-file actions.
const Reader = lazy(() => import('./pdf').catch(() => ({ default: Unavailable })))

function Unavailable({ standalone }: ComponentProps<typeof import('./pdf').default>) {
  return (
    <p className="hint" role="status">
      {standalone ? '阅读器未加载，请打开网站原件。' : '阅读器未加载，仍可下载原件。'}
    </p>
  )
}

export function Pdf(props: ComponentProps<typeof Reader>) {
  return (
    <Suspense fallback={<Busy />}>
      <Reader {...props} />
    </Suspense>
  )
}
