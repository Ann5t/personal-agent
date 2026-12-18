# Pi 与 DeepSeek Harness 的上下文/记忆实现核对（2026-12-15）

> 用户澄清上一条所说的项目是 **Pi** 与 **DeepSeek Harness（DSH）**，不是 Python/LangChain Deep Agents。以下为公开仓库与当前安装版本的只读核对。

## Pi（earendil-works/pi，原 badlogic/pi-mono）
- 许可证 MIT，TypeScript/Node(>=22.19) 的极简可扩展 coding agent harness；README 明说自带功能刻意很少，不带 sub-agents/plan mode，靠 extensions/skills/packages 扩展。
- 官方仓库有 session 持久化、branch summaries、auto-compaction。`packages/coding-agent/docs/compaction.md` 说明：上下文超过阈值或 `/compact` 时，将旧消息总结成 CompactionEntry（保留最近 `keepRecentTokens`）；切分支 `/tree` 时做 branch summarization。
- 在官方树中未发现 packaged 的跨会话全局记忆服务（memory paths 都是 compaction、in-memory test storage、AGENTS 等，不是用户记忆库）；社区有 memory 扩展/分叉，但不是官方核心保证。
- 可借鉴：会话内 token 预算管理、摘要结构、保留最近消息、分支摘要、扩展 hook。它不解决我们的“跨所有会话/设备的全局可检索长期记忆”。

## DeepSeek Harness（当前实例 0.3.0-rc.2）
- 安装包 `@deepseek-ai/dsh` package.json: MIT，repository https://github.com/deepseek-ai/deepseek-harness ，公开仓库 active。
- 当前 desktop profile 完整 plugin_manager 清单（291项）中启用了 session-persistence-sqlite、session-projection/cache、session-reference，以及实验性 session-search bundle；基础 compaction 相关在未启用列表。没有找到类似 Hindsight 的自动长期事实抽取/整合/召回模块。
- `@deepseek-ai/dsh-experimental-session-search` 的官方描述：Give agents tools to search and read earlier sessions from the current workspace. 这是显式工具检索，不是自动抽取的全局记忆；范围描述是当前 workspace。
- 第三方社区插件（例如 dsh-plugin-agent-plus）另加 global/workspace memory，但非官方核心，不能当现成保证。
- 可借鉴：可插拔插件架构、SQLite 会话持久化/搜索、session search/read 工具协议；语言是 TypeScript/Node，和 Rust Hub 不直接同栈。

## 判断
- 两者都是真开源（MIT），不是不能看/借；但都不是“装上就能给 Rust Hub 提供跨会话全局个人记忆”的现成后端。
- 不把整个产品底座换成 Node/DSH/Pi：会推翻此前‘保留 Rust Hub/SQLite 只换前端’的决定。
- 继续以 Hindsight/Mem0 为记忆服务候选；借 Pi 的上下文压缩/分支摘要来处理单会话内的长对话，借 DSH 的插件边界和 session-search 工具来设计显式检索入口。Codex 的全局两阶段记忆/引用机制仍是更完整的上层流程参考。

## 来源
- https://github.com/earendil-works/pi （README、packages/coding-agent/docs/compaction.md）
- https://github.com/deepseek-ai/deepseek-harness
- 当前安装 `@deepseek-ai/dsh@0.3.0-rc.2` package.json / plugin_manager list_plugins & list_bundles（2026-12-15 只读查询）