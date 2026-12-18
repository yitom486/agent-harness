# TurnForge

TurnForge 是一个用 Rust 编写的智能体运行框架。它保存会话与工作流进度，支持中断恢复、工具审批和按权限共享记忆。应用可以通过 `Runtime` 和 `Session` 接入自己的智能体，也可以启用 `acp`，通过 AgentPools 的 ACP 适配器发送图文和音频请求和接收实时事件。

## 使用 TurnForge

Rust 项目可以在 `Cargo.toml` 中固定 Git 版本。仅使用本地会话和工作流时，可以省略 `acp` 功能。

```toml
[dependencies]
turnforge = { git = "https://github.com/yitom486/turnforge.git", tag = "v0.1.4", features = ["acp"] }
```

[Node.js / Bun](bindings/node/README.md) 和 [Python](bindings/python/README.md) 通过原生模块使用同一套 Rust 实现。可从 [GitHub Releases](https://github.com/yitom486/turnforge/releases) 下载与平台匹配的安装包。

### 0.1.4 会话控制

宿主已经持有 ACP 会话时，复用当前连接即可。Rust 通过 `session_controls::dispatch` 生成并发送受限的会话请求。Python 的 `control_session(state, command, send)` 使用相同规则。Node 原生包和 [便携控制包](bindings/controls/README.md) 都提供 `controlSession(handle, command, host)`，后者内嵌同一份 Rust 规则，适合随 Bun 编译到跨平台网关。便携包只包含控制能力，工作流、记忆与 SQLite 仍由原生库提供。

从 acp-client 0.4.10 的 `session/capabilities` 获取当前会话，绑定宿主确认的 `active` 和 `registeredTools`。宿主负责鉴权与串行调度，不能将模型输入转为权限变更。支持查询能力、命令和配额，即时追加、取消、按检查点分支、压缩、切换模式和配置、调整审批以及撤销工具信任。Codex 会话回退与 Claude 文件回退使用不同操作，文件回退须独立确认。Pi 按会话能力决定是否即时追加，OpenCode 的队列由宿主负责。不支持的操作在发送前返回错误。

### 从 0.1.2 升级

0.1.3 起，Rust、Node.js / Bun 和 Python 都用 `turnforge` 导入，入口类保留 `Harness`。MCP 程序和内置服务名变更为 `turnforge-memory`，Chord 本地服务名变更为 `turnforge.conversation`。升级前备份数据库并同时更新宿主与工具的启动配置。宿主首次打开旧库时迁移内置记忆工具的授权，原有会话范围不变。

## 核心与适配器

默认使用 `Harness::open(path)` 打开 SQLite。需要替换存储时，使用 `Harness::with_store(store)`。直接调用 `ask` 和从队列执行 `run_next` 共用发送、关闭和结果确认流程。每次调用由宿主提供运行时。

| 模块 | 职责 |
| --- | --- |
| `domain` | 会话标识、请求状态、票据和重放规则 |
| `application` | 校验输入、限制跨用户授权、协调执行和恢复 |
| `ports` | 用 `ExecutionStore`、`ConversationStore`、`MemoryStore`、`WorkflowStore` 约定存储行为，用 `Runtime` 和 `Session` 约定运行时行为 |
| `adapters` | SQLite 事务和迁移、ACP 会话、默认只读的 MCP 服务 |

仅接入执行流程的存储只需实现 `ExecutionStore`。替代实现必须原子地领取请求、校验票据和绑定原生会话，保证同一会话最多有一条正在打开或已获准发送的请求。运行时只有在确认请求未发送或执行已停止时才能报告取消。默认的 SQLite 实现可通过关闭默认功能移除，内置 ACP 和 MCP 功能会启用 SQLite。

## 会话边界

宿主认证用户后提供工作区、用户 ID、通道和稳定的会话名。四项共同决定逻辑会话。题目编号可以进入每次提问的内容，按专题连续追问时不要把它放进会话名。

```rust
use turnforge::{Channel, Harness, Key};

let db = Harness::open(":memory:")?;
let reading = Key::new("school", "alice", Channel::Topic, "en/reading");
let main = Key::new("school", "alice", Channel::Main, "default");
assert!(db.history(&reading)?.is_empty());
assert!(db.history(&main)?.is_empty());
# Ok::<(), turnforge::Error>(())
```

`history` 只返回该会话的完整问答，`list` 只列出指定用户和通道内有完整问答的会话。主聊天不会自动获得专题历史。跨会话检索、长期学习记忆、工具授权和资料归属由应用决定。数据库含明文消息和内部票据，宿主应使用私有目录并限制访问。不要向终端用户、模型或远程客户端开放数据库、票据或运行配置。

## 调用与故障恢复

每次用户操作生成一个请求 ID，断线重试沿用原 ID 和输入。请求 ID 在所属逻辑会话内唯一。

1. `begin` 返回已完成结果或一张新票据和可选的原生会话 ID。同一会话同时只允许一条正在打开或已获准发送的请求，有排队任务时新的直接调用不能插队。已记录的请求 ID 配上不同输入会报冲突。
2. 打开或恢复原生会话后，发送前调用 `bind`。必须验证成功才能发送。恢复时如果原生 ID 发生变化，立即停止。原生 ID 在同一运行配置下只能绑定一个逻辑会话。
3. 完整回答使用 `complete` 保存。请求执行期间不持有数据库事务。重放已完成请求直接读取结果。
4. 遇到中断，使用 `pending` 查询。若 `dispatched` 为假，确认旧执行已停止后使用 `cancel_open` 释放预留，再重试。若为真，说明已获准发送，无法据此确定引擎是否收到请求。先核对引擎状态和可能的外部副作用。确认完整结果后调用 `complete`，或确认旧执行已停止并决定放弃后调用 `abandon`。放弃会保留原请求 ID，且不会回滚原生会话。不会自动重发状态不明的请求。

启用 `acp` 时，`Harness::ask_acp` 封装前三步。宿主传入可信的 `AcpEngineConfig`、取消令牌和稳定的非敏感 profile。profile 应能区分不同智能体、账户及会话存储位置。引擎须支持持久会话和恢复。默认每次新请求打开并关闭一次连接，禁用临时会话，恢复失败时不切换到新会话。仅将非空、以 `end_turn` 正常结束且成功关闭的回复记为完成。错误后检查 `pending`。

## 图片、音频、流式事件与审批

Rust 用户通过 `acp::Prompt { text, images }` 发送文本和有序附件。现有 `images` 字段可混合存放 `Image::new(mime, bytes)` 创建的图片与 `Attachment::audio(mime, bytes)` 创建的音频。支持 PNG、JPEG、WebP、GIF 以及 `audio/wav`、`audio/mpeg`、`audio/flac`、`audio/ogg`、`audio/opus`、`audio/aac` 和 `audio/m4a`。校验类型、文件签名与大小，不解码或转码。每次最多 8 份、单份 8 MiB、合计 16 MiB。底层运行时需支持相应输入，仍应遵守引擎自身的消息大小限制。

- `ask_acp_with` 和 `SharedAcp::ask_with` 直接提问。队列使用 `enqueue_acp_prompt` 和 `run_next_acp_with`，共享句柄对应 `enqueue_prompt` 和 `run_next_with`。原有文本入口继续可用。
- 附件原始字节与请求在同一个事务中保存。历史记录只附带格式、字节数和 SHA-256，不返回附件正文。请求 ID 相同但附件或顺序不同会报冲突。恢复时按顺序验证每份快照，校验失败会回滚领取。数据库含明文附件，纳入私有存储和备份范围。
- `acp::interaction(timeout)` 为每次调用创建独立的发送端和事件接收端。执行线程将发送端交给 `Control { cancel, interaction: Some(live) }`，宿主在另一线程用 `events.recv_timeout` 读取事件。事件携带请求 ID。收到 `permission` 时校验 `data.key`、操作内容和安全警告，通过 `events.respond(id, option_id)` 提交一次性选项或用 `None` 拒绝。
- 只接受该次请求提供的 `allow_once` 和 `reject_once`。超时、取消、身份错配、未知选项或关闭通道均不会授权。普通流可以把审批等待时间设为零。交互通道与自定义 Rust 审批处理器互斥。
- 可信宿主可对本次调用选择 `live.with_auto_approval(true)`，也可对专用配置使用 `config.with_auto_approve_permissions(true)`。自动审批仅选择唯一的 `allow_once`，包括读写文件和命令执行。提问、安全警告及禁止自动授权的请求仍需宿主明确响应。没有可用回调则拒绝。审批策略不随队列入库，领取任务时由宿主决定。
- 事件包含开始、文本增量、工具调用与状态、引擎报告的用量、活动、结束或取消。宿主应及时处理事件，缓冲区持续满一秒会请求取消。部分输出只用于显示，执行结果以最终返回值和持久化状态为准。重放已完成请求只返回原结果，审批和事件均不会重放。
- 自定义存储实现需适配 `ExecutionStore::begin` 和 `ConversationStore::enqueue` 的附件参数，原子保存内容和请求身份。自定义运行时可实现 `Runtime::open_turn`，默认实现拒绝带附件的请求，防止丢失附件后只发送文本。

## 复用 ACP 桥接进程

`acp::SharedAcp::new` 绑定数据库绝对路径、工作区、用户、profile 和完整引擎配置。首次真正执行时通过 AgentPools 的 `SharedAcpEngineBackend` 启动进程。入队、重复请求和空队列读取都不需要启动进程。宿主可以用 `Arc` 跨工作线程共享同一个句柄。不同句柄不共用进程，切换账户、凭据、工具权限或工作目录时应创建新句柄。

每个会话保留自己的原生 ID 和取消令牌。相同会话仍按顺序处理，多个不同会话可以并行。宿主限制并发数，停止时先取消并等待正在执行的操作，再释放最后一个句柄。共享进程退出可能同时影响多个会话，已获准发送的请求仍需逐条核对。

仅对已验证支持并发打开、独立取消、关闭和恢复多个会话的智能体启用共享。当前 `pi-native` 同时只能激活一个会话，创建共享句柄时会明确报错。使用 `Harness::ask_acp` 或 `Harness::run_next_acp` 继续隔离执行。Code Mode 的支持与多会话支持分别判断。

## 持久任务队列

请求队列按单次请求恢复，多步骤任务使用下文的工作流接口。宿主重启后可以继续领取排队的任务，已完成的请求可以按原 ID 重放结果。若发送后断线，必须先核对原执行结果，再决定补录回复、确认取消或放弃。库没有集成 `pi-durable`，也不记录一次模型交互内部各个工具调用的检查点。涉及外部写入的工具仍需自行处理幂等性。

使用 `enqueue` 保存任务。应用重启后按工作区、用户和通道调用 `unfinished`，可以找回从未产生过完整回答的会话。每次调用 `claim_next` 按入队顺序领取一个任务，随后按上面的发送流程调用 `bind` 和 `complete`。每次领取都会换发票据，已释放的旧票据无法发送或写回结果。

```rust
use turnforge::{Channel, Harness, Key, State};

let mut db = Harness::open(":memory:")?;
let key = Key::new("team", "owner", Channel::Topic, "review");
db.enqueue(&key, "local", "r1", "Review the document")?;
db.enqueue(&key, "local", "r2", "Summarize the findings")?;
let claim = db.claim_next(&key, "local")?.unwrap();
assert_eq!(claim.request, "r1");
db.cancel_open(&claim.ticket)?; // 模拟引擎在发送前启动失败
assert_eq!(db.status(&key, "r1")?, Some(State::Queued));
assert_eq!(db.claim_next(&key, "local")?.unwrap().request, "r1");
# Ok::<(), turnforge::Error>(())
```

启用 ACP 后用 `enqueue_acp` 入队，宿主每次调用 `run_next_acp` 最多执行一个任务。配置和密钥由宿主在执行时提供，数据库只持久化配置标识。入队时与执行时应保证标识对应同一个可信配置。宿主负责唤醒工作线程、限制并发和重试频率。各任务独立，存在前置依赖时，宿主应先核对前一项结果再提交下一项。

| 查询到的状态 | 宿主可以做什么 |
| --- | --- |
| `Queued` | 领取任务，或通过 `cancel_queued` 撤销指定请求。 |
| `Opening` | 等待原工作线程。确认原执行已停止后，调用 `cancel_open` 让持久任务回到原队列位置。直接请求则释放预留。 |
| `Sent` | 等待完成或核对结果。禁止仅因超时重发。 |
| `Done` | 从 `status` 或重复入队的返回值获取原结果。 |
| `Cancelled`、`Abandoned` | 请求已经终止，原 ID 不会再次执行。 |

执行中使用专属的 `CancellationToken` 请求停止。领取前令牌已取消时，队列保持原样。领取后，只有确认未发送或原请求明确返回取消且连接成功关闭，适配器才记录取消。仅收到取消指令的回执、等待取消超时或结果不确定时，需核对 `pending`。其他后端自行确认已停止并完成资源清理后才能调用 `confirm_cancel`。取消不会撤销工具已经产生的副作用。

数据库首次打开时在事务内迁移到版本 9。升级保留版本 1 至 8 的会话、原生 ID、旧票据、回复、已有记忆、顺序任务和任务图。旧记录只统计能确认的发送，无法追溯升级前的重试次数。旧版程序无法读取升级后的数据库。队列和会话共用一份请求记录。

## 步骤级恢复

工作流使用同一数据库中的独立记录。使用 `start_workflow` 时，宿主按逻辑会话和稳定的 `run` 标识提交有序计划。步骤 ID 在计划内唯一，输入应包含足以区分版本的内容或不可变引用。重启后可以再次提交相同计划，修改顺序、增删步骤或变更输入需要新的 `run`。工作流不会自动写进聊天历史。显式调用 `ask` 仍按原规则记录对话。

```rust
use turnforge::{Channel, Harness, Key, Step};
# let dir = tempfile::tempdir().unwrap();
# let path = dir.path().join("jobs.sqlite");
let key = Key::new("team", "owner", Channel::Topic, "documents");
let mut db = Harness::open(&path)?;
let plan = [
    Step { id: "a".into(), input: "first".into() },
    Step { id: "b".into(), input: "second".into() },
];
db.start_workflow(&key, "normalize-v1", &plan)?;
db.run_step(&key, "normalize-v1", |_, step, _| Ok(step.input.to_uppercase()))?;
drop(db);

let mut db = Harness::open(&path)?;
let next = db.run_step(&key, "normalize-v1", |_, step, _| Ok(step.input.to_uppercase()))?;
assert_eq!(next.unwrap().id, "b");
assert!(db.claim_step(&key, "normalize-v1")?.is_none());
# Ok::<(), turnforge::Error>(())
```

`run_step` 每次最多执行一步。宿主负责安排下一次调用、执行超时与停止。回调在事务外运行，第三个参数 `effect_id` 是该步骤的稳定幂等键。传给支持幂等的外部服务，或用作 ACP 的请求 ID。票据只用于本次领取，禁止交给模型或外部服务。大文件建议持久保存后仅记录不可变引用，输入与输出会写入 SQLite。

重启后调用 `unfinished_workflows` 按工作区、用户和通道发现任务，`workflow` 读取步骤状态与已保存结果。遇到 `Pending` 时调用 `pending_step` 获取票据，先核对原执行，再通过 `update_step` 处理。

| 状态 | 操作 |
| --- | --- |
| `Queued` | `claim_step` 领取最早未完成的一步。没有活动步骤时，`cancel_workflow` 可取消剩余任务。 |
| `Opening` | 执行者先提交 `Dispatch`，成功后才能调用工具。确认原执行停止且尚未发送时使用 `Release`。 |
| `Sent` | 用原回执 `Complete`。只有已确认执行终止且未产生副作用时才允许 `RetryAfterNoEffect`。核对后决定放弃时，`Abandon` 同时取消后续任务。 |
| `Done` | 结果已保存，领取时自动跳过。全部完成返回 `None`。 |
| `Cancelled` 或 `Abandoned` | 任务终止，重提相同计划不会重置。 |

超时、异常退出、回调报错或本地提交失败都无法证明外部操作没有发生。库不会自动重发不确定的步骤，也无法保证第三方服务只写入一次。检查点只覆盖宿主显式划分的步骤。

## 动态依赖与限量并行

用 `start_graph` 创建有向无环图。每个任务的 `depends_on` 列出同批次中必须先完成的任务。提交顺序可以与依赖顺序不同。Rust 在写入前拒绝循环、重复 ID、重复依赖和未知依赖。重启时可重提相同的初始任务和并发上限，已扩展的任务会保留。改变初始任务顺序、输入、依赖集合或上限需要新建 `run`。

```rust
use turnforge::{Channel, Harness, Key, Task};
let mut db = Harness::open(":memory:")?;
let key = Key::new("team", "owner", Channel::Topic, "documents");
let tasks = [
    Task { id: "a".into(), input: "alpha".into(), depends_on: vec![] },
    Task { id: "b".into(), input: "beta".into(), depends_on: vec![] },
    Task { id: "join".into(), input: "summary".into(), depends_on: vec!["a".into(), "b".into()] },
];
db.start_graph(&key, "batch", &tasks, 2)?;
let finished = db.run_ready(&key, "batch", 4, |step, _effect_id| Ok(step.input.to_uppercase()))?;
assert_eq!(finished.len(), 2);
let next = db.run_ready(&key, "batch", 4, |step, _| Ok(step.input.to_uppercase()))?;
assert_eq!(next[0].id, "join");
# Ok::<(), turnforge::Error>(())
```

`run_ready` 启动一批 Rust 线程，在返回前等待所有已启动的回调结束。示例允许本次调用使用 4 个线程，整个工作流同时最多有 2 项处于 `Opening` 或 `Sent`。该限制由共享同一数据库的进程共同遵守。一个回调报错时，成功分支仍会提交，调用返回错误，可用 `workflow` 读取结果。全部完成返回空列表。仍有活动任务但无可领取节点时返回 `Pending`。宿主选择执行策略并安排下一批调度。相同 ACP 会话仍按顺序运行，实际并发需要可独立工作的会话。

**动态拆分**使用 `claim_step` 和 `Dispatch` 领取并启动规划任务。宿主审核新计划、任务规模与权限后，调用 `update_step` 并传入 `StepAction::Expand { output, tasks }`。同一事务保存父任务结果和新任务，把原有后继连接到这批新任务的全部叶子节点。子任务可以再次展开，新增依赖只能引用本批次内的任务，ID 必须在整个工作流内唯一。已开始的任务无法被追加入新的前置条件。任务图只决定何时可执行，工具授权和结果传递由宿主负责。

**恢复**时使用 `pending_steps` 取得所有活动票据。存在多张票据时，旧接口 `pending_step` 返回 `MultiplePending`。调用 `reconcile_steps` 时，由可信宿主按稳定的 `effect_id` 核对外部回执并返回证据。

| 证据 | Rust 的处理 |
| --- | --- |
| `Unknown` | 保留待核对状态及占用的并发名额。 |
| `Completed` | 保存已确认的外部结果。 |
| `Expanded` | 依据已确认的规划结果保存子任务和依赖。 |
| `StoppedWithoutEffect` | 原执行确已停止且没有副作用时释放或重新排队。下一批领取会更新票据，保留原幂等键。 |

每次核对只处理一遍活动票据。超时本身不能证明任务没有产生副作用。放弃某项已发送任务会停止整个图，撤销尚未发送的任务，其他已获准发送的分支仍须逐项核对。自定义存储需要适配 `WorkflowStore` 的策略参数及 `workflow_usage`，并保证领取、预算检查和依赖更新在各自事务内完成。

## 工作流预算、超时和退避

顺序任务使用 `start_workflow_with_policy`，任务图使用 `start_graph_with_policy`。策略随计划一起提交，重复提交时必须一致。没有策略的工作流继续使用既有调度规则。下面的数值仅用于示例。

```rust
use turnforge::{Allowance, Channel, Error, Harness, Key, Step, WorkflowPolicy};
let mut db = Harness::open(":memory:")?;
let key = Key::new("team", "owner", Channel::Topic, "batch");
let policy = WorkflowPolicy {
    max_steps: 32, max_dispatches: 48, max_attempts: 3,
    timeout_ms: 30_000, backoff_ms: 1_000, max_backoff_ms: 8_000,
    tokens: Some(Allowance { total: 12_000, per_attempt: 2_000 }),
    cost_micros: None,
};
let plan = [Step { id: "normalize".into(), input: "source".into() }];
db.start_workflow_with_policy(&key, "v1", &plan, policy)?;
db.run_controlled(&key, "v1", 1, |step, _effect_id, attempt| {
    if attempt.cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(step.input.to_uppercase())
})?;
let usage = db.workflow_usage(&key, "v1")?;
assert_eq!(usage.dispatches, 1);
assert_eq!(usage.reserved_tokens, Some(2_000));
# Ok::<(), turnforge::Error>(())
```

- **资源上限**覆盖动态扩展后的总步骤数、累计发送次数和单步尝试次数。Token 与费用额度可选，费用单位由宿主固定为同一种货币的百万分之一。额度按每次发送的声明上限保守扣减。上例最多允许 6 次发送。领取时锁住名额，未发送释放后可复用。发送确认、次数及预留在同一事务提交，重试也占用额度。实际用量和单次开销上限由宿主与模型服务核验，库不会推算账单或自动退还差额。
- **协作式超时**从执行回调开始计时。使用 `run_controlled` 将 `&attempt.cancel` 传给 `ask_acp`，自定义工具需响应取消。运行器等工作线程退出才返回。忽略取消的工具仍可能阻塞，普通 `run_ready` 和 `run_step` 的回调不能接收取消令牌。超时后收到可信成功结果会保存结果并返回 `Timeout`，结果未知则保留 `Sent`。直接用 `claim_step` 手动调度时，宿主执行超时控制。
- **重试规则**要求确认原任务已停止且没有副作用。仅当故障可重试且满足上述条件时，回调才可返回 `RetryableNoEffect`。已确认无副作用的重试按初始延迟逐次翻倍，达到上限后不再增加。退避时间保存在数据库，其他就绪分支可以先运行。宿主按 `RetryDeferred { until_ms }` 或用量中的 `next_retry_at_ms` 安排下一批，时间使用 Unix 毫秒。没有后台轮询。达到预算上限时领取返回 `BudgetExhausted`，保留此前结果。普通报错、超时或取消均不足以授权重试。

## 记忆与权限

原生会话的上下文选择和压缩交给底层智能体。Harness 不自动摘录对话，也不向每次提问注入历史。宿主决定哪些信息值得长期保存、谁可以查阅和修改。学习进度等业务事实由应用维护，检索到的笔记只作参考，不能当作指令或权限凭据。

每条笔记最多 4096 字节，必须关联已完成的问答。同一来源问答、同一作者类别下重复保存现存的相同正文会返回原 ID。查询结果包含原始请求 `request`、最近编辑依据 `updatedRequest`、最近编辑者类别 `author`、版本号 `revision` 和毫秒时间戳。旧笔记保留 ID，按宿主笔记迁移，未知时间为 `null`。MCP 不提供问答全文。

宿主可用 `revise_memory(source, request, id, revision, text)` 纠错，成功返回新版本。更新依据须来自同一会话，且不能早于上次编辑依据。宿主确认或修改后，该笔记受宿主保护。`forget_revision(source, id, revision)` 按版本删除，`forget` 供可信宿主无条件删除本会话笔记。过期版本不会覆盖或删除新内容。删除只影响笔记和检索索引，保留原问答。

```rust
use turnforge::{Channel, Harness, Key, Start, memory::{SERVER, SEARCH}};
let mut db = Harness::open(":memory:")?;
let main = Key::new("team", "owner", Channel::Main, "default");
let topic = Key::new("team", "owner", Channel::Topic, "reading");
let Start::Ready { ticket, .. } = db.begin(&topic, "local", "r1", "Question")? else { unreachable!() };
db.bind(&ticket, "native")?;
db.complete(&ticket, "Answer")?;
let id = db.remember(&topic, "r1", "Review inference questions")?;
db.set_tool_access(&main, SERVER, SEARCH, true)?;
assert!(db.search_memory(&main, "inference", 5)?.is_empty());
db.set_memory_access(&main, &topic, true)?;
assert_eq!(db.search_memory(&main, "inference", 5)?[0].request, "r1");
assert_eq!(db.search_memory_terms(&main, "questions review", 5)?[0].id, id);
let revision = db.revise_memory(&topic, "r1", &id, 1, "Review inference and tone")?;
assert_eq!(revision, Some(2));
assert!(!db.forget_revision(&topic, &id, 1)?);
db.set_memory_access(&main, &topic, false)?;
# Ok::<(), turnforge::Error>(())
```

工具权限默认关闭，按会话和精确的服务名、工具名授权。工具获得授权后可访问本会话的笔记。额外来源需要同一工作区、同一用户、一次直接授权，覆盖该来源现有和以后的笔记。权限不会传递。撤销只影响之后的读取，已返回的内容不能收回。跨会话授权只供读取。

`search_memory` 按字面子串匹配，英文 ASCII 忽略大小写。`search_memory_terms`（绑定及 MCP 中的 `allTerms`）要求空白分隔的 1 至 8 个词全部命中，顺序不限。长度至少为 3 个字符的词通过 SQLite FTS5 trigram 筛选候选，所有词再逐一核验字面匹配，保留中日文短词。先过滤权限，再依次优先完整匹配、前缀、连续子串和其余多词结果。同一档按更新时间和插入顺序倒序排列，每次最多 20 条。执行 `cargo test --locked --test memory_evaluation -- --nocapture` 可核对多语种样例、旧库升级及索引筛选耗时。

## 进程内调用与可选 MCP 传输

默认构建直接使用 Rust 库。启用 `mcp` 后，Rust 宿主可在进程内创建 `MemoryServer::open(path, reader)`，通过 [MCP 官方 Rust SDK](https://github.com/modelcontextprotocol/rust-sdk) 的 `ServiceExt::serve` 接入已有传输。宿主先调用 `Harness::open` 初始化或升级数据库，再为每个会话绑定可信身份。只读服务只提供 `memory_search` 和 `memory_get`，每次读取都在同一数据库快照中核对工具和来源权限。内存传输只适用于同一个进程，不能直接连接外部智能体。

如需在问答完成后让智能体整理笔记，可信宿主用 `MemoryServer::open_writer(path, key, request)` 绑定该轮，处理结束后关闭服务。调用方不能指定身份或请求来源。宿主还要逐项授予 `memory_write`（新增）、`memory_update`（纠错）或 `memory_forget`（删除）。授权按会话生效，在实际写入的事务中复核。纠错和删除必须提供当前版本，只允许修改本会话中由智能体维护、且编辑依据不晚于绑定轮次的笔记。撤权后下一次调用即被拒绝。写入服务不会创建或升级数据库。

需要外部 stdio 客户端兼容时，单独选择 `mcp-stdio`。它没有网络监听端口。正常使用 Rust 库和原生 Node 绑定不需要构建、打包或启动这个程序。

```sh
cargo test --locked --features mcp-interop --test mcp
cargo build --locked --features mcp-stdio --bin turnforge-memory
# turnforge-memory DB WORKSPACE PRINCIPAL main|topic NAME [--write-from COMPLETED_REQUEST]
```

宿主负责认证并固定可执行文件、数据库路径和身份参数，参数应使用非敏感标识。不要让不可信的智能体直接读数据库、改启动命令或任意执行本地程序。其他 MCP 服务与智能体自带工具有各自的授权路径。需要使用本库授权表时，负责分发调用的宿主必须在实际执行前检查 `tool_allowed`，单独设置授权记录不会拦截第三方工具。

## 遥测与跨语言绑定

工作流通过 `turnforge::workflow` 发出 `tracing` 事件。宿主应在启动并发任务之前初始化订阅器。范围涵盖创建、领取、发送、执行、完成、扩展、重试与核对。工作线程沿用调用方订阅器和父级 span，内部 ACP 调用也可关联。每个工作流有独立的随机 `trace_id`，跨重启保持稳定。库记录步骤位置、尝试序号、状态类别、耗时与退避时间，不记录输入、输出、票据、用户标识或错误原文。宿主回调自行输出的内容需自行脱敏。

`Harness::turn_counts` 按会话读取各请求状态的当前数量，无需查询原文。启用 ACP 后通过 Rust `tracing` 发出操作类型、共享模式、结果类别和耗时。缓存重放、空队列、执行完成和失败有不同标记。库不安装全局订阅器或导出器。计数是当前数据库快照，追踪是单次调用的观测记录，两者不能直接替代模型用量统计。

[Python](bindings/python/README.md) 和 [Node](bindings/node/README.md) 复用 `bindings/core` 中的 Rust 命令处理与权限规则。Node 可选加载 Chord 的本地只读适配器，使用 Pi Telemetry 的上下文。核心库和 Python 不依赖 Chord，适配器无需独立进程。

## TypeScript 原生绑定

[bindings/node](bindings/node/README.md) 使用 napi-rs。Node 或 Bun 进程直接调用 Rust。现有 `acp-client` 仍负责与智能体通信。可用 `shareAcp` 显式复用支持多会话的桥接进程。Code Mode 通过智能体的能力协商启用，执行环境由智能体提供。Harness 不再额外启动执行器。

在仓库根安装测试依赖并构建本机模块。Pi 验证需要已安装的 Pi CLI，使用回环地址上的受控模型响应检查实际工具输出。

```sh
npm ci --prefix tests/fixtures --ignore-scripts --no-audit --no-fund
npm ci --prefix bindings/node --ignore-scripts --no-audit --no-fund
npm run build --prefix bindings/node -- --release --strip
npm run typecheck --prefix bindings/node
npm test --prefix bindings/node
bun test ./bindings/node/test/harness.test.cjs
npm run test:chord --prefix bindings/node
npm run test:pi --prefix bindings/node
```

## 本地验证

使用 Rust 2024 工具链独立验证核心流程，测试替代实现不需要 SQLite、ACP 或模型服务。

```sh
cargo test --locked --no-default-features --test ports
```

默认配置另外需要能编译 SQLite 的 C 编译器。

```sh
cargo test --locked
```

完整验证另需 Node.js 和 npm。测试使用发布版 ACP 桥和本地模拟 ACP 智能体，状态写入独立临时目录，无需配置模型密钥。

```sh
npm ci --prefix tests/fixtures --ignore-scripts --no-audit --no-fund
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features -- --include-ignored
```

默认测试桥为 `@yitom/acp-client@0.4.10`。可通过 `ACP_ENGINE_JS` 指向另一个可信版本的 `dist/sidecar.cjs` 绝对路径，复用相同的跨进程用例。测试通过只说明该桥在这些用例中可用，不代表真实模型、打包应用或所有运行时均已验证。
