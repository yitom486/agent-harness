# agent-harness for Node.js and Bun

这是可信宿主使用的原生模块。Node 和 Bun 通过 Node-API 加载 Rust 动态库。读取历史、队列、记忆与权限不启动子进程。运行智能体时使用宿主指定的 ACP 桥。模块不自带 Node、智能体、ACP 桥或独立的 Code Mode 服务。当前只制作本机构建包，需要与宿主平台和架构匹配。

```ts
import { Harness, type Key } from 'agent-harness'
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

应用认证用户后构造命令，按租户限制数据库路径、身份、工具、引擎配置和恢复票据。不要把整个 `run` 暴露给模型、浏览器或远程调用方。向模型暴露记忆时，由宿主注册受限的只读工具，调用 `searchMemory` 和 `getMemory`，绑定可信身份。只有宿主可以修改权限。
