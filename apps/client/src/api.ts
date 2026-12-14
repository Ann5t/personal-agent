import type { Attachment, Upload, Content, Space } from './schema'

export type IncomingShare = { id: string; text: string; count: number }

declare global {
  interface Window {
    speechResult?: (result: [string, string, string]) => void
    ipc?: { postMessage: (value: string) => void }
    receiveShare?: (entry: IncomingShare) => void
    receiveInbox?: (entry: string) => void
    installationStatus?: (status: string) => void
    notificationStatus?: (enabled: boolean) => void
    PersonalAgent?: {
      hasRecognition?: () => boolean
      hasReader?: () => boolean
      dictate?: (id: string) => void
      readAloud?: (id: string, text: string, language: 'zh' | 'en') => void
      stopReading?: () => void
      finishShare?: (id: string) => void
      scanning?: (open: boolean) => void
      watch: (allow: boolean) => void
      watching: () => boolean
      saveTranscript: (id: string, format: ExportFormat, name: string, owner: string) => void
      saveBackup: (id: string, name: string) => void
      androidUpdate?: (id: string, version: string, digest: string, size: number) => void
      save: (file: string, version: number, name: string, mime: string, owner: string) => void
      exit: () => void
      ready: () => void
      renderFailed?: () => void
    }
    agentBack?: () => boolean
    savedFile?: (message: string) => void
  }
}
const boot = location.hash.slice(1)
if (boot) {
  sessionStorage.setItem('local-session', boot)
  history.replaceState(null, '', location.pathname)
}
const authorization = 'Bearer ' + (boot || sessionStorage.getItem('local-session') || '')
export class ConnectionError extends Error {}
export class ExpiredError extends Error {}
export class AccessLost extends Error {}
export class PairingRevoked extends AccessLost {}
type Command = { op: string; [key: string]: unknown }
let owner: Promise<string> | undefined
let registered = false
let pairing: string | null = null
// A successful join changes the server-side workspace just before the poll
// response reaches the WebView. An older long poll can finish first.
let joining = 0
export const joiningWorkspace = () => joining > 0
export function beginJoinPoll() {
  joining++
  return () => {
    joining--
  }
}
export const localConnection = () => ({ registered, pairing })
function workspace() {
  owner ??= deviceApi<{ active?: { id: string }; local?: boolean; pairing: string | null }>({
    op: 'current',
  })
    .then((s) => {
      registered = !!s.local
      pairing = s.pairing
      return s.active?.id || ''
    })
    .catch((e) => {
      owner = undefined
      throw e
    })
  return owner
}
export async function deviceApi<T>(body: Command, signal?: AbortSignal): Promise<T> {
  return request<T>('/api/devices', body, '', signal)
}
async function failure(r: Response): Promise<never> {
  if (r.status === 401) throw new ExpiredError('会话已结束，请从应用重新打开。')
  const data = await r.json().catch(() => null)
  const reason = data?.error || '这次操作没有完成，请重试。'
  if (r.status === 403 && data?.revoked === true) throw new PairingRevoked(reason)
  if (r.status === 403 || r.status === 409) throw new AccessLost(reason)
  throw new Error(reason)
}
export const describe = (error: unknown) =>
  error instanceof Error ? error.message : '未能完成操作，请重试。'
export async function api<T = void>(body: Command, signal?: AbortSignal): Promise<T> {
  return request<T>('/api', body, await workspace(), signal)
}
async function request<T>(
  path: string,
  body: Command,
  id: string,
  signal?: AbortSignal,
): Promise<T> {
  let r: Response
  try {
    const encoded = JSON.stringify(body)
    // The final small save must outlive pagehide / WebView navigation.
    // Do not apply keepalive to file traffic: browsers bound its byte quota.
    const saving =
      body.op === 'save_draft' &&
      encoded.length <= 60000 &&
      new TextEncoder().encode(encoded).length <= 60000
    r = await fetch(path, {
      method: 'POST',
      headers: { authorization, 'x-workspace': id, 'Content-Type': 'application/json' },
      body: encoded,
      keepalive: saving && document.visibilityState === 'hidden',
      cache: 'no-store',
      signal,
    })
  } catch (e) {
    if (signal?.aborted) throw e
    throw new ConnectionError('暂时连不上本机服务，操作还未确认。')
  }
  if (!r.ok) return failure(r)
  return (await r.json()) as T
}

