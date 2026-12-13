import { Download, ExternalLink, RefreshCw } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useSession } from './workspace'
import { api } from './api'
import { Busy, Problem, useAction } from './primitives'
import { newer, androidInstaller, installationMessages, type Release } from './installer'

const releasePage = 'https://github.com/Ann5t/personal-agent/releases'
export function Installation() {
  const { info, saveAll } = useSession()
  const android = info.platform === 'android'
  const win = info.platform === 'windows'
  const name = android ? 'Android' : win ? 'Windows' : 'Linux'
  const arch = info.architecture === 'aarch64' ? 'ARM64' : 'x64'
  const [status, setStatus] = useState('')
  const [release, setRelease] = useState<Release>()
  const available = release?.version || ''
  const [checking, check] = useState(false)
  const [checked, complete] = useState(false)
  const [installing, install] = useState(false)
  const { run, busy, error } = useAction()
  const peer = info.linked
  const item = androidInstaller(info, release)
  const fromPeer = !!item && item.owner !== 'github'
  const androidReady = !!(item && window.PersonalAgent?.androidUpdate)
  const waiting = ['loading', 'busy', 'installing', 'permission', 'saving'].includes(status)
  const latest = item?.version || available
  const offer = newer(info.version, latest)
  const checkNow = () =>
    run(async () => {
      check(true)
      setStatus('')
      try {
        setRelease(await api<Release>({ op: 'check_update' }))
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
          <h4>{fromPeer ? peer?.name + '已更新到 ' + latest : '发现新版 ' + latest}</h4>
        ) : peer && newer(info.version, peer.version) ? (
          <h4>
            {peer.name} 使用 {peer.version}
          </h4>
        ) : null}
        {canInstall ? (
          <p className="hint">
            {android && item
              ? (fromPeer ? '约 ' : '从 GitHub 下载约 ') +
                Math.ceil(item.size / 1024 / 1024) +
                ' MB，核验签名后由系统确认安装。'
              : '会保存草稿并退出本机应用。请先等本机工作完成。'}
          </p>
        ) : null}
        {offer && !win && !android ? (
          <p className="hint">在终端输入 ~/personal-agent，选 4 → 1 在线更新。</p>
        ) : null}
        {canInstall ? (
          <button
            aria-label="下载并安装"
            className="primary"
            disabled={busy || waiting}
            onClick={update}
          >
            {waiting || installing ? <Busy /> : <Download />}
            {installing ? '正在获取并校验…' : '下载并安装'}
          </button>
        ) : (
          <button aria-label="检查更新" className="primary" disabled={busy} onClick={checkNow}>
            {busy ? <Busy /> : <RefreshCw />}
            {checking ? '检查中…' : '检查更新'}
          </button>
        )}
        {status ? (
          <p role="status" className="hint">
            {installationMessages[status] || '请重试。'}
          </p>
        ) : !busy && !error && !offer && checked ? (
          <p role="status" className="hint">
            已检查 GitHub 发布页，暂无更高版本。
          </p>
        ) : null}
        <Problem text={error} />
        <a className="row" href={releasePage} target="_blank" rel="noopener noreferrer">
          <ExternalLink />
          查看新版和安装包
        </a>
        {!canInstall && (!checked || error || offer) ? (
          <p className="hint">
            {android
              ? '可从 GitHub 获取新版，或者用主服务提供的安装包更新。'
              : win
                ? '手动更新时，退出应用并运行 ' + arch + ' 安装包即可升级。'
                : '在终端运行 ~/personal-agent，选 4 更新。'}
          </p>
        ) : null}
      </section>
    </>
  )
}
