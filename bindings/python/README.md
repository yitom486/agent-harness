# TurnForge for Python

从 [GitHub Releases](https://github.com/yitom486/turnforge/releases) 下载匹配平台的 wheel，运行 `python -m pip install ./turnforge-0.1.3-*.whl`。

使用 PyO3 和 maturin，最低 Python 3.10。Rust 和 Python 模块共同打包为 wheel，SQLite、会话权限与任务管理均在进程内执行。只有调用智能体时，才需要额外准备 ACP 桥和智能体程序。

```python
from pathlib import Path
from turnforge import Harness

db = Harness(Path.cwd() / "private.sqlite")
key = {"workspace": "team", "principal": "owner", "channel": "topic", "name": "reading"}
counts = db.run({"op": "turnCounts", "key": key})
```

`run` 使用同步调用，在 Rust 工作期间释放 GIL。Python 和 Node 使用相同的命令结构和数据库。可信宿主负责身份、数据库路径、引擎参数和恢复票据。禁止直接转发外部命令。取消由调用方创建 `Cancellation()`，传给 `run(command, token)`，在另一线程调用 `token.cancel()`，随后等待原调用结束。已经提交的数据库操作不会回滚。

自动审批默认关闭。仅在可信工作区由宿主启用，普通工具请求会自动选取唯一的 `allow_once`，包括执行命令和文件写入。提问、安全警告和必须人工审批的请求仍交给回调，无回调时拒绝。权限不会写入队列，执行 `runNext` 时需单独指定。 调用示例为 `db.run(command, auto_approve_permissions=True, on_permission=ask_user)`。

### 保留已有 SDK 会话

`db.run_session(turn, open_session, execute)` 接收包含 `key`、`profile`、`request` 和 `input` 的文本请求。宿主的 `open_session(resume)` 按原始会话 ID 恢复或在首次调用时新建，返回含 `session_id` 的句柄。只有绑定后调用的 `execute(session, input)` 才可发送请求，并需返回最终回复字符串。回调由宿主负责超时、取消和资源释放。已完成的相同请求直接重放，发送后抛错则保留未决记录供核对。

### 图片、音频、流式事件与审批

`ask` 和 `enqueue` 接受 `audio` 数组，格式与 `images` 相同，每项包含 MIME 类型 `mimeType` 和标准 Base64 `data`。先发图片，再发音频。共用 8 份、单份 8 MiB、合计 16 MiB 的限制。历史只返回附件摘要，原始字节以明文存储。音频需要底层智能体支持。

```python
result = db.run(
    {"op": "ask", "key": key, "profile": profile, "engine": engine,
     "request": "page-1", "input": "请解释本页",
     "images": [{"mimeType": "image/png", "data": png_base64}]},
    on_event=render_event,
    on_permission=ask_user,
    permission_timeout_ms=30000,
)
```

`images` 接受标准 Base64，不带 data URL 前缀。`enqueue` 同样支持图片，实时回调在领取时传给 `runNext`。共享句柄支持相同参数。同步回调在调用线程执行。宿主提供的 `ask_user` 应按当前会话展示操作与风险提示，返回本次选项 ID 或 `None`。默认模式下无审批回调、超时或无效回复都不会授权。Rust 的审批超时不强行打断正在运行的 Python 函数，回调应自行设置等待上限。请在回调返回后关闭共享句柄。

宿主通过 `remember` 保存笔记，用 `searchMemory`（可选 `allTerms`）和 `getMemory` 查询。结果中的 `author` 表示最近编辑者类别，`request` 和 `updatedRequest` 指向原始和最近编辑依据。纠错调用 `reviseMemory`，传入 `key`、已完成的 `request`、`id`、`revision` 和 `text`。按版本删除调用 `forgetRevision`，传入 `key`、`id` 和 `revision`。版本过期时纠错返回空值，删除返回假。宿主命令不可直接交给智能体，受限写入见[记忆与权限](../../README.md#记忆与权限)。

已确认支持多个原生会话的智能体可用 `with db.share_acp(options) as bridge`。options 固定 workspace、principal、profile 和 engine。bridge 支持 ask、enqueue、runNext，不再接收 profile 或 engine。退出上下文时会拒绝新调用、取消并等待在途请求、释放桥接进程。Pi Native 使用普通的 `db.run`。

在仓库根目录构建，测试前先安装 tests/fixtures 的依赖。跨语言测试还需先构建 Node 原生模块。

```sh
uvx maturin build --release --locked --manifest-path bindings/python/Cargo.toml --out target/wheels
uv venv target/check-python
uv pip install --python target/check-python/bin/python target/wheels/turnforge-*.whl
target/check-python/bin/python -I -m unittest discover -v -s bindings/python/tests
```

## 工作流恢复

Python 和 Node 共用[步骤检查点](../../README.md#步骤级恢复)。可信宿主提交计划，再逐步执行。下面的 `execute` 由宿主提供，返回非空字符串，使用 `effectId` 去重。

```python
job = {"key": key, "run": "normalize-v1"}
db.run(dict(job, op="startWorkflow", steps=steps))
claim = db.run(dict(job, op="claimStep"))
if claim:
    update = dict(job, op="updateStep", ticket=claim["ticket"])
    db.run(dict(update, action="dispatch"))
    output = execute(claim["step"], claim["effectId"])
    db.run(dict(update, action={"complete": {"output": output}}))
```

重启后使用 `unfinishedWorkflows` 发现任务，通过 `workflow` 查询结果。若存在活动步骤，使用 `pendingStep` 核对票据和外部回执。禁止在异常处理里自动重发。

## 多进程恢复压力测试

安装当前版本的 wheel 后，可从仓库根目录单独运行。脚本只使用临时目录，不调用模型。

```sh
target/check-python/bin/python -I bindings/python/tests/stress_workflow.py
```

四个进程竞争同一条 1,000 步顺序工作流。脚本在领取后、发送授权提交后和外部写入后三个位置分别终止一个测试进程。父进程确认退出，核对独立文件回执，按结果释放、重试或补录。最后逐步校验输出、幂等标识和 SQLite 完整性。此测试覆盖宿主按回执恢复的流程，外部工具需要提供自己的可核对记录。

## 动态任务图

`db.run` 使用 Rust 的[依赖检查和并发限制](../../README.md#动态依赖与限量并行)。下面的两个工作进程可以分别领取 a 和 b。两项都完成后，才可领取 join。

```python
job = {"key": key, "run": "batch"}
tasks = [
    {"id": "a", "input": "alpha", "dependsOn": []},
    {"id": "b", "input": "beta", "dependsOn": []},
    {"id": "join", "input": "summary", "dependsOn": ["a", "b"]},
]
db.run(dict(job, op="startGraph", tasks=tasks, parallelism=2))
active = db.run(dict(job, op="pendingSteps"))
```

仍通过 `claimStep` 领取任务。需要动态拆分时，在 `dispatch` 后提交 `updateStep`，使用 `{"expand": {"output": result, "tasks": children}}` 作为 action。新增子任务的依赖只能引用同一批子任务。

## 执行策略

`startWorkflow` 和 `startGraph` 可携带同一份 [policy](../../README.md#工作流预算超时和退避)。必填字段是 `maxSteps`、`maxDispatches`、`maxAttempts`、`timeoutMs`、`backoffMs`、`maxBackoffMs`。可选的 `tokens` 和 `costMicros` 各包含 `total` 与 `perAttempt`。重启后以相同参数重新打开计划。

用 `workflowUsage` 加 `key` 和 `run` 查询已预留额度及 `nextRetryAtMs`。手动调用 `claimStep` 时，宿主按返回的 `policy.timeoutMs` 管理工具取消和资源回收。超时只能触发核对，不能直接发送 `retryAfterNoEffect`。预留额度与模型服务实际用量需分别核对。
