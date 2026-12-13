import type { Limits, Progress, WorkerModel } from './goal-state'
export type Mode = 'off' | 'model' | 'multiple'
export type Api =
  | 'chat'
  | 'chatgpt'
  | 'responses'
  | 'deepseek'
  | 'brave'
  | 'searxng'
  | 'duckduckgo'
  | 'tavily'
  | 'deepseek_search'
  | 'perplexity'
  | 'exa'
  | 'bocha'
  | 'you_com'
  | 'firecrawl'
  | 'custom_search'
export type Model = {
  id: string
  name: string
  effort: string[]
  native_search: boolean
  images: boolean
}
export type Service = {
  id: string
  name: string
  endpoint: string
  api: Api
  models: Model[]
  has_key: boolean
}
export type Choice = {
  service: string
  model: string
  effort: string
  web: Mode
  sources: string[]
}
export type Space = {
  id: string
  kind: 'chat' | 'project'
  title: string
  archived: boolean
  parent: string | null
  defaults: Choice
  revision: number
  updated: number
}
export type Citation = {
  id: string
  title: string
  version: number
  url: string
  via: string[]
  excerpt?: string
  anchors?: number[]
  page?: number | null
}
export type SearchCheck = {
  source: string
  name: string
  native: boolean
  count: number
  checked: number
  error: string
  attempt: number
  retry_until: number
}
export type QuoteOrigin = { space: string; message: string }
export type Details = {
  progress?: Progress
  public_query?: string
  checks?: SearchCheck[]
  choice: Choice
  service_name: string
  files: Citation[]
  citations: Citation[]
  quote: string
  quote_from?: QuoteOrigin
  reply_to: string | null
  error: string
  known: boolean
  note: string
}
export type Message = {
  id: string
  space: string
  role: 'user' | 'assistant'
  body: string
  phase: 'pending' | 'running' | 'complete' | 'stopped' | 'failed' | 'interrupted'
  created: number
  details: Details
}
export type Doc = {
  note_from?: string
  id: string
  space: string
  name: string
  mime: string
  size: number
  shared: boolean
  version: number
  updated: number
  summary: string
  digest: string
  source: string
}
export type Revision = {
  version: number
  created: number
  source: string
  size: number
  digest: string
}
export type NumericTable = { headers: string[]; rows: string[][] }
export type Content = {
  readable?: [string, string] | null
  document: Doc
  text: string
  data: string | null
  table?: NumericTable | null
  origin?: [string, string] | null
}
export type Overview = {
  worker_models?: boolean
  thumbnails?: boolean
  android_update?: { version: string; digest: string; size: number }
  remote_backup?: boolean
  shared_reading?: boolean
  page_preview?: boolean
  project_notes?: boolean
  extended_search?: boolean
  chatgpt?: boolean
  trash?: Record<string, number>
  data_runs?: boolean
  continuous?: boolean
  inbox?: {
    enabled: boolean
    unread: number
    latest: string | null
    quiet: boolean
    excluded: string[]
  }
  attention?: string[]
  linked?: {
    id: string
    name: string
    platform: string
    architecture: string
    version: string
    manager?: boolean
  }
  version: string
  protocol: number
  platform: string
  architecture: string
  revision: number
  spaces: Space[]
  defaults: Choice
  services: Service[]
  busy: string[]
}
export type Thread = {
  runs?: DeviceRun[]
  space: Space
  messages: Message[]
  files: Doc[]
  revision: number
  has_earlier: boolean
}
export type Hit = {
  target: string
  page?: number | null
  version?: number | null
  space: string
  title: string
  excerpt: string
  kind: 'file' | 'chat' | 'project' | 'notice'
}
export type Upload = { name: string; mime: string; data: string; shared: boolean; pages?: string[] }
export type Reading = {
  page: number
  anchor: string
  offset: number
  bottom: boolean
  paragraph?: { index: number; height: number; offset: number }
}
export type Draft = {
  worker?: WorkerModel
  quote_from?: QuoteOrigin
  goal?: Limits | null
  request: string
  text: string
  quote: string
  reference: Citation | null
  choice: Choice | null
}
export type Compose = Draft & { attachments: Attachment[] }
export type Attachment = { file: File; shared: boolean }
export type Sent = { space: string; user: string; answer: string }
export type RunTarget = {
  id: string
  name: string
  platform: string
  architecture: string
  runtime: string
}
export type RunStage =
  | 'waiting'
  | 'approved'
  | 'received'
  | 'granted'
  | 'running'
  | 'stopping'
  | 'stopped'
  | 'completed'
  | 'rejected'
  | 'expired'
  | 'failed'
  | 'uncertain'