export async function changed(after: number, signal: AbortSignal): Promise<number> {
  const id = await workspace()
  const r = await fetch('/api/changes?after=' + after, {
    headers: { authorization, 'x-workspace': id },
    signal,
    cache: 'no-store',
  }).catch((error) => {
    if (signal.aborted) throw error
    throw new ConnectionError('连接已中断，正在重新同步。')
  })
  if (!r.ok) return failure(r)
  return (await r.json()).revision
}

export function checkFiles(attachments: Attachment[]) {
  if (attachments.length > 12)
    throw new Error('一条消息最多带 12 份附件。更多文件可以一次选中，上传到项目资料。')
}

const partSize = 1024 * 1024
type Progress = (message: string) => void
type Staged = NonNullable<Upload['staged']>
type Stages = WeakMap<File, Promise<Staged>>
const drafts: Stages = new WeakMap()
const restored = new WeakSet<File>()

export function previewDraft(file: File): Blob | Promise<Blob> {
  const data = drafts.get(file)
  if (!data || !restored.has(file)) return file
  return data.then(async ({ size, id }) => {
    const parts: BlobPart[] = []
    for (let offset = 0; offset < size; offset += partSize) {
      parts.push(binary(await readPart(true, id, offset)))
    }
    const blob = new Blob(parts, { type: file.type })
    if (blob.size !== size) throw new Error('图片读取不完整。')
    return blob
  })
}
const transfers: Stages = new WeakMap()
const snapshots = new WeakMap<File, Promise<string>>()

function readSlice(file: File, from: number, until: number) {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => resolve(String(reader.result).split(',')[1] || '')
    reader.onerror = reader.onabort = () =>
      reject(new Error('无法读取 ' + file.name + '，请重新选择。'))
    reader.readAsDataURL(file.slice(from, until))
  })
}
function content(file: File) {
  let task = snapshots.get(file)
  if (!task) {
    task = readSlice(file, 0, file.size).catch((e) => {
      snapshots.delete(file)
      throw e
    })
    snapshots.set(file, task)
  }
  return task
}

export function stage<T>(
  local: boolean,
  input: { action: string; [key: string]: unknown },
  signal?: AbortSignal,
) {
  return api<T>({ op: 'stage', local, input }, signal)
}
function readPart(local: boolean, id: string, offset: number) {
  return stage<string>(local, { action: 'read', id, offset })
}

// A File is an immutable snapshot, unlike a name/size pair which can refer
// to different files. The server accepts identical chunks after a lost reply.
type Cursor = { id: string; part: number; offset: number; touched: number }
const cursors = new WeakMap<File, Cursor>()
function checkTransfer(signal?: AbortSignal) {
  if (signal?.aborted) throw new Error('已暂停上传。')
}
export function releaseTransfer(file: File) {
  const cursor = cursors.get(file)
  const sealed = transfers.get(file)
  cursors.delete(file)
  transfers.delete(file)
  if (cursor) void stage(false, { action: 'discard', id: cursor.id }).catch(() => {})
  else if (sealed)
    void sealed.then(({ id }) => stage(false, { action: 'discard', id })).catch(() => {})
}
export class FileChanged extends Error {}
export type UploadTicket = { space: string; id: string; position: number }

// A File reselected after a restart may have the same name, date and size as
// the old one. Match every confirmed part before skipping any network writes.
async function verifyPrefix(
  file: File,
  id: string,
  end: number,
  progress?: Progress,
  signal?: AbortSignal,
) {
  if (!crypto.subtle) return 0 // identical re-sends are verified by the receiver
  let page: string[] = []
  for (let at = 0; at < end; at += partSize) {
    checkTransfer(signal)
    if (!page.length)
      page = await stage<string[]>(false, { action: 'proof', id, offset: at }, signal)
    const data = await new Response(file.slice(at, Math.min(end, at + partSize))).arrayBuffer()
    const actual = Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', data)), (byte) =>
      byte.toString(16).padStart(2, '0'),
    ).join('')
    if (page.shift() !== actual)
      throw new FileChanged('这份文件的内容与上次不同。请重新选择原件，或取消剩余后重新上传。')
    progress?.(
      '核对 ' + file.name + ' · ' + Math.floor(Math.min(1, (at + partSize) / end) * 100) + '%',
    )
  }
  return end
}

