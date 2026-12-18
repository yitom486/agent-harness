export * from './controls.js'
export type Scope = { workspace: string; principal: string; channel: 'main' | 'topic' }
export type Key = Scope & { name: string }
export type Engine = {
  cwd: string
  engineRuntime: string
  program?: string
  args?: string[]
  customCommand?: string
  customArgs?: string[]
  dataDir?: string
  authMethod?: string
  proxy?: Record<string, unknown>
  resources?: Record<string, unknown>
  hostCapabilities?: Record<string, unknown>
  terminalEnv?: Record<string, string>
  maxReadBytes?: number
  terminalOutputByteLimit?: number
  nativeOptions?: Record<string, unknown>
  trustedMcpTools?: Array<{ serverName: string; tools: '*' | string[] }>
  inheritStderr?: boolean
  env?: Record<string, string>
  codeMode?: boolean | 'on' | 'off'
  model?: string
  effort?: string
  mode?: string
  configOptions?: Record<string, string | boolean>
  mcpServers?: Record<string, unknown>[]
  timeouts?: { handshakeMs?: number; promptMs?: number; closeMs?: number; promptIdleMs?: number }
}
export type ImageInput = { mimeType: 'image/png' | 'image/jpeg' | 'image/webp' | 'image/gif'; data: string }
export type AudioInput = { mimeType: 'audio/wav' | 'audio/flac' | 'audio/mpeg' | 'audio/ogg' | 'audio/opus' | 'audio/aac' | 'audio/m4a'; data: string }
export type AudioRef = Pick<AudioInput, 'mimeType'> & { sha256: string; bytes: number }
export type ImageRef = Pick<ImageInput, 'mimeType'> & { sha256: string; bytes: number }
export type TurnEvent = {
  kind: 'turn_started' | 'text_delta' | 'tool_call' | 'tool_call_update' | 'usage' | 'activity' | 'turn_ended' | 'cancelled'
  request: string
  atMs: number
  text: string | null
  detail: string | null
  data: unknown
}
export type Permission = {
  key: Key
  id: string
  request: string
  toolCall: Record<string, unknown>
  options: Array<{ optionId: string; name: string; kind: 'allow_once' | 'reject_once' }>
  kind: 'permission' | 'question' | 'elicitation' | null
  nonAutoApprovable: boolean | null
  securityWarning: unknown
}
export type Hooks = {
  autoApprovePermissions?: boolean
  onEvent?: (event: TurnEvent) => void
  onPermission?: (permission: Permission) => string | null | Promise<string | null>
  permissionTimeoutMs?: number
}
export type Turn = { images?: ImageRef[]; audio?: AudioRef[]; request: string; input: string; output: string }
export type Memory = Pick<Key, 'name' | 'channel'> & {
  id: string
  text: string
  request: string
  updatedRequest: string
  author: 'host' | 'agent'
  revision: number
  createdAtMs: number | null
  updatedAtMs: number | null
}
export type State =
  | { kind: 'queued' | 'opening' | 'sent' | 'cancelled' | 'abandoned' }
  | { kind: 'done'; output: string }
export type Pending = { request: string; dispatched: boolean; ticket: string }
export type Unfinished = {
  name: string
  runtime: string
  request: string
  durable: boolean
  state: State
}
type Scoped = { key: Key }
type Agent = Scoped & { profile: string; engine: Engine }
type Prompt = Agent & { request: string; input: string; images?: ImageInput[]; audio?: AudioInput[] }
type Tool = Scoped & { server: string; tool: string }

export type TurnCounts = Record<State['kind'], number>
export type Step = { id: string; input: string }
export type Task = Step & { dependsOn: string[] }
export type Checkpoint = { id: string; state: State }
export type Allowance = { total: number; perAttempt: number }
export type WorkflowPolicy = {
  maxSteps: number
  maxDispatches: number
  maxAttempts: number
  timeoutMs: number
  backoffMs: number
  maxBackoffMs: number
  tokens?: Allowance | null
  costMicros?: Allowance | null
}
export type WorkflowUsage = {
  policy: WorkflowPolicy | null
  dispatches: number
  steps: number
  reservedTokens: number | null
  reservedCostMicros: number | null
  traceId: string
  nextRetryAtMs: number | null
}
export type StepClaim = {
  step: Step
  effectId: string
  ticket: string
  position: number
  attempt: number
  policy: WorkflowPolicy | null
  traceId: string
}
export type PendingStep = { id: string; effectId: string; ticket: string; dispatched: boolean }
export type StepAction =
  | 'dispatch'
  | 'release'
  | 'retryAfterNoEffect'
  | 'abandon'
  | { complete: { output: string } }
  | { expand: { output: string; tasks: Task[] } }
