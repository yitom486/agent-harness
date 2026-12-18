# agent-harness

独立 Rust 库。它为应用保存逻辑会话、原生会话 ID 和每次请求的处理结果。默认只使用 SQLite。启用 `acp` 后，可以通过 AgentPools 的 ACP 适配器发起同步文本请求。

## 会话边界

宿主认证用户后提供工作区、用户 ID、通道和稳定的会话名。四项共同决定逻辑会话。题目编号可以进入每次提问的内容，按专题连续追问时不要把它放进会话名。

```rust
use agent_harness::{Channel, Harness, Key};

let db = Harness::open(":memory:")?;
let reading = Key::new("school", "alice", Channel::Topic, "en/reading");
let main = Key::new("school", "alice", Channel::Main, "default");
assert!(db.history(&reading)?.is_empty());
assert!(db.history(&main)?.is_empty());
# Ok::<(), agent_harness::Error>(())
```

`history` 只返回该会话的完整问答，`list` 只列出指定用户和通道内有完整问答的会话。主聊天不会自动获得专题历史。跨会话检索、长期学习记忆、工具授权和资料归属由应用决定。数据库含明文消息和内部票据，宿主应使用私有目录并限制访问。不要向终端用户、模型或远程客户端开放数据库、票据或运行配置。

## 调用与故障恢复

每次用户操作生成一个请求 ID，断线重试沿用原 ID 和输入。一次操作的 ID 只在所属逻辑会话内唯一。

1. `begin` 返回已完成结果或一张新票据和可选的原生会话 ID。同一会话同时只允许一条未决请求。已记录的请求 ID 配上不同输入会报冲突。
2. 打开或恢复原生会话后，发送前调用 `bind`。必须验证成功才能发送。恢复时如果原生 ID 发生变化，立即停止。原生 ID 在同一运行配置下只能绑定一个逻辑会话。
3. 完整回答使用 `complete` 保存。请求执行期间不持有数据库事务。重放已完成请求直接读取结果。
4. 遇到中断，使用 `pending` 查询。若 `dispatched` 为假，确认旧执行已停止后使用 `cancel_open` 释放预留，再重试。若为真，说明已获准发送，无法据此确定引擎是否收到请求。先核对引擎状态和可能的外部副作用。确认完整结果后调用 `complete`，或确认旧执行已停止并决定放弃后调用 `abandon`。放弃会保留原请求 ID，且不会回滚原生会话。不会自动重发状态不明的请求。

启用 `acp` 时，`Harness::ask_acp` 封装前三步。宿主传入可信的 `AcpEngineConfig`、取消令牌和稳定的非敏感 profile。profile 应能区分不同智能体、账户及会话存储位置。引擎须支持持久会话和恢复。每次新请求打开并关闭一次连接，禁用临时会话，恢复失败时不切换到新会话。仅将非空、以 `end_turn` 正常结束且成功关闭的回复记为完成。错误后检查 `pending`。当前不含进程池、流式 UI、跨语言绑定或模型记忆压缩。

## 本地验证

仅测试 Rust 内核需要 Rust 2024 工具链和能编译 SQLite 的 C 编译器。

```sh
cargo test --locked
```

完整验证另需 Node.js 和 npm。测试使用发布版 ACP 桥和本地模拟 ACP 智能体，状态写入独立临时目录，无需配置模型密钥。

```sh
npm ci --prefix tests/fixtures --ignore-scripts --no-audit --no-fund
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features -- --include-ignored
```

默认测试桥为 `@yitom/acp-client@0.4.9`。可通过 `ACP_ENGINE_JS` 指向另一个可信版本的 `dist/sidecar.cjs` 绝对路径，复用相同的跨进程用例。测试通过只说明该桥在这些用例中可用，不代表真实模型、打包应用或所有运行时均已验证。