export async function savedUpload(
  name: string,
  mime: string,
  id: string,
  signal: AbortSignal,
  progress: Progress,
) {
  const staged = await stage<Staged>(false, { action: 'finish', id }, signal)
  const file = new File([], name, { type: mime })
  const item: Upload = { name, mime, shared: true, data: '', staged }
  const pages = await pdfIndex(file, item, progress)
  if (pages.length) item.pages = pages
  return item
}
// Android may release access to a selected file immediately after this operation.
// Copy each large draft onto this device once, then relay it only on Send.
async function transferFile(
  file: File,
  local: boolean,
  progress?: Progress,
  signal?: AbortSignal,
  ticket?: UploadTicket,
) {
  const cached = local ? undefined : await drafts.get(file)
  if (cached && !(await workspace())) return cached
  let cursor = signal && cursors.get(file)
  if (ticket || !cursor || Date.now() - cursor.touched >= 23 * 60 * 60 * 1000) {
    checkTransfer(signal)
    const start = await stage<{ id: string; part: number; received?: number }>(local, {
      action: 'start',
      size: file.size,
      ticket,
    })
    const previous = cursor?.id === start.id ? cursor.offset : undefined
    const received = start.received ?? 0
    if (
      received > file.size ||
      received < 0 ||
      (received !== file.size && received % partSize !== 0)
    )
      throw new Error('传输进度有变化，请重新核对。')
    const offset =
      previous === undefined
        ? await verifyPrefix(file, start.id, received, progress, signal)
        : Math.min(previous, received)
    cursor = { id: start.id, part: start.part, offset, touched: Date.now() }
    if (signal) cursors.set(file, cursor)
  }
  const { id, part } = cursor
  try {
    if (part !== partSize) throw new Error('设备间的传输配置不同，请检查版本。')
    for (let offset = cursor.offset; offset < file.size; offset += part) {
      checkTransfer(signal)
      const end = Math.min(offset + part, file.size)
      const data = cached
        ? await readPart(true, cached.id, offset)
        : await readSlice(file, offset, end)
      const append = () => stage<number>(local, { action: 'append', id, offset, data }, signal)
      const next = await append().catch((e) => {
        if (e instanceof ConnectionError) return append()
        throw e
      })
      if (next !== end) throw new Error('传输未完成，请重试。')
      cursor.offset = end
      cursor.touched = Date.now()
      progress?.(file.name + ' · ' + Math.floor((end / file.size) * 100) + '%')
    }
    checkTransfer(signal)
    const completed = await stage<Staged>(local, { action: 'finish', id }, signal)
    if (signal && !ticket) cursors.delete(file)
    return completed
  } catch (e) {
    // Keep a resumable cursor only while a project queue owns the File.
    if (signal && ticket) throw e
    if (signal) cursors.delete(file)
    void stage(local, { action: 'discard', id }).catch(() => {})
    throw e
  }
}

function stageFile(
  file: File,
  local: boolean,
  progress?: Progress,
  signal?: AbortSignal,
  ticket?: UploadTicket,
) {
  const map = local ? drafts : transfers
  let task = map.get(file)
  if (!task || ticket) {
    task = transferFile(file, local, progress, signal, ticket).catch((e) => {
      map.delete(file)
      throw e
    })
    map.set(file, task)
  }
  return task
}
const extracted = new WeakMap<File, Promise<string[]>>()
async function pdfIndex(file: File, entry: Upload, progress?: Progress) {
  let task = extracted.get(file)
  if (!task) {
    task = (async () => {
      if (!entry.staged) {
        if (!entry.data.startsWith('JVBERi0')) return []
        return (await import('./pdf-load')).extract(binary(entry.data))
      }
      const { id, size } = entry.staged
      // Index ranges of the immutable file, not the potentially expired picker URI.
      const localId = await drafts.get(file)
      const source = localId?.id ?? id
      const read = async (offset: number) => binary(await readPart(!!localId, source, offset))
      const first = await read(0)
      if (String.fromCharCode(...first.subarray(0, 5)) !== '%PDF-') return []
      progress?.('正在读取 ' + file.name)
      return (await import('./pdf-load')).extract({
        size,
        read: async (start, end) => {
          const out = new Uint8Array(end - start)
          for (let offset = start - (start % partSize); offset < end; offset += partSize) {
            const data = offset ? await read(offset) : first
            out.set(
              data.subarray(Math.max(0, start - offset), Math.min(data.length, end - offset)),
              Math.max(0, offset - start),
            )
          }
          return out
        },
      })
    })().catch(() => [])
    extracted.set(file, task)
  }
  return task
}
export async function uploads(
  items: Attachment[],
  includeIndex = true,
  progress?: Progress,
  signal?: AbortSignal,
  ticket?: UploadTicket,
): Promise<Upload[]> {
  checkFiles(items)
  const list: Upload[] = []
  let available = 400000
  for (const { file, shared } of items) {
    checkTransfer(signal)
    const value: Upload = { name: file.name, mime: file.type, shared, data: '' }
    if (file.size > partSize) {
      value.staged = await stageFile(file, !includeIndex, progress, signal, ticket)
    } else {
      value.data = await content(file)
    }
    checkTransfer(signal)
    if (includeIndex && available > 0) {
      for (const text of await pdfIndex(file, value, progress)) {
        if (available <= 0) break
        const part = text.slice(0, available)
        value.pages ??= []
        value.pages.push(part)
        available -= part.length
      }
    }
    list.push(value)
  }
  return list
}
export function restoreAttachments(items: Upload[]): Attachment[] {
  return items.map(({ name, mime, data, shared, staged }) => {
    const file = new File(staged ? [] : [binary(data)], name, { type: mime, lastModified: 0 })
    if (staged) {
      // A persisted draft is a read-only handle. Reopening must not load it into JS memory.
      Object.defineProperty(file, 'size', { value: staged.size })
      drafts.set(file, Promise.resolve(staged))
      restored.add(file)
    } else snapshots.set(file, Promise.resolve(data))
    return { file, shared }
  })
}

