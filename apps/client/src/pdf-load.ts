import './pdf-runtime'
import 'core-js/modules/es.array.find-last.js'
import 'core-js/modules/web.structured-clone.js'
import {
  getDocument,
  GlobalWorkerOptions,
  PDFDataRangeTransport,
  type PDFDocumentProxy,
} from 'pdfjs-dist/legacy/build/pdf.mjs'
import worker from './pdf-worker.ts?worker&url'

export { TextLayer } from 'pdfjs-dist/legacy/build/pdf.mjs'

GlobalWorkerOptions.workerSrc = worker
const base = location.origin + '/pdf/'

type Source =
  | Uint8Array
  | { size: number; read: (start: number, end: number, signal: AbortSignal) => Promise<Uint8Array> }

export function openBook(data: Source, interrupted?: () => void) {
  const stop = new AbortController()
  const range =
    data instanceof Uint8Array ? undefined : new PDFDataRangeTransport(data.size, null, true)
  const task = getDocument({
    ...(range
      ? {
          range,
          disableStream: true,
          disableAutoFetch: true,
          // Large streams spanning many chunks otherwise take one full
          // network round trip per missing segment on mobile.
          rangeChunkSize: range.length >= 16 * 1024 * 1024 ? 2 * 1024 * 1024 : 1024 * 1024,
        }
      : { data: data as Uint8Array }),
    cMapUrl: base + 'cmaps/',
    cMapPacked: true,
    standardFontDataUrl: base + 'standard_fonts/',
    wasmUrl: base + 'wasm/',
    useWasm: false,
    useWorkerFetch: true,
    enableXfa: false,
    maxImageSize: 24_000_000,
    canvasMaxAreaInBytes: 40_000_000,
    stopAtErrors: false,
    verbosity: 0,
  })
  if (range && !(data instanceof Uint8Array)) {
    range.abort = () => stop.abort()
    range.requestDataRange = (start, end) => {
      void data
        .read(start, end, stop.signal)
        .then((bytes) => {
          if (stop.signal.aborted) return
          if (bytes.length !== end - start) throw new Error('资料读取中断')
          range.onDataRange(start, bytes)
        })
        .catch(() => {
          if (!stop.signal.aborted) {
            interrupted?.()
            stop.abort()
            void task.destroy().catch(() => {})
          }
        })
    }
  }
  task.onPassword = () => {
    void task.destroy()
  }
  return task
}

export async function indexPages(book: PDFDocumentProxy) {
  const pages: string[] = []
  let remaining = 398000
  for (let number = 1; number <= Math.min(book.numPages, 240) && remaining > 0; number++) {
    const page = await book.getPage(number)
    const text = await page.getTextContent()
    let value = ''
    for (const item of text.items) {
      if ('str' in item) value += item.str + (item.hasEOL ? '\n' : '')
      if (value.length >= remaining) break
    }
    const clipped = value.slice(0, remaining).replace(/[\0\f]/g, ' ')
    pages.push(clipped)
    remaining -= clipped.length
    page.cleanup()
  }
  return pages
}

export async function extract(data: Source) {
  const task = openBook(data)
  let timer: ReturnType<typeof setTimeout> | undefined
  try {
    return await Promise.race([
      task.promise.then(indexPages),
      new Promise<string[]>((resolve) => {
        timer = setTimeout(() => resolve([]), 15000)
      }),
    ])
  } finally {
    clearTimeout(timer)
    await task.destroy().catch(() => {})
  }
}
