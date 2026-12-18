# TurnForge for Node.js and Bun

从 [GitHub Releases](https://github.com/yitom486/turnforge/releases) 下载对应平台的安装包。Linux x86_64 用户可执行 `npm install ./turnforge-0.1.3-node-linux-x64-gnu.tgz`。

这是可信宿主使用的原生模块。Node 和 Bun 通过 Node-API 加载 Rust 动态库。读取历史、队列、记忆与权限不启动子进程。运行智能体时使用宿主指定的 ACP 桥。模块不自带 Node、智能体、ACP 桥或独立的 Code Mode 服务。当前只制作本机构建包，需要与宿主平台和架构匹配。

```ts
import { Harness, type Key } from 'turnforge'
const db = new Harness('/absolute/private/harness.sqlite')
const key: Key = { workspace: 'team', principal: 'owner', channel: 'topic', name: 'reading' }
const history = await db.run({ op: 'history', key })
```

`run` 使用异步原生任务，每个调用打开同一个文件数据库的独立连接。宿主控制并发数。执行 `ask` 或 `runNext` 时可传入第二个参数 `AbortSignal`，等待 Promise 结束后再根据 `status` 和 `pending` 处理未决结果。已经完成的短数据库操作不会被撤销。

```ts
const reply = await db.run({
  op: 'ask', key, request: 'turn-1', input: 'Review this paragraph', profile: 'personal-pi',
  engine: {
    cwd: '/absolute/work',
    program: 'node',
    args: ['/absolute/path/to/sidecar.cjs'],
    engineRuntime: 'pi-native',
    codeMode: 'on',
  },
})
```

`codeMode` 向支持该扩展的智能体请求程序化工具调用。未声明支持能力时，测试使用的 ACP 桥保留原生工具模式。智能体负责执行环境及工具权限。配置值本身不能证明代码已执行。

自动审批默认关闭。仅在可信工作区由宿主启用，普通工具请求会自动选取唯一的 `allow_once`，包括执行命令和文件写入。提问、安全警告和必须人工审批的请求仍交给回调，无回调时拒绝。权限不会写入队列，执行 `runNext` 时需单独指定。 将下面的配置作为第三个参数复用于授权范围内的调用。命令中的 `engine.autoApprovePermissions` 仍被拒绝。

```ts
const hooks = { autoApprovePermissions: true, onPermission: askUser }
await db.run(command, signal, hooks)
```

### 保留已有 SDK 会话

`db.runSession({ key, profile, request, input }, open, execute)` 适用于已有 `AcpClient` 的宿主，当前入口仅接受文本。宿主负责连接、会话、订阅、超时和取消。

- `open(resume)` 返回带有 `sessionId` 的活跃句柄。首次传入 `null`，有原会话 ID 时应复用该句柄或严格恢复。此阶段禁止发送提示。绑定失败会释放预留。
- `execute(session, input)` 收到原始 SDK 句柄。宿主可以订阅事件、调用 `prompt`，并在运行时支持的情况下用 `steer` 追加指令。仅在拿到最终回复后返回非空字符串。SDK 返回错误时应抛出异常。此路径由宿主配置 SDK 权限，追加内容不单独写入账本。
- 已完成的相同请求直接返回结果。发送后抛错将保留未决记录，先核对 `pending` 和外部回执，再调用 `recover`。不同运行时、账户或存储目录使用独立的 `profile`。

### 图片、音频、流式事件与审批

`ask` 和 `enqueue` 接受 `audio` 数组，格式与 `images` 相同，每项包含 MIME 类型 `mimeType` 和标准 Base64 `data`。先发图片，再发音频。共用 8 份、单份 8 MiB、合计 16 MiB 的限制。历史只返回附件摘要，原始字节以明文存储。音频需要底层智能体支持。

`ask` 和 `enqueue` 支持 `images` 数组，正文使用不带 data URL 前缀的标准 Base64。只发图片时设置 `input: ''`。每次 `ask` 或 `runNext` 可以在第三个参数提交独立的回调，共享句柄使用相同接口。

```ts
const reply = await db.run(
  { op: 'ask', key, profile, engine, request: 'page-1', input: '请解释本页',
    images: [{ mimeType: 'image/png', data: pngBase64 }] },
  signal,
  {
    onEvent(event) {
      if (event.kind === 'text_delta') renderText(event.text)
    },
    async onPermission(challenge) {
      const optionId = await askUser(challenge)
      return challenge.options.find(o => o.optionId === optionId)?.optionId ?? null
    },
    permissionTimeoutMs: 30000,
  },
)
```

`askUser` 由可信宿主实现，展示会话、具体操作、风险提示和可选操作。默认等待 30 秒，不能超过本次提示剩余期限。未注册审批回调时默认拒绝。返回空值、未提供的选项或超时均不放行。回调只对当前调用有效。事件处理应简短，最终结果以 `run` 和 `status` 为准。不要将未审核的事件内容作为指令执行。

宿主通过 `remember` 保存笔记，用 `searchMemory`（可选 `allTerms`）和 `getMemory` 查询。结果中的 `author` 表示最近编辑者类别，`request` 和 `updatedRequest` 指向原始和最近编辑依据。纠错调用 `reviseMemory`，传入 `key`、已完成的 `request`、`id`、`revision` 和 `text`。按版本删除调用 `forgetRevision`，传入 `key`、`id` 和 `revision`。版本过期时纠错返回空值，删除返回假。宿主命令不可直接交给智能体，受限写入见[记忆与权限](../../README.md#记忆与权限)。

应用认证用户后构造命令，按租户限制数据库路径、身份、工具、引擎配置和恢复票据。不要把整个 `run` 暴露给模型、浏览器或远程调用方。向模型暴露记忆时，由宿主注册受限的只读工具，调用 `searchMemory` 和 `getMemory`，绑定可信身份。只有宿主可以修改权限。

## 共享多会话连接

已验证智能体支持多会话时，按固定身份和配置创建一个句柄，多次调用期间保留该句柄。默认的 `db.run` 仍按请求隔离，适合 `pi-native` 等仅支持单个活跃会话的运行时。

```ts
const bridge = db.shareAcp({
  workspace: key.workspace,
  principal: key.principal,
  profile: 'local-account',
  engine: multiSessionEngine,
})
try {
  const first = await bridge.run({ op: 'ask', key, request: 'a', input: 'First question' })
  await bridge.run({ op: 'enqueue', key, request: 'b', input: 'Follow-up' })
  const next = await bridge.run({ op: 'runNext', key })
} finally {
  await bridge.close()
}
```

宿主负责限制并发数。每个操作可以传入独立的 `AbortSignal`。调用 `close()` 后立即拒绝新任务，取消执行中的调用，等它们结束后释放进程。多次关闭返回同一个 Promise。已入队但未领取的任务保留在 SQLite 中。使用 `db.run` 查询状态、处理未决请求和管理权限。引擎配置由句柄固定，每次调用不能另传 profile 或 engine。跨用户、跨工作区的调用会被拒绝。不要让权限不同的工具配置使用同一个句柄。

## 计数和 Chord

`db.run({ op: 'turnCounts', key })` 读取该会话当前各状态的请求数量，无需安装 Chord。重复读取已完成请求不增加计数。

可选入口 `turnforge/chord.mjs` 使用 `@earendil-works/chord@1.10.0`。为每个可信会话创建独立本地宿主。装载时固定读者身份，只对宿主开放统计和经授权的记忆查询。请求发起者无法通过方法参数更换读者。不要把同一个本地宿主交给不同用户，或在热重载时将它改绑到另一用户。

```ts
import { createHost } from '@earendil-works/chord'
import { BACKGROUND_CONTEXT } from '@earendil-works/chord/context'
import { Conversation, conversationFacet } from 'turnforge/chord.mjs'

const host = createHost({ onError: reportError })
const ctx = BACKGROUND_CONTEXT
try {
  await host.load([{ name: '@app/reader', facet: conversationFacet(db, key) }], ctx)
  const ref = await host.get(Conversation, {}, ctx)
  try {
    const counts = await ref.counts({}, ctx)
    // 调用方需预先授予 memory_search 及必要的跨会话来源权限
    const notes = await ref.search({ query: '推理', limit: 5 }, ctx)
  } finally {
    ref.release()
  }
} finally {
  await host.close(ctx)
}
```

通过 Chord 的 Context 传递取消信号和 Pi Telemetry 上下文。默认上下文不导出追踪。适配器使用固定操作名，不把检索词、记忆和身份写进追踪属性。宿主自行配置的其他拦截器和导出器需单独审核。

## 工作流恢复

通过可信宿主的 `db.run` 执行[步骤级恢复](../../README.md#步骤级恢复)。每次只领取一步。下面的 `execute` 由宿主提供，返回非空字符串，使用 `effectId` 去重。

```ts
const job = { key, run: 'normalize-v1' }
await db.run({ op: 'startWorkflow', ...job, steps })
const claim = await db.run({ op: 'claimStep', ...job })
if (claim) {
  const update = { op: 'updateStep' as const, ...job, ticket: claim.ticket }
  await db.run({ ...update, action: 'dispatch' })
  const output = await execute(claim.step, claim.effectId)
  await db.run({ ...update, action: { complete: { output } } })
}
```

重启后通过 `unfinishedWorkflows`、`workflow` 和 `pendingStep` 核对进度。如果步骤只调用一次 ACP 且使用 `effectId` 作为 `request`，可以先查该会话的 `status`，用已经完成的原回复补录结果。不要在异常处理里自动释放或重发。

## 动态任务图

`db.run` 使用 Rust 的[依赖检查和并发限制](../../README.md#动态依赖与限量并行)。下面的初始计划只有一项规划任务和一项汇总任务。宿主确认规划结果后，用一次写入补上两条并行分支。

```ts
const scope = { key, run: 'batch' }
const tasks = [
  { id: 'plan', input: 'source', dependsOn: [] },
  { id: 'join', input: 'summary', dependsOn: ['plan'] },
]
await db.run({ op: 'startGraph', ...scope, tasks, parallelism: 2 })
const claim = await db.run({ op: 'claimStep', ...scope })
if (claim?.step.id === 'plan') {
  const update = { op: 'updateStep' as const, ...scope, ticket: claim.ticket }
  await db.run({ ...update, action: 'dispatch' })
  const children = ['a', 'b'].map(id => ({ id, input: id, dependsOn: [] }))
  await db.run({ ...update, action: { expand: { output: 'two parts', tasks: children } } })
} else if (claim) {
  await db.run({ op: 'updateStep', ...scope, ticket: claim.ticket, action: 'release' })
}
```

示例演示新任务。重启后先用 `pendingSteps` 检查所有活动票据。领取到其他步骤时必须按其 ID 分派或在发送前释放票据。

## 执行策略

`startWorkflow` 和 `startGraph` 可携带同一份 [policy](../../README.md#工作流预算超时和退避)。必填字段是 `maxSteps`、`maxDispatches`、`maxAttempts`、`timeoutMs`、`backoffMs`、`maxBackoffMs`。可选的 `tokens` 和 `costMicros` 各包含 `total` 与 `perAttempt`。重启后以相同参数重新打开计划。

用 `workflowUsage` 加 `key` 和 `run` 查询已预留额度及 `nextRetryAtMs`。手动调用 `claimStep` 时，宿主按返回的 `policy.timeoutMs` 管理工具取消和资源回收。超时只能触发核对，不能直接发送 `retryAfterNoEffect`。预留额度与模型服务实际用量需分别核对。
