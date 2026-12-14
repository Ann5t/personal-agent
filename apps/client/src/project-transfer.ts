import { newRequest, type Doc } from './schema'
import {
  api,
  FileChanged,
  describe,
  stage,
  releaseTransfer,
  savedUpload,
  uploads,
  type UploadTicket,
} from './api'
import { sha256File } from './sha256'

type Source = { name: string; size: number; mime: string; sha256: string }
type Progress = { id: string; size: number; received: number; complete: boolean }
type Status = {
  id: string
  position: number
  skipped: number
  files: Source[]
  progress?: Progress | null
}
type Entry = Source & { file?: File; progress?: Progress | null; verified?: boolean }

export type ImportJob = {
  space: string
  total: number
  files: Entry[]
  ticket?: UploadTicket
  confirmed: boolean
  saving: boolean
  individual: boolean
  canSkip: boolean
  controller?: AbortController
  progress: string
  error: string
}

export function selection(space: string, files: File[]): ImportJob {
  const queue = files.length > 1 || files[0].size > 1024 * 1024
  return {
    space,
    total: files.length,
    files: files.map((file) => ({
      name: file.name,
      size: file.size,
      mime: file.type,
      sha256: '',
      file,
      verified: false,
    })),
    ticket: queue ? { id: newRequest(), space, position: 0 } : undefined,
    confirmed: false,
    saving: false,
    individual: false,
    canSkip: false,
    progress: '',
    error: '',
  }
}

export async function recover(space: string): Promise<ImportJob | undefined> {
  const pending = await stage<Status | null>(false, { action: 'pending_import', space })
  if (!pending?.files.length) return
  const { id, position, files, progress, skipped } = pending
  const entries: Entry[] = files
  entries[0].progress = progress
  return {
    space,
    ticket: { id, space, position },
    total: position - skipped + files.length,
    files: entries,
    individual: false,
    confirmed: true,
    saving: false,
    canSkip: files.length > 1,
    progress: '',
    error: '',
  }
}

export function missing(e: Entry) {
  return !e.file && e.progress?.received !== e.size
}

// A name and size select a candidate, never authorize joining its bytes.
// The transfer path compares each previously received part before resuming.
export function reselect(job: ImportJob, files: File[]) {
  const pool = [...files]
  for (const item of job.files) {
    if (!missing(item)) continue
    const i = pool.findIndex((f) => f.name === item.name && f.size === item.size)
    if (i >= 0) {
      item.file = pool.splice(i, 1)[0]
      item.verified = false
    }
  }
  job.error = missing(job.files[0])
    ? '请选回「' + job.files[0].name + '」，文件名和大小要与上次相同。'
    : ''
}

function group(job: ImportJob) {
  const small: Entry[] = []
  for (const item of job.files) {
    if (job.individual || !item.file || item.size > 1024 * 1024 || small.length === 12) break
    small.push(item)
  }
  return small.length ? small : job.files.slice(0, 1)
}

function advance(job: ImportJob, n: number) {
  job.files.splice(0, n)
  if (job.ticket) job.ticket.position += n
  job.canSkip = false
  job.individual = false
}

async function sync(job: ImportJob) {
  if (!job.ticket || !job.confirmed) return 0
  const status = await stage<Status | null>(false, {
    action: 'pending_import',
    space: job.space,
    id: job.ticket.id,
  })
  if (!status || status.position < job.ticket.position)
    throw new Error('未找到这批上传的进度。已保存的文件仍在项目里，请取消剩余后重新选择。')
  const n = status.position - job.ticket.position
  if (n > 0) advance(job, n)
  if (job.files.length) {
    job.files[0].progress = status.progress
    job.total = status.position - status.skipped + status.files.length
  }
  return n
}

