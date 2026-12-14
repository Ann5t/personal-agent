import { useEffect, useSyncExternalStore, useState } from 'react'
import { describe } from './api'
import { useSession } from './workspace'
import { FileSelect } from './file-select'
import { Problem } from './primitives'
import {
  recover,
  selection,
  drop,
  canPause,
  reselect,
  transfer,
  missing,
  type ImportJob,
} from './project-transfer'

// View lifetime and upload lifetime differ. Closing the side sheet keeps
// the selection alive. On a restart, ask only for this device's own queue.
const pending = new Map<string, ImportJob>()
const loading = new Map<string, Promise<void>>()
const listeners = new Set<() => void>()
let revision = 0
function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}
const getRevision = () => revision
function emit() {
  revision++
  for (const notify of listeners) notify()
}

function reconcile(space: string) {
  if (pending.has(space) || loading.has(space)) return
  const task = recover(space)
    .then((job) => {
      if (job && !pending.has(space) && loading.get(space) === task) {
        pending.set(space, job)
        emit()
      }
    })
    .catch(() => {})
    .finally(() => {
      if (loading.get(space) === task) loading.delete(space)
    })
  loading.set(space, task)
}

export function usePendingUpload(space: string | undefined) {
  useSyncExternalStore(subscribe, getRevision)
  const { offline } = useSession()
  useEffect(() => {
    if (space && !offline) reconcile(space)
  }, [space, offline])
  return space ? pending.get(space) : undefined
}

export function useProjectUploads(space: string | undefined) {
  const job = usePendingUpload(space)
  const { refresh, notice } = useSession()
  const [dropping, setDropping] = useState(false)
  const run = async (q: ImportJob) => {
    if (q.controller) return
    const saved = await transfer(q, emit)
    if (!q.files.length) {
      pending.delete(q.space)
      notice(q.total === 1 ? '已保存 ' + saved : '已存到项目资料')
    }
    emit()
    void refresh().catch(() => {})
  }
  const cancel = async (q: ImportJob, skip: boolean) => {
    if (q.controller || dropping) return
    setDropping(true)
    try {
      const remaining = await drop(q, skip)
      if (!remaining) pending.delete(q.space)
      else void run(q)
    } catch (e) {
      q.error = describe(e)
    } finally {
      setDropping(false)
      emit()
    }
  }
  function start(files: File[]) {
    if (!space || !files.length || pending.has(space)) return
    loading.delete(space)
    const q = selection(space, files)
    pending.set(space, q)
    void run(q)
  }
  const first = job?.files[0]
  const choose = first && missing(first)
  const received = first?.progress?.received
  const status = job && first && (
    <div className="upload-progress">
      <div role="status">
        <span>
          已保存 {job.total - job.files.length} / {job.total}
        </span>
        <span className="hint">
          {job.progress || (choose ? '待重选 · ' : '待上传 · ') + first.name}
        </span>
      </div>
      {!job.controller && choose && !job.error && (
        <p className="hint">
          {received ? '已传 ' + Math.floor((received / first.size) * 100) + '%。' : ''}
          请重新选择原文件，核对后接着传。
        </p>
      )}
      {!job.controller && job.files.length > 1 && choose && (
        <details>
          <summary>剩余 {job.files.length} 份，可一起选回</summary>
          {job.files.map((f, i) => (
            <div key={i} dir="auto">
              {f.name}
            </div>
          ))}
        </details>
      )}
      <Problem text={job.error} />
      <div className="actions">
        {job.controller ? (
          <button
            className="quiet"
            disabled={!canPause(job)}
            onClick={() => {
              job.controller?.abort()
              emit()
            }}
          >
            {job.controller.signal.aborted ? '正在暂停' : '暂停上传'}
          </button>
        ) : dropping ? (
          <span>正在核对进度</span>
        ) : (
          <>
            <button className="quiet" onClick={() => void cancel(job, false)}>
              取消剩余
            </button>
            {(job.error || choose) && job.files.length > 1 && job.canSkip && (
              <button className="quiet" onClick={() => void cancel(job, true)}>
                跳过这份
              </button>
            )}
            {choose ? (
              <FileSelect
                label="选择原件"
                kind="upload"
                onFiles={(files) => {
                  reselect(job, files)
                  if (!missing(first)) void run(job)
                  emit()
                }}
              />
            ) : (
              <button className="primary" onClick={() => void run(job)}>
                {!first.file ? '继续保存' : '继续上传'}
              </button>
            )}
          </>
        )}
      </div>
    </div>
  )
  return { start, status }
}
