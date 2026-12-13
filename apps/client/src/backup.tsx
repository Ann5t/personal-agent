import { useEffect, useRef, useState } from 'react'
import { Download, FileLock2, Upload } from 'lucide-react'
import { useSession } from './workspace'
import { ReturnLocal } from './devices'
import {
  checkBackup,
  discardBackup,
  saveBackup,
  restoreBackup,
  type CheckedBackup,
  type BackupSummary,
} from './api'
import { BackStep, Busy, Header, Problem, Row, useAction } from './primitives'
import './backup.css'

export function TransferLink() {
  const { info, panel, saveAll } = useSession()
  const [help, show] = useState(false)
  const remote = info.linked
  const restricted = remote && !info.client_access?.backup
  const hasData = info.has_local_data || info.spaces.length > 0
  return (
    <>
      <div className="transfer-links">
        <Row
          icon={<Download />}
          disabled={!hasData || !!restricted}
          onClick={() => panel({ view: 'backup', exporting: true })}
        >
          导出备份
        </Row>
        <Row
          icon={<Upload />}
          disabled={!remote && hasData}
          onClick={() => (remote ? show(true) : panel({ view: 'backup', exporting: false }))}
        >
          从备份恢复
        </Row>
      </div>
      {remote ? (
        <>
          {help && <BackStep onBack={() => show(false)} />}
          <p className="hint">
            {help
              ? '返回本机后，在本机与版本里选择备份文件。恢复需要空设备，不会写入主服务。'
              : restricted
                ? '请在主服务“' + remote.name + '”上允许已连接设备导出加密备份。'
                : '对话和资料在“' + remote.name + '”，草稿保留在本机。'}
          </p>
          {help && <ReturnLocal saveAll={saveAll} />}
        </>
      ) : (
        <p className="hint">
          {hasData
            ? '备份保存为一个加密文件。为避免覆盖，恢复需要空设备。'
            : '本机还没有可备份的对话或资料。'}
        </p>
      )}
    </>
  )
}

function Contents({ name, data }: { name: string; data: BackupSummary }) {
  const lines = [
    ['项目', data.projects],
    ['其他对话', data.chats],
    ['消息', data.messages],
    ['资料与附件', data.files],
    ['文件版本', data.versions],
    ['计算记录', data.runs],
    ['助手消息', data.notices],
  ] as const
  return (
    <div>
      <h3>核对备份内容</h3>
      <p className="hint">
        {new Date(data.created).toLocaleString('zh-CN', { dateStyle: 'long', timeStyle: 'short' })}
      </p>
      <section className="backup-card">
        <strong>{name}</strong>
        <dl>
          {lines
            .filter(([, n]) => n > 0)
            .map(([title, n]) => (
              <div key={title}>
                <dt>{title}</dt>
                <dd>{n}</dd>
              </div>
            ))}
        </dl>
      </section>
    </div>
  )
}