export async function drop(job: ImportJob, skip: boolean) {
  if (job.controller) return
  if (job.ticket) {
    const status = await stage<Status | null>(false, {
      action: 'pending_import',
      space: job.space,
      id: job.ticket.id,
    })
    if (!status || !status.files.length) return false
    if (status.position !== job.ticket.position)
      throw new Error('保存进度有变化，请先继续上传以核对。')
    await stage(false, { action: 'drop_import', ticket: job.ticket, skip })
  }
  for (const part of skip ? job.files.slice(0, 1) : job.files) {
    if (part.file) releaseTransfer(part.file)
  }
  if (skip) {
    advance(job, 1)
    job.total--
  }
  return skip
}

export function canPause(job: ImportJob) {
  return !job.controller?.signal.aborted && (!job.saving || group(job).length < job.files.length)
}

export async function transfer(job: ImportJob, emit: () => void) {
  if (job.controller) return ''
  const controller = new AbortController()
  job.controller = controller
  job.error = ''
  const { signal } = controller
  const update = (text: string) => {
    job.progress = text
    emit()
  }
  update('正在核对进度')
  let saved = job.files[0]?.name
  let batch: Entry[] = []
  try {
    // Record the whole original on first selection. A recovered queue already
    // carries this identity; every newly selected candidate must match it
    // before any part is verified, appended, sealed or saved.
    for (const item of job.files) {
      if (!item.file || item.sha256) continue
      update('正在核对原件 · ' + item.name)
      item.sha256 = await sha256File(
        item.file,
        (done, total) => update('正在核对原件 · ' + item.name + ' · ' + Math.floor((done / total) * 100) + '%'),
        signal,
      )
      item.verified = true
    }
    const verify = async (item: Entry) => {
      if (!item.file || !item.sha256 || item.verified) return
      update('正在核对原件 · ' + item.name)
      const actual = await sha256File(
        item.file,
        (done, total) => update('正在核对原件 · ' + item.name + ' · ' + Math.floor((done / total) * 100) + '%'),
        signal,
      )
      if (actual !== item.sha256)
        throw new FileChanged('这份文件的内容与上次不同。请重新选择原件，或取消剩余后重新上传。')
      item.verified = true
    }
    if (job.files[0]) await verify(job.files[0])
    if (job.ticket && !job.confirmed) {
      await stage(false, {
        action: 'begin_import',
        space: job.space,
        id: job.ticket.id,
        files: job.files.map(({ name, mime, size, sha256 }) => ({ name, mime, size, sha256 })),
      })
      job.confirmed = true
    } else if (job.ticket) {
      await sync(job)
    }
    while (job.files.length && !signal.aborted) {
      const first = job.files[0]
      if (missing(first)) {
        job.canSkip = job.files.length > 1
        break
      }
      batch = group(job)
      await verify(first)
      update(batch.length === 1 ? '正在上传 · ' + first.name : '正在上传')
      const files = first.file
        ? await uploads(
            batch.map(({ file }) => ({ file: file!, shared: true })),
            true,
            update,
            signal,
            job.ticket,
          )
        : [await savedUpload(first.name, first.mime, first.progress!.id, signal, update)]
      if (signal.aborted) break
      // Let a commit settle before reacting to a pause. A lost response
      // is checked against the device's own cursor before a retry.
      job.saving = true
      update('正在保存' + (batch.length === 1 ? ' · ' + first.name : ''))
      const docs = await api<Doc[]>({ op: 'upload', space: job.space, files, ticket: job.ticket })
      if (docs.length !== batch.length) throw new Error('未能确认这批资料的保存结果。')
      saved = docs[0].name
      job.saving = false
      advance(job, batch.length)
      // Publish completion only after the queue has been removed. Sending the
      // empty-but-present state would cancel a question waiting on this upload.
      if (job.files.length) emit()
    }
  } catch (e) {
    if (!signal.aborted) {
      const n = job.saving ? await sync(job).catch(() => 0) : 0
      if (!n) {
        if (e instanceof FileChanged && job.files[0]) job.files[0].file = undefined
        job.canSkip = batch.length === 1
        if (batch.length > 1) job.individual = true
        job.error = describe(e)
      }
    }
  } finally {
    job.controller = undefined
    job.saving = false
    job.progress = ''
  }
  return saved
}