export function binary(data: string) {
  const raw = atob(data)
  const buf = new Uint8Array(raw.length)
  for (let i = 0; i < raw.length; i++) buf[i] = raw.charCodeAt(i)
  return buf
}

type FileVersion = Pick<Content['document'], 'id' | 'version'>
export async function playable(file: FileVersion) {
  const headers = { authorization, 'x-workspace': await workspace() }
  const ticket = await fetch('/api/play/' + encodeURIComponent(file.id) + '/' + file.version, {
    method: 'POST',
    headers,
    cache: 'no-store',
    redirect: 'error',
  })
  if (!ticket.ok) throw new Error('无法读取媒体文件。')
  const key = encodeURIComponent((await ticket.json()) as string)
  return {
    src: '/play/' + key,
    release: () =>
      void fetch('/api/play/' + key, {
        headers,
        method: 'DELETE',
        keepalive: true,
        redirect: 'error',
      }).catch(() => {}),
  }
}
export async function original(file: FileVersion, range?: [number, number], signal?: AbortSignal) {
  const headers: Record<string, string> = { authorization, 'x-workspace': await workspace() }
  if (range) headers.Range = 'bytes=' + range[0] + '-' + (range[1] - 1)
  const r = await fetch('/api/download/' + encodeURIComponent(file.id) + '/' + file.version, {
    headers,
    cache: 'no-store',
    signal,
  })
  if (
    !r.ok ||
    (range &&
      (r.status !== 206 ||
        !r.headers
          .get('Content-Range')
          ?.startsWith('bytes ' + range[0] + '-' + (range[1] - 1) + '/')))
  ) {
    await r.body?.cancel().catch(() => {})
    throw new Error('未能读取原件，请检查设备连接后重试。')
  }
  return r
}
export async function download({ document: file }: Content) {
  if (window.PersonalAgent) {
    window.PersonalAgent.save(file.id, file.version, file.name, file.mime, await workspace())
    return
  }
  const target = await destination(file.name)
  if (target !== null) await writeResponse(target, file.name, await original(file))
}

