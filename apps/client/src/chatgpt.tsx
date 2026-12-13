import { useEffect, useRef, useState } from 'react'
import { ExternalLink } from 'lucide-react'
import { api, describe, localConnection } from './api'
import { newer } from './installer'
import { BackStep, Busy, Problem, useAction } from './primitives'
import type { Service } from './schema'
import { useSession } from './workspace'

export function isOpenAI(endpoint: string) {
  try {
    return ['api.openai.com', 'auth.openai.com', 'chatgpt.com'].includes(
      new URL(endpoint).hostname.replace(/\.+$/, ''),
    )
  } catch {
    return false
  }
}
export function Usage() {
  return (
    <div className="plan-usage">
      <span>使用 ChatGPT 订阅</span>
      <a href="https://chatgpt.com/settings/usage" target="_blank" rel="noreferrer noopener">
        管理用量 <ExternalLink />
      </a>
    </div>
  )
}
type Login = { url: string; attempt: string; needs_consent: boolean }
type Pending = { status: 'needs_consent' | 'needs_models'; id: string; message: string }
type Status = { status: 'waiting' | 'verifying' | 'success' | 'error'; message?: string } | Pending

function NetworkCheck({ remote }: { remote: boolean }) {
  const [check, setCheck] = useState<{ auth: string; models: string }>()
  const { run, busy, error } = useAction()
  return (
    <section>
      <button
        className="quiet"
        disabled={busy}
        onClick={() =>
          run(async () => {
            setCheck(undefined)
            setCheck(
              await api<{ auth: string; models: string }>({
                op: 'chatgpt',
                input: { action: 'check' },
              }),
            )
          })
        }
      >
        {busy ? '检测中…' : remote ? '检测主服务网络' : '检测本机网络'}
      </button>
      {check && (
        <div role="status" className="hint">
          <p>auth.openai.com · {check.auth}</p>
          <p>api.openai.com · {check.models}</p>
          <p>仅测试连接，未发送账号凭据或调用模型。</p>
        </div>
      )}
      <Problem text={error} />
    </section>
  )
}

