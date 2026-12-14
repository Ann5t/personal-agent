import { useState } from 'react'
import { ExecutionOption, localName, enableAfterSetup } from './device-role'
import { ChevronRight, Monitor, Network, SlidersHorizontal, Globe, Server } from 'lucide-react'
import { deviceApi, localConnection } from './api'
import { Header, Problem, Row, useAction } from './primitives'
import { useSession } from './workspace'
import './start.css'

export function Start({ inactive }: { inactive: boolean }) {
  const { info, panel, offline } = useSession()
  const paired = !!localConnection().pairing
  return (
    <main className="start" inert={inactive}>
      <div className="start-box">
        <img width="56" height="56" alt="" src="/mark.svg" />
        <h1>{paired ? '回到你的主设备' : '连接你的设备'}</h1>
        <p>
          {paired
            ? '在设备设置里切回已连接的主设备。'
            : info.platform === 'android'
              ? '连接后即可使用对话、项目和助手。'
              : '连接后，项目、对话和资料会跟着你走。'}
        </p>
        <button
          className="primary"
          onClick={() => panel(paired ? { view: 'settings', tab: 'devices' } : { view: 'devices' })}
        >
          <Network />
          {paired ? '我的设备' : '连接电脑或服务器'}
        </button>
        {!paired && info.platform !== 'android' && (
          <button className="quiet" onClick={() => panel({ view: 'createLocal' })}>
            <Monitor />
            将本机设为主设备
          </button>
        )}
        <div className="start-tools">
          <Row
            icon={<Server />}
            tail={<ChevronRight />}
            onClick={() => panel({ view: 'settings', tab: 'models' })}
          >
            模型
          </Row>
          <Row
            icon={<Globe />}
            tail={<ChevronRight />}
            onClick={() => panel({ view: 'settings', tab: 'web' })}
          >
            搜索来源
          </Row>
          <Row
            icon={<SlidersHorizontal />}
            tail={<ChevronRight />}
            onClick={() => panel({ view: 'settings', tab: 'about' })}
          >
            本机与版本
          </Row>
        </div>
        {offline && <p role="status">正在重新连接本机服务…</p>}
      </div>
    </main>
  )
}
export function CreateLocal() {
  const { info } = useSession()
  const [name, edit] = useState(localName(info.platform))
  const [execute, choose] = useState(false)
  const { run, busy, error } = useAction()
  return (
    <>
      <Header title="将本机设为主设备" previous />
      <div className="panel-scroll stack device-flow">
        <p>项目、对话和资料保存在这台电脑上。默认只供本机使用。</p>
        <label>
          本机名称
          <input
            maxLength={40}
            value={name}
            onChange={(e) => edit(e.target.value)}
            disabled={busy}
          />
        </label>
        <ExecutionOption configuring checked={execute} onChange={choose} busy={busy} />
        <Problem text={error} />
        <button
          className="primary"
          disabled={busy || !name.trim()}
          onClick={() =>
            run(async () => {
              await deviceApi({ op: 'create_local', name })
              if (execute) {
                const warning = await enableAfterSetup('')
                if (warning) sessionStorage.setItem('execution-warning', warning)
              }
              location.reload()
            })
          }
        >
          设为主设备
        </button>
      </div>
    </>
  )
}