export type InputFile = Pick<Doc, 'id' | 'name' | 'version' | 'digest' | 'size'>
export type DeviceRun = {
  ticket: {
    input?: InputFile
    id: string
    message: string
    expires: number
    proposal: { target: RunTarget; title: string; code: string }
  }
  fingerprint: string
  stage: RunStage
  created: number
  updated: number
  output: string
  note: string
  approved: number | null
  received: number | null
  granted: number | null
  started: number | null
  stop_requested: number | null
}
export type PageSource =
  | { type: 'answer'; message: string; html: string }
  | { type: 'document'; id: string; version: number }

export type Panel =
  | { view: 'allowPreview' }
  | { view: 'preview'; source: PageSource }
  | { view: 'quote'; text: string; from?: QuoteOrigin; draft: boolean }
  | { view: 'note'; message: string; space: string; text: string; original?: Doc }
  | { view: 'goal'; id: string }
  | { view: 'ongoing'; purpose?: 'status' | 'pause' }
  | { view: 'inbox'; focus?: string; archived?: boolean; before?: [number, string] }
  | { view: 'inboxSettings' }
  | {
      view: 'noticePdf'
      notice: string
      file: { id: string; name: string; digest: string; url: string; size: number }
    }
  | { view: 'progress'; id?: string }
  | { view: 'runCode'; message: string; code: string }
  | { view: 'executor' }
  | { view: 'title' | 'create' | 'move' | 'archive' }
  | { view: 'backup'; exporting: boolean }
  | { view: 'settings'; tab?: 'models' | 'web' | 'devices' | 'about' }
  | { view: 'createLocal' }
  | { view: 'devices' }
  | { view: 'connect'; service?: Service }
  | { view: 'webSource'; service?: Service }
  | { view: 'files'; global: boolean }
  | { view: 'trash'; space?: string }
  | { view: 'search'; global: boolean; query?: string }
  | { view: 'file'; id: string; version?: number; page?: number | null }
  | { view: 'history'; doc: Doc }
  | { view: 'message'; message: Message }
  | { view: 'permission'; choice: Choice; proceed: (terms: string) => void }

export const emptyChoice: Choice = { service: '', model: '', effort: '', web: 'off', sources: [] }
export const preset = (s: Service, m: Model): Choice => ({
  ...emptyChoice,
  service: s.id,
  model: m.id,
})
export const canConfigure = (info: Overview) => !info.linked || info.linked.manager === true

export function lookup(info: Overview, choice: Choice) {
  const service = info.services.find((s) => s.id === choice.service)
  const model = service?.models.find((m) => m.id === choice.model)
  return { service, model }
}
export const intensity: Record<string, string> = {
  off: '关闭',
  none: '关闭',
  minimal: '极低',
  low: '低',
  medium: '中',
  high: '高',
  xhigh: '超高',
  max: '最高',
}
export const modeLabels: Record<Mode, string> = {
  off: '不联网',
  model: '模型联网',
  multiple: '多源搜索',
}
export const active = (m: Message) => m.phase === 'pending' || m.phase === 'running'
export const bytes = (n: number) =>
  n < 1024 ? n + ' B' : n < 1048576 ? Math.ceil(n / 1024) + ' KB' : (n / 1048576).toFixed(1) + ' MB'
export const date = (t: number) =>
  new Date(t).toLocaleString('zh-CN', {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  })
export const newRequest = () =>
  Array.from(crypto.getRandomValues(new Uint8Array(16)), (n) =>
    n.toString(16).padStart(2, '0'),
  ).join('')