export function ChatGPT({ service }: { service?: Service }) {
  const { info, popPanel, refresh, notice } = useSession()
  const [pending, save] = useState<Pending | { status: 'login'; id: string; message: '' }>()
  const account = pending?.id || service?.id
  const existing = info.services.find((s) => s.id === account && s.api === 'chatgpt') || service
  const [attempt, set] = useState<Login>()
  const [again, retry] = useState(0)
  const [error, report] = useState('')
  const [verifying, verify] = useState(false)
  const [opened, open] = useState(false)
  const [confirm, ask] = useState(false)
  const [disconnected, disconnect] = useState(false)
  const { run, busy, error: operationError, setError } = useAction()
  const latest = useRef({ refresh, notice, popPanel })
  latest.current = { refresh, notice, popPanel }
  const enabled = !disconnected && pending?.status !== 'needs_models'
  const consent = attempt?.needs_consent || pending?.status === 'needs_consent'
  const needsModels =
    pending?.status === 'needs_models' ||
    (!!existing && !existing.models.length && !!attempt && !consent && !pending)
  function restart() {
    setError('')
    retry((n) => n + 1)
    if (pending?.status === 'needs_models') save({ status: 'login', id: pending.id, message: '' })
  }
  useEffect(() => {
    if (!enabled) return
    let live = true,
      timer: number | undefined,
      id = '',
      polling = false
    const fail = (e: unknown) => {
      if (live) {
        verify(false)
        report(describe(e))
        set(undefined)
      }
    }
    async function poll() {
      if (!live || !id || polling) return
      polling = true
      try {
        const state = await api<Status>({ op: 'chatgpt_status', attempt: id })
        if (!live) return
        if (state.status === 'success') {
          id = ''
          await latest.current.refresh()
          if (live) {
            latest.current.popPanel()
            latest.current.notice('已连接 ChatGPT，模型列表已更新')
          }
          return
        }
        if (state.status === 'error') throw Error(state.message || '请重新登录 ChatGPT。')
        if (state.status === 'needs_models' || state.status === 'needs_consent') {
          id = ''
          set(undefined)
          open(false)
          verify(false)
          save(state)
          if (state.status === 'needs_consent') retry((n) => n + 1)
          await latest.current.refresh()
          return
        }
        verify(state.status === 'verifying')
        timer = window.setTimeout(poll, document.hidden ? 2400 : 1200)
      } catch (e) {
        fail(e)
      } finally {
        polling = false
      }
    }
    async function init() {
      const result = await api<Login>({ op: 'chatgpt_login', id: account })
      id = result.attempt
      if (!live) {
        cancel()
        return
      }
      const url = new URL(result.url)
      if (
        url.origin !== 'https://auth.openai.com' ||
        url.pathname !== '/api/accounts/authorize' ||
        url.username ||
        url.password
      )
        throw Error('登录地址异常。')
      set(result)
      timer = window.setTimeout(poll, 1300)
    }
    function cancel() {
      if (id) void api({ op: 'chatgpt_cancel', attempt: id }).catch(() => {})
    }
    function resume() {
      if (!document.hidden && id && !polling) {
        clearTimeout(timer)
        void poll()
      }
    }
    open(false)
    report('')
    verify(false)
    set(undefined)
    document.addEventListener('visibilitychange', resume)
    void init().catch(fail)
    return () => {
      live = false
      document.removeEventListener('visibilitychange', resume)
      clearTimeout(timer)
      cancel()
    }
  }, [enabled, again, account])
  function readModels() {
    if (!account) return
    void run(async () => {
      await api({ op: 'chatgpt', input: { action: 'models', id: account } })
      await refresh()
      if (needsModels) popPanel()
      notice('已更新 ChatGPT 模型')
    })
  }
  function signOut() {
    void run(async () => {
      if (!account) return
      const revoked = (
        await api<{ revoked: boolean }>({
          op: 'chatgpt',
          input: { action: 'logout', id: account },
        })
      ).revoked
      await refresh()
      if (!revoked) {
        ask(false)
        disconnect(true)
        return
      }
      popPanel()
      notice('已退出 ChatGPT')
    })
  }
  if (disconnected)
    return (
      <section className="stack">
        <p role="alert">
          已从{info.linked?.name || '本机'}移除授权。暂时无法确认 OpenAI 已撤销授权，请在 ChatGPT
          设置中检查并断开此应用。
        </p>
        <button className="primary" onClick={() => popPanel()}>
          返回模型设置
        </button>
      </section>
    )
  if (confirm)
    return (
      <section className="stack">
        <BackStep
          onBack={() => {
            if (!busy) ask(false)
          }}
        />
        <p>所有连接到这里的设备将停止使用这个 ChatGPT 账号。原有对话和文件保留。</p>
        <Problem text={operationError} />
        <div className="actions">
          <button className="subtle" disabled={busy} onClick={() => ask(false)}>
            取消
          </button>
          <button className="danger" disabled={busy} onClick={signOut}>
            确认退出
          </button>
        </div>
      </section>
    )
  const here = info.linked?.name
  const olderHost =
    error && info.linked && newer(info.linked.version, info.version) ? info.linked : undefined
  return (
    <section className="stack plan-login">
      <h3>{existing?.name || '用 ChatGPT 登录'}</h3>
      <p>
        {here
          ? '授权将加密保存在“' + here + '”，你自己的已连接设备都能使用。'
          : localConnection().registered
            ? '授权将加密保存在这台主服务上。仅限你自己的设备。'
            : '尚未连接主服务。此时登录只保存在本机。如要多端使用，请先连接主服务。'}
      </p>
      {needsModels ? (
        <p>授权已保存，暂未更新模型列表。</p>
      ) : consent ? (
        <p>身份已验证，请在浏览器中允许使用 ChatGPT 套餐额度。</p>
      ) : (
        <p className="hint">使用符合条件的 ChatGPT 订阅额度。模型和可用功能取决于账号权限。</p>
      )}
      <Problem text={error || operationError || (needsModels ? pending?.message || '' : '')} />
      {olderHost && (
        <p className="hint">
          主服务 {olderHost.version}，本机 {info.version}。请更新并重启主服务，保留原配对即可。
        </p>
      )}
      {verifying ? (
        <p role="status">
          <Busy />
          正在核对授权并读取模型…
        </p>
      ) : needsModels && !opened ? (
        <button className="primary" onClick={readModels} disabled={busy}>
          {busy ? <Busy /> : '重新读取模型'}
        </button>
      ) : attempt && !opened ? (
        <a
          className="plan-login-link"
          href={attempt.url}
          target="_blank"
          rel="noopener noreferrer"
          onClick={() => open(true)}
        >
          {consent ? '授权使用 ChatGPT 套餐' : account ? '重新登录 ChatGPT' : '使用 ChatGPT 继续'}{' '}
          <ExternalLink />
        </a>
      ) : error ? (
        <button className="subtle" onClick={restart}>
          生成新登录链接
        </button>
      ) : opened ? (
        <>
          <p role="status">正在等待浏览器返回。完成授权后请回到这里。</p>
          <button className="quiet" onClick={restart}>
            重新生成登录链接
          </button>
        </>
      ) : (
        <Busy />
      )}
      {needsModels &&
        !opened &&
        !verifying &&
        (attempt ? (
          <a
            href={attempt.url}
            target="_blank"
            rel="noopener noreferrer"
            onClick={() => open(true)}
          >
            重新登录 ChatGPT
          </a>
        ) : (
          <button className="quiet" onClick={restart} disabled={busy}>
            重新准备登录链接
          </button>
        ))}
      {!olderHost && !verifying && (error || operationError || needsModels || opened) && (
        <NetworkCheck remote={!!here} />
      )}
      {account && !opened && !verifying && (
        <>
          {existing?.models.length && !consent && !needsModels ? (
            <>
              <Usage />
              <button className="subtle" disabled={busy} onClick={readModels}>
                刷新模型列表
              </button>
            </>
          ) : null}
          <button className="quiet danger" disabled={busy || verifying} onClick={() => ask(true)}>
            退出 ChatGPT
          </button>
        </>
      )}
    </section>
  )
}