type Destination = { createWritable: () => Promise<WritableStream<Uint8Array>> }
async function destination(name: string) {
  const scope = window as Window & {
    showSaveFilePicker?: (v: { suggestedName: string }) => Promise<Destination>
  }
  if (!window.ipc || !scope.showSaveFilePicker) return undefined
  try {
    return await scope.showSaveFilePicker({ suggestedName: name })
  } catch (error) {
    if (error instanceof DOMException && error.name === 'AbortError') return null
    // A restricted desktop WebView can support ordinary downloads only.
    if (error instanceof DOMException && error.name === 'SecurityError') return undefined
    throw new Error('未能打开保存位置，请稍后重试。')
  }
}
async function writeResponse(
  target: Destination | undefined,
  name: string,
  response: Response,
  signal?: AbortSignal,
) {
  if (target && response.body) {
    try {
      await response.body.pipeTo(await target.createWritable(), { signal })
    } catch {
      throw new Error('未能保存完整文件，请检查设备连接和剩余空间后重试。')
    }
  } else {
    const data = await response.blob()
    if (!signal?.aborted) saveBlob(name, data)
  }
}
export type ExportFormat = 'md' | 'zip' | 'materials'
export async function exportConversation(space: Space, format: ExportFormat, signal: AbortSignal) {
  const base = Array.from(space.title.replace(/[\\/:*?"<>|\p{Cc}]/gu, '_').trim())
    .slice(0, 62)
    .join('')
  const name = (base || '对话') + (format === 'materials' ? '-资料.zip' : '.' + format)
  const bound = workspace()
  if (window.PersonalAgent) {
    window.PersonalAgent.saveTranscript(space.id, format, name, await bound)
    return true
  }
  const target = await destination(name)
  if (target === null || signal.aborted) return false
  const response = await fetch('/api/export/' + encodeURIComponent(space.id) + '/' + format, {
    headers: { authorization, 'x-workspace': await bound },
    signal,
    cache: 'no-store',
    redirect: 'error',
  })
  if (!response.ok)
    throw new Error(
      response.status === 429
        ? '已有导出正在进行，请稍后重试。'
        : format === 'materials'
          ? '没有可导出的资料，或导出期间资料有变动。请重新打开项目资料。'
          : '未能完整导出，请确认对话和原件仍可访问。',
    )
  await writeResponse(target, name, response, signal)
  return !signal.aborted
}

function saveBlob(name: string, blob: Blob) {
  const link = document.createElement('a')
  link.href = URL.createObjectURL(blob)
  link.download = name
  document.body.append(link)
  link.click()
  link.remove()
  setTimeout(() => URL.revokeObjectURL(link.href), 60000)
}

export type BackupSummary = {
  created: number
  projects: number
  chats: number
  messages: number
  files: number
  versions: number
  notices: number
  skills: number
  runs: number
}
export type CheckedBackup = { id: string; summary: BackupSummary }

async function transfer(path: string, body?: Blob, signal?: AbortSignal) {
  const owner = await workspace()
  if (owner && path !== 'export' && !path.endsWith('/file') && !path.endsWith('/discard'))
    throw new Error('请在保存这些内容的设备上操作。')
  const response = await fetch('/api/backup/' + path, {
    method: path.endsWith('/file') ? 'GET' : 'POST',
    headers: { authorization, 'x-workspace': owner },
    body,
    signal,
    cache: 'no-store',
    redirect: 'error',
  }).catch(() => {
    throw new ConnectionError('暂时连不上本机。请重新打开设置检查结果。')
  })
  if (!response.ok) return failure(response)
  return response
}
export async function saveBackup(password: string, signal: AbortSignal) {
  const now = new Date()
  const pad = (n: number) => String(n).padStart(2, '0')
  const date = [now.getFullYear(), now.getMonth() + 1, now.getDate()].map(pad).join('')
  const time = [now.getHours(), now.getMinutes(), now.getSeconds()].map(pad).join('')
  const name = '个人助手-' + date + '-' + time + '.pabackup'
  const target = window.PersonalAgent ? undefined : await destination(name)
  if (target === null || signal.aborted) return false
  const r = await transfer('export', new Blob([password]), signal)
  const { id } = (await r.json()) as { id: string }
  if (signal.aborted) {
    discardBackup(id)
    return false
  }
  if (window.PersonalAgent) {
    window.PersonalAgent.saveBackup(id, name)
    return true
  }
  await writeResponse(target, name, await transfer(id + '/file', undefined, signal), signal)
  return !signal.aborted
}

export async function checkBackup(
  password: string,
  file: File,
  signal: AbortSignal,
): Promise<CheckedBackup> {
  const bytes = new TextEncoder().encode(password)
  const length = new Uint8Array(2)
  new DataView(length.buffer).setUint16(0, bytes.length, true)
  const body = new Blob([length, bytes, file], { type: 'application/octet-stream' })
  bytes.fill(0)
  return (await transfer('inspect', body, signal)).json()
}
export function discardBackup(id: string) {
  void transfer(id + '/discard').catch(() => {})
}
export async function restoreBackup(id: string): Promise<BackupSummary> {
  return (await transfer(id + '/restore')).json()
}