type Workflow = Scoped & { run: string }
export type ExternalTurn = Scoped & { profile: string; request: string; input: string }
type Operations = {
  beginExternal: [ExternalTurn, { kind: 'replay'; output: string } | { kind: 'ready'; ticket: string; resume: string | null }]
  bindExternal: [Scoped & { ticket: string; thread: string }, null]
  startGraph: [Workflow & { tasks: Task[]; parallelism: number; policy?: WorkflowPolicy }, null]
  pendingSteps: [Workflow, PendingStep[]]
  startWorkflow: [Workflow & { steps: Step[]; policy?: WorkflowPolicy }, null]
  workflowUsage: [Workflow, WorkflowUsage]
  workflow: [Workflow, Checkpoint[]]
  claimStep: [Workflow, StepClaim | null]
  pendingStep: [Workflow, PendingStep | null]
  updateStep: [Workflow & { ticket: string; action: StepAction }, null]
  cancelWorkflow: [Workflow, null]
  unfinishedWorkflows: [Scope, { name: string; run: string }[]]
  turnCounts: [Scoped, TurnCounts]
  ask: [Prompt, string]
  enqueue: [Prompt, State]
  runNext: [Agent, Turn | null]
  status: [Scoped & { request: string }, State | null]
  cancelQueued: [Scoped & { request: string }, null]
  pending: [Scoped, Pending | null]
  recover: [
    Scoped & {
      ticket: string
      action: 'release' | 'confirmCancel' | 'abandon' | { complete: { output: string } }
    },
    null,
  ]
  history: [Scoped, Turn[]]
  list: [Scope, string[]]
  unfinished: [Scope, Unfinished[]]
  remember: [Scoped & { request: string; text: string }, string]
  reviseMemory: [Scoped & { request: string; id: string; revision: number; text: string }, number | null]
  forgetRevision: [Scoped & { id: string; revision: number }, boolean]
  forget: [Scoped & { id: string }, boolean]
  setToolAccess: [Tool & { allow: boolean }, null]
  toolAllowed: [Tool, boolean]
  setMemoryAccess: [Scoped & { source: Key; allow: boolean }, null]
  searchMemory: [Scoped & { query: string; limit: number; allTerms?: boolean }, Memory[]]
  getMemory: [Scoped & { id: string }, Memory | null]
}
export type Command = { [K in keyof Operations]: { op: K } & Operations[K][0] }[keyof Operations]

export type SharedOptions = Pick<Key, 'workspace' | 'principal'> & {
  profile: string
  engine: Engine
}
export type SharedCommand = {
  [K in 'ask' | 'enqueue' | 'runNext']: { op: K; engine?: never; profile?: never } & Omit<
    Operations[K][0],
    'engine' | 'profile'
  >
}['ask' | 'enqueue' | 'runNext']

/** Owns one bridge for a verified multi-session agent. Always await close(). */
export interface SharedAcp {
  run<C extends SharedCommand>(command: C, signal?: AbortSignal, hooks?: Hooks): Promise<Operations[C['op']][1]>
  close(): Promise<void>
}

/** Privileged host API. Never forward untrusted requests directly. */
export class Harness {
  constructor(absoluteDatabasePath: string)
  runSession<S extends { readonly sessionId: string }>(
    turn: ExternalTurn,
    open: (resume: string | null) => Promise<S>,
    execute: (session: S, input: string) => Promise<string>,
  ): Promise<string>
  shareAcp(options: SharedOptions): SharedAcp
  run<C extends Command>(command: C, signal?: AbortSignal, hooks?: Hooks): Promise<Operations[C['op']][1]>
}
