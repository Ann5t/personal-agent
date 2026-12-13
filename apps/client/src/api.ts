import type { Attachment, Upload, Content } from './schema'

export type IncomingShare = { id: string; text: string; count: number }

declare global {
  interface Window {
    ipc?: { postMessage: (value: string) => void }
    receiveShare?: (entry: IncomingShare) => void
    receiveInbox?: (entry: string) => void
    installationStatus?: (status: string) => void
    notificationStatus?: (enabled: boolean) => void
    PersonalAgent?: {
      finishShare?: (id: string) => void
      scanning?: (open: boolean) => void
      watch: (allow: boolean) => void
      watching: () => boolean
      saveBackup: (id: string, name: string) => void
      androidUpdate?: (id: string, version: string, digest: string, size: number) => void
      save: (file: string, version: number, name: string, mime: string) => void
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
    r = await fetch(path, {
      method: 'POST',
      headers: { authorization, 'x-workspace': id, 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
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
  const r = await fetch('/api/changes?after=' + after, {
    headers: { authorization, 'x-workspace': await workspace() },
    signal,
    cache: 'no-store',
  })
  if (!r.ok) return failure(r)
  return (await r.json()).revision
}

export function checkFiles(attachments: Attachment[]) {
  if (attachments.length > 12) throw new Error('一次最多选择 12 份文件。')
  if (attachments.some((a) => a.file.size > 16 * 1024 * 1024))
    throw new Error('单份文件不能超过 16 MB。')
  if (attachments.reduce((n, a) => n + a.file.size, 0) > 24 * 1024 * 1024)
    throw new Error('附件合计不能超过 24 MB，请分批添加。')
}
// Read the selected contents while Android's temporary URI grant is still valid.
const snapshots = new WeakMap<File, Promise<string>>()
function content(file: File) {
  let result = snapshots.get(file)
  if (!result) {
    result = new Promise<string>((resolve, reject) => {
      const reader = new FileReader()
      reader.onload = () => resolve(String(reader.result).split(',')[1] || '')
      reader.onerror = reader.onabort = () => {
        snapshots.delete(file)
        reject(new Error('无法读取 ' + file.name + '，请重新选择。'))
      }
      reader.readAsDataURL(file)
    })
    snapshots.set(file, result)
  }
  return result
}
const extracted = new WeakMap<File, Promise<string[]>>()
async function pdfIndex(file: File, encoded: string) {
  let task = extracted.get(file)
  if (!task) {
    task = import('./pdf-load').then((m) => m.extract(binary(encoded))).catch(() => [])
    extracted.set(file, task)
  }
  return task
}
export async function uploads(items: Attachment[], includeIndex = true): Promise<Upload[]> {
  checkFiles(items)
  const list: Upload[] = []
  let available = 400000
  for (const { file, shared } of items) {
    const data = await content(file)
    const value: Upload = { name: file.name, mime: file.type, shared, data }
    if (includeIndex && data.startsWith('JVBERi0') && available > 0) {
      value.pages = []
      for (const text of await pdfIndex(file, data)) {
        if (available <= 0) break
        const part = text.slice(0, available)
        value.pages.push(part)
        available -= part.length
      }
    }
    list.push(value)
  }
  return list
}
export function restoreAttachments(items: Upload[]): Attachment[] {
  return items.map(({ name, mime, data, shared }) => {
    const file = new File([binary(data)], name, { type: mime, lastModified: 0 })
    snapshots.set(file, Promise.resolve(data))
    return { file, shared }
  })
}

export function binary(data: string) {
  const raw = atob(data)
  const buf = new Uint8Array(raw.length)
  for (let i = 0; i < raw.length; i++) buf[i] = raw.charCodeAt(i)
  return buf
}

export async function download({ document: file }: Content) {
  if (window.PersonalAgent) {
    window.PersonalAgent.save(file.id, file.version, file.name, file.mime)
    return
  }
  const res = await api<Content>({
    op: 'content',
    id: file.id,
    version: file.version,
    download: true,
  })
  saveBlob(file.name, new Blob([binary(res.data || '')], { type: 'application/octet-stream' }))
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
  if (response.status === 413) throw new Error('备份文件不能超过 48 MB。')
  if (!response.ok) return failure(response)
  return response
}
export async function saveBackup(password: string, signal: AbortSignal) {
  const r = await transfer('export', new Blob([password]), signal)
  const { id } = (await r.json()) as { id: string }
  const now = new Date()
  const pad = (n: number) => String(n).padStart(2, '0')
  const date = [now.getFullYear(), now.getMonth() + 1, now.getDate()].map(pad).join('')
  const time = [now.getHours(), now.getMinutes(), now.getSeconds()].map(pad).join('')
  const name = '个人助手-' + date + '-' + time + '.pabackup'
  if (signal.aborted) {
    discardBackup(id)
    return
  }
  if (window.PersonalAgent) {
    window.PersonalAgent.saveBackup(id, name)
    return
  }
  const data = await (await transfer(id + '/file', undefined, signal)).blob()
  if (!signal.aborted) saveBlob(name, data)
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
