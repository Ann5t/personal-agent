import { Download, ExternalLink, RefreshCw } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useSession } from './workspace'
import { api } from './api'
import { Busy, Problem, useAction } from './primitives'
import { newer, androidInstaller, installationMessages } from './installer'

const releasePage = 'https://github.com/Ann5t/personal-agent/releases'
export function Installation() {
  const { info, refresh, saveAll } = useSession()
  const android = info.platform === 'android'
  const win = info.platform === 'windows'
  const name = android ? 'Android' : win ? 'Windows' : 'Linux'
  const arch = info.architecture === 'aarch64' ? 'ARM64' : 'x64'
  const [status, setStatus] = useState('')
  const [available, setAvailable] = useState('')
  const [checking, check] = useState(false)
  const [checked, complete] = useState(false)
  const [installing, install] = useState(false)
  const { run, busy, error } = useAction()
  const peer = info.linked
  const item = androidInstaller(info)
  const androidReady = !!(item && window.PersonalAgent?.androidUpdate)
  const waiting = ['loading', 'busy', 'installing', 'permission', 'saving'].includes(status)
  const latest = android ? peer?.version || '' : available
  const offer = androidReady || (!android && newer(info.version, latest))
  const checkNow = () =>
    run(async () => {
      check(true)
      setStatus('')
      try {
        if (android) await refresh()
        else setAvailable(await api<string>({ op: 'check_update' }))
        complete(true)
      } finally {
        check(false)
      }
    })
  useEffect(() => {
    window.installationStatus = (code) => setStatus(code)
    return () => {
      delete window.installationStatus
    }
  }, [])
  const update = () =>
    run(async () => {
      setStatus('')
      if (android && item && window.PersonalAgent?.androidUpdate) {
        setStatus('loading')
        try {
          window.PersonalAgent.androidUpdate(item.owner, item.version, item.digest, item.size)
        } catch {
          setStatus('failed')
        }
        return
      }
      if (!win || !newer(info.version, available)) return
      install(true)
      try {
        await saveAll()
        await api({ op: 'install_update', version: available })
        await saveAll()
        setStatus('opened')
        window.ipc?.postMessage('installer-opened')
      } finally {
        install(false)
      }
    })
  const canInstall = androidReady || (win && offer && !!window.ipc)
  return (
    <>
      <div>
        <h3>个人助手 {info.version}</h3>
        <p className="hint">
          {name} · {arch}
        </p>
      </div>
      <section className="installer-ready">
        {offer ? (
          <h4>{android ? peer?.name + '已更新到 ' + latest : '发现新版 ' + latest}</h4>
        ) : peer && newer(info.version, peer.version) ? (
          <h4>
            {peer.name} 使用 {peer.version}
          </h4>
        ) : null}
        {canInstall ? (
          <p className="hint">
            {android && item
              ? '约 ' + Math.ceil(item.size / 1024 / 1024) + ' MB，核验签名后由系统确认安装。'
              : '会保存草稿并退出本机应用。请先等本机工作完成。'}
          </p>
        ) : null}
        {offer && !win && !android ? (
          <p className="hint">在终端输入 ~/personal-agent，选 4 → 1 在线更新。</p>
        ) : null}
        {canInstall ? (
          <button aria-label="下载并安装" className="primary" disabled={busy || waiting} onClick={update}>
            {waiting || installing ? <Busy /> : <Download />}
            {installing ? '正在获取并校验…' : '下载并安装'}
          </button>
        ) : !android || peer ? (
          <button aria-label="检查更新" className="primary" disabled={busy} onClick={checkNow}>
            {busy ? <Busy /> : <RefreshCw />}
            {checking ? '检查中…' : '检查更新'}
          </button>
        ) : null}
        {status ? (
          <p role="status" className="hint">
            {installationMessages[status] || '请重试。'}
          </p>
        ) : !busy && !error && !offer && checked ? (
          <p role="status" className="hint">
            {android
              ? peer && info.version === peer.version
                ? '与' + peer.name + '版本一致。'
                : '主服务暂无可安装的新版，请检查主服务版本。'
              : '已检查 GitHub 发布页，暂无更高版本。'}
          </p>
        ) : null}
        <Problem text={error} />
        <a className="row" href={releasePage} target="_blank" rel="noopener noreferrer">
          <ExternalLink />
          {android && !peer ? '在 GitHub 检查更新' : '查看新版和安装包'}
        </a>
        {!canInstall && (!checked || error || offer) ? (
          <p className="hint">
            {android
              ? peer
                ? '可从主服务获取新版，也可下载 APK 覆盖安装。'
                : '连接主服务后可直接获取新版。也可手动下载 APK 覆盖安装。'
              : win
                ? '手动更新时，退出应用并运行 ' + arch + ' 安装包即可升级。'
                : '在终端运行 ~/personal-agent，选 4 更新。'}
          </p>
        ) : null}
      </section>
    </>
  )
}