export function Transfer({ exporting }: { exporting: boolean }) {
  const { info, connected, back, close, notice, refresh, setDrawer } = useSession()
  const [file, setFile] = useState<File>()
  const picker = useRef<HTMLInputElement>(null)
  const [first, setFirst] = useState('')
  const [again, setAgain] = useState('')
  const [checked, setChecked] = useState<CheckedBackup>()
  const [done, setDone] = useState(false)
  const { run, busy, error, setError } = useAction()
  const controller = useRef(new AbortController())
  const note = useRef<HTMLDivElement>(null)
  const current = useRef('')
  useEffect(
    () => () => {
      controller.current.abort()
      if (current.current) discardBackup(current.current)
    },
    [],
  )
  useEffect(() => {
    if (error) note.current?.scrollIntoView({ block: 'nearest' })
  }, [error])
  useEffect(() => {
    if (!checked || done) return
    const timer = setTimeout(() => {
      setChecked(undefined)
      setError('核对时间已过，请重新输入密码。')
    }, 180000)
    return () => clearTimeout(timer)
  }, [checked, done, setError])

  const clearPassword = () => {
    setFirst('')
    setAgain('')
  }
  const changeFile = (next?: File) => {
    if (current.current) discardBackup(current.current)
    setFile(undefined)
    setChecked(undefined)
    current.current = ''
    clearPassword()
    setError('')
    if (next && (!next.size || next.size > 48 * 1024 * 1024)) {
      setError(next.size ? '备份文件不能超过 48 MB。' : '文件是空的，请重新选择。')
      return
    }
    setFile(next)
  }
  const proceed = () =>
    run(async () => {
      if (done) {
        close()
        if (connected) setDrawer(window.matchMedia('(max-width: 899px)').matches)
        return
      }
      if (checked) {
        await restoreBackup(checked.id)
        current.current = ''
        setDone(true)
        await refresh().catch(() => notice('已恢复，正在重新读取列表。'))
        return
      }
      const length = Array.from(first).length
      if (!first.trim() || length < 10 || length > 128)
        throw new Error('密码需要 10 到 128 个字符，不能全是空格。')
      const signal = controller.current.signal
      if (exporting) {
        if (again !== first) throw new Error('两次输入的密码不同，请重新核对。')
        await saveBackup(first, signal)
        if (signal.aborted) return
        clearPassword()
        back()
        if (!window.PersonalAgent) notice('已开始下载，请确认文件已保存。')
      } else if (file) {
        const review = await checkBackup(first, file, signal)
        if (signal.aborted) {
          discardBackup(review.id)
          return
        }
        current.current = review.id
        clearPassword()
        setChecked(review)
      }
    })
  const action = done
    ? connected
      ? '查看项目和对话'
      : '返回接入页'
    : exporting
      ? '保存加密备份'
      : checked
        ? '恢复到本机'
        : file
          ? '查看备份内容'
          : ''
  const hint = info.services.some((s) => s.models.length)
    ? '接着聊天时会使用本机的模型设置。'
    : '聊天前请重新接入模型。'
  const localHint =
    info.platform === 'android'
      ? '本机资料不会自动上传。要在手机上使用这些项目，请在空白主服务上恢复这份备份，再连接手机。'
      : '在接入页选择“在本机创建主服务”，即可打开本机项目。'
  return (
    <>
      <Header title={done ? '恢复完成' : exporting ? '导出备份' : '从备份恢复'} previous={!done} />
      <div className="panel-scroll stack transfer">
        {done ? (
          <div role="status">
            <h3>对话和资料已恢复</h3>
            {connected ? (
              <>
                <p>可以从侧栏打开原来的项目，已归档的内容仍在归档里。</p>
                <p className="hint">{hint}其他设备需要重新配对。</p>
              </>
            ) : (
              <p>{localHint}</p>
            )}
          </div>
        ) : checked ? (
          <>
            <BackStep
              onBack={() => {
                if (!busy) changeFile(file)
              }}
            />
            <Contents name={file!.name} data={checked.summary} />
            <p>{connected ? '恢复后可直接阅读。' + hint + '其他设备需要重新配对。' : localHint}</p>
            <button
              className="quiet"
              disabled={busy}
              onClick={() => {
                changeFile()
                picker.current?.click()
              }}
            >
              换一个文件
            </button>
          </>
        ) : (
          <>
            {exporting ? (
              <div>
                <h3>
                  {info.linked
                    ? '备份“' + info.linked.name + '”的对话和资料'
                    : '把对话和资料带到新设备'}
                </h3>
                {info.linked && (
                  <p>
                    密码会经加密连接交给主服务，主服务加密后将一个文件发回本机。请妥善保存密码。
                  </p>
                )}
                <p>含归档、附件、项目笔记和历史版本。</p>
                <p className="hint">
                  不含服务配置、密钥、设备授权和草稿。暂停的工作只保留记录。文件上限 48 MB。
                </p>
              </div>
            ) : file ? (
              <Row
                className="backup-file"
                aria-label="换一个文件"
                icon={<FileLock2 />}
                disabled={busy}
                onClick={() => picker.current?.click()}
              >
                {file.name}
                <small>换一个文件</small>
              </Row>
            ) : (
              <>
                <p>选择自己导出的 .pabackup 文件。核对内容后才会写入。</p>
                {!connected && <p className="hint">{localHint}</p>}
                <Row
                  className="backup-file"
                  icon={<FileLock2 />}
                  onClick={() => picker.current?.click()}
                >
                  选择备份文件
                </Row>
              </>
            )}
            {(file || exporting) && (
              <>
                <label>
                  备份密码
                  <input
                    aria-label="备份密码"
                    value={first}
                    type="password"
                    autoComplete="off"
                    readOnly={busy}
                    onChange={(e) => {
                      setFirst(e.target.value)
                      setError('')
                    }}
                    onKeyDown={(e) => {
                      if (!exporting && !e.nativeEvent.isComposing && e.key === 'Enter')
                        void proceed()
                    }}
                  />
                </label>
                {exporting && (
                  <>
                    <label>
                      再次输入密码
                      <input
                        type="password"
                        autoComplete="off"
                        value={again}
                        readOnly={busy}
                        onChange={(e) => {
                          setAgain(e.target.value)
                          setError('')
                        }}
                        onKeyDown={(e) => {
                          if (!e.nativeEvent.isComposing && e.key === 'Enter') void proceed()
                        }}
                      />
                    </label>
                    <p className="hint">
                      至少 10
                      个字符。请妥善保存密码，忘记后无法找回。只能在还没有项目和对话的设备上恢复。
                    </p>
                  </>
                )}
              </>
            )}
          </>
        )}
        {!exporting && (
          <input
            type="file"
            ref={picker}
            hidden
            aria-label="备份文件"
            accept=".pabackup,application/octet-stream"
            onChange={(e) => {
              const selected = e.target.files?.[0]
              if (selected) changeFile(selected)
              e.target.value = ''
            }}
          />
        )}
        {error && (
          <div ref={note}>
            <Problem text={error} />
          </div>
        )}
      </div>
      {action && (
        <footer className="panel-foot">
          <button
            className="primary"
            disabled={busy || (!checked && !done && (!first || (exporting && !again)))}
            onClick={proceed}
          >
            {busy ? <Busy /> : action}
          </button>
        </footer>
      )}
    </>
  )
}
