# HAPI 源码审查与取舍

2026-12-16，审查 [tiann/hapi v0.37.3](https://github.com/tiann/hapi/releases/tag/v0.37.3)，发布页短提交 12f090e。下载标签源码包的 SHA-256 为 FB8C45CBBEE1AA02B51F25322676D0A54DF87754964A54696C4B2ED18107863E。未安装 HAPI 服务，未引入上游代码。以下是工程建议。

## 结论

继续使用现有 Rust 服务、Slint 客户端和独立 Codex 环境。HAPI 可以作为可独立运行的远程操作工具和对照产品。优先借鉴它如何处理消息状态不确定、断线补齐和通知送达。把它作为第二个常驻服务会引入两个会话目录、两套设备绑定和推送状态，现阶段收益不足。

## 对照源码

| 入口（相对上游标签） | 已核实的行为 | 本项目的取舍与验收 |
|---|---|---|
| cli/src/codex/shared/{runtime,registry,root}.ts | Windows 用回环 WebSocket，其他平台使用 Unix 套接字。区分自己的运行时和附着的运行时，根线程分别绑定，重连走 thread/resume。 | 保持独立登录及数据目录。只在以后有明确需求时评估附着到外部线程。退出客户端不能结束不属于它的进程，测试线程不能混入用户工作列表。 |
| cli/src/codex/shared/queue.ts，queue.test.ts | 原生队列负责消费，本地记录提交标识和未确认状态。超时不等于已拒绝，处理编辑、撤销和恢复。 | tools/chat_link.py 和 apps/chat-service/src/main.rs 已有 pending、actions、waiting 和重连确认。继续由一方消费，不叠加第二个队列。补测模型已收到但回执丢失、设备 B 编辑排队项时设备 A 恢复，确保只执行一次。 |
| hub/src/sse/sseManager.ts，hub/src/web/routes/events.ts，web/src/hooks/useSSE.ts | 游标含进程代次、序号、命名空间标记。先告知是否能恢复，再回放，期间新事件排队。缓冲已淘汰、服务重启或范围变化时返回 gap。 | 保留当前可靠的完整历史恢复。长对话重连确有性能问题再加增量恢复。订阅身份需含项目与会话范围，游标不能用作权限凭据。 |
| shared/fixtures/sse，shared/package.json | 私有 TypeScript 协议包，夹具有 v7 先于 v6 到达、字段清空等预期结果。 | 可在独立上游检出中运行对照。用自己的协议写等价场景，不直接拷入 Rust 工程。 |
| hub/src/store/sessionReceipts.ts | 记录父子会话、任务本地 ID、结果与交付状态。 | 借鉴子任务交付。它和用户是否已读是两件事，不能直接替换 seen_notes。 |
| hub/src/notifications/notificationHub.ts，hub/src/push/pushNotificationChannel.ts | 对完成、权限、模型错误采用不同处理。Web 分支先尝试可见连接，未送到时回退推送。 | 只借鉴分发。设备在线不等于本人看过，主动发现是否值得发由模型判断。提醒送达与逐条已读分开，避免跨设备重复打扰。 |
| android/app/src/main/kotlin/app/hapi/companion/feature/chat/SessionStatusPanel.kt | Compose 中分区展示目标、任务等运行状态，保存展开状态。 | 只在需要时展开。日常聊天不常驻任务面板，不引入 Compose 客户端。 |

## 复用边界与跟进

根目录和 cli/LICENSE 均为 AGPL-3.0 文本，项目使用 Bun 工作区。没有发现可直接链接到当前客户端的现成 Rust 库。若未来考虑复制、改造并分发上游代码，先逐项核对对应许可、源码提供和维护要求。现阶段可直接使用上游独立程序做行为对照，优先使用已有的 Codex app-server 接口。本项目没有新增 HAPI 运行依赖。若决定接入，更新审查应核对上游标签、共享协议变动、原生队列及移动端能力，再用断网和跨设备任务复测。

## 实验范围

在 Windows Node 24 的只读文件权限范围中直接加载上游 SSEManager、VisibilityTracker，模拟首次接入、断线漏事件、跨命名空间过滤、回放中新事件等待、切换命名空间及服务重启。断言通过。没有运行完整 Bun 测试、真实移动应用或推送通道。

复测时从项目根目录运行以下命令，将最后一项和读取路径换成已经核验的上游检出目录。脚本仅供上游评估，日常构建不依赖它。

```sh
node --permission --allow-fs-read=tools/check_hapi_replay.mjs --allow-fs-read=target/hapi-0.37.3 tools/check_hapi_replay.mjs target/hapi-0.37.3
```
