import { Download, ExternalLink } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useSession } from './workspace'
import { newer, androidInstaller, installationMessages } from './installer'

export function Installation() {
  const { info } = useSession()
  const name =
    info.platform === 'android' ? 'Android' : info.platform === 'windows' ? 'Windows' : 'Linux'
  const arch = info.architecture === 'aarch64' ? 'ARM64' : 'x64'
  const [status, setStatus] = useState('')
  const peer = info.linked
  const ahead = peer && newer(info.version, peer.version)
  const item = androidInstaller(info)
  const fetch = window.PersonalAgent?.androidUpdate
  const available = item && fetch
  useEffect(() => {
    window.installationStatus = (code) => setStatus(code)
    return () => {
      delete window.installationStatus
    }
  }, [])
  const loading = status === 'loading' || status === 'busy'
  return (
    <>
      <div>
        <h3>个人助手 {info.version}</h3>
        <p className="hint">
          {name} · {arch}
        </p>
      </div>
      <section className={available ? 'installer-ready' : undefined}>
        {peer &&
          (ahead ? (
            <h4>
              {peer.name}已更新到 {peer.version}
            </h4>
          ) : info.version === peer.version ? (
            <h4>与{peer.name}版本一致</h4>
          ) : newer(peer.version, info.version) ? (
            <h4>请先更新{peer.name}</h4>
          ) : null)}
        {item && available ? (
          <>
            <p className="hint">
              约 {Math.ceil(item.size / 1024 / 1024)} MB。保存后打开文件，直接更新即可。
            </p>
            <button
              className="primary"
              disabled={loading}
              onClick={() => {
                setStatus('loading')
                try {
                  window.PersonalAgent!.androidUpdate!(
                    item.owner,
                    item.version,
                    item.digest,
                    item.size,
                  )
                } catch {
                  setStatus('failed')
                }
              }}
            >
              <Download />
              从电脑获取安装包
            </button>
            {status && (
              <p role="status" className="hint">
                {installationMessages[status] || '请重试。'}
              </p>
            )}
          </>
        ) : (
          <p className="hint">
            {info.platform === 'android'
              ? '下载新版 APK，直接更新。请勿卸载。'
              : info.platform === 'windows'
                ? '退出应用，运行 ' + arch + ' 安装包即可升级。'
                : '下载 ' + arch + ' 包，解压后运行 ./install.sh。'}
          </p>
        )}
        <a
          className="row"
          href="https://github.com/Ann5t/personal-agent/releases"
          target="_blank"
          rel="noopener noreferrer"
        >
          <ExternalLink /> {available ? '在 GitHub 查看版本' : '查看新版和安装包'}
        </a>
      </section>
    </>
  )
}
