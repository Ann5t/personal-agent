# Codex 自动记忆架构核对（2026-12-15）

> 来源：公开仓库 https://github.com/openai/codex （Apache-2.0）main 快照 `c618b1008b55b01f44ffd6f6e836641906725ac6`。核对范围：`codex-rs/memories/README.md`、`codex-rs/ext/memories/templates/memories/read_path.md`、`codex-rs/ext/memories/src/extension.rs`、`codex-rs/core/src/agents_md_manager.rs`、`codex-rs/core/src/context/memory.rs`、`codex-rs/core/src/config/mod.rs` 及 `codex-rs/config/src/types.rs`。这是读源码的摘要，不是运行实测。

## 1. 它有三种不同东西，别混称为‘记忆’

### A. 自动记忆（Memories）——全局、跨线程
- 根目录是 `codex_home.join(memories.version.directory_name())`，通常 `~/.codex/memories`；不是按项目分库。是否有按线程开关：`ThreadMemoryMode = enabled | disabled`。功能受 `Feature::MemoryTool` / `MemoriesConfig` 控制。
- 流水线在该 root session 启动时后台异步运行，条件：非 ephemeral、启用了自动记忆、不是子代理线程、状态 DB 可用。
- **Phase 1（逐 rollout 提取）**：从状态 DB 认领近期、已空闲的合格会话 rollout；过滤与记忆有关的响应；每个送模型，要求结构化输出 `raw_memory`（详细）、`rollout_summary`（短摘要）、可选 `rollout_slug`；脱敏 secret；存回 DB。任务有租约、并发上限、失败退避。
- **Phase 2（全局整合）**：拿单独全局锁；按使用次数/最近使用时间和 `max_unused_days` 选有限条数（默认上限/30天等可配置）；同步生成 `raw_memories.md` 和 `rollout_summaries/`；用 git baseline 对比出改动 diff；若有变化，启动一个禁用网络、无审批、无协作的内部整合子代理，按 diff 维护 `MEMORY.md`、`memory_summary.md`、`skills/` 等产物。
- 所以它不是把全部历史塞进上下文，而是：原始 rollout 留作证据，阶段一生成逐会话摘要，阶段二异步合并、去重/沉淀成可搜索记忆文件。

### B. 项目/用户指令——你写的，不是自动记忆
- `AgentsMdManager` 解析 **global、thread、repository 指令**为一个有界快照，可随环境/权限刷新；这是 AGENTS.md 一类用户编写的行为规范/上下文，不是由历史自动抽取的事实记忆。
- 项目/仓库通过自己的工作目录和指令文件获得特殊性；自动记忆本体不按仓库分区。

### C. 当前会话上下文
- 每个 thread 有自己的 rollout（用户/助手消息、工具调用与输出）。自动记忆只把它当证据，摘要后进入全局记忆；记忆流水线不处理子代理线程，且线程可禁用 memory mode。
- 当前模型上下文里注入的是有界的 `memory_summary.md`（源码注释：memory-owned context 限制在 10k token 以下；读取指令截断 8,900 bytes），而不是所有原对话。

## 2. 读取/引用机制
- 自动注入记忆读取指令（developer角色）+ 记忆摘要；模型按指引先走“快速 memory pass”：用关键词查 `MEMORY.md`，只在需要时打开最相关的 1-2 个 `rollout_summaries/` 或 skills，必要时再查精简证据；每轮建议4-6步内。
- 扩展提供 `list/read/search/add_ad_hoc_note` 记忆工具，`MEMORY.md` 是主索引，`MEMORY.md`、`memory_summary.md`、`rollout_summaries` 都是普通文件；git 跟踪变化。
- 若使用了记忆，回答末尾必须输出 `<oai-mem-citation>`：引用记忆文件的路径+行范围+用途，并列出对应 rollout UUID；不能把未经核验的记忆事实说成当前已确认。
- 用户明确要求才能更新记忆：代理写一个小 ad hoc note 到 `extensions/ad_hoc/notes/`，由后续整合吸收；另有清空/重置入口。

## 3. 可以照搬/融合的
- **直接照搬设计**：全局唯一记忆库；从已完成线程异步抽取→全局整合两阶段；单写者锁；文件化可读可审的记忆资产（MEMORY.md、memory_summary.md、rollout_summaries/）＋git diff；有界摘要注入＋按需检索；引用到文件和 rollout，并标记记忆可能过时；线程开关/子代理不写入/脱敏；用户明确指令才主动改记忆。
- **直接搬代码**：仓库是 Apache-2.0，不是闭源；但其自动记忆 crate 与 Codex 的 thread store、extension runtime、state DB、rollout 格式、模型API等高度耦合。整段抄会引入另一套运行时，不划算；可参考/移植小型纯逻辑或 prompt/citation 规则并遵守 Apache-2.0 归属，不大段粘贴。
- Qwen Code（Apache-2.0）也公开记忆文档：QWEN.md 指令、自动生成 MEMORY.md，以及可选 external memory（MCP `context_search`，可接 Mem0 或本地 session index）。说明成熟做法也是‘指令文件＋自动记忆＋外部记忆插件’。

## 4. 对我们候选的启示
- Codex 的自动记忆更偏‘编程工作区里，把已空闲会话的教训整理成可读/可引用的文件记忆’，并全局共享。它没有直接的独立 HTTP 记忆服务或语义向量检索（至少本次未看到），可能中文体验/通用资料回忆不如专门记忆服务。
- Hindsight/Mem0 可作为检索/抽取后端（待隔离实测）；Codex 的两阶段异步整合、人类可读文件、引用到来源、用户手动添加/遗忘等可作上层规则。两条路线可以融合，不必二选一。
- 项目仍然可以有独立的资料库（例如课程上传的资料），但自动个人记忆默认跨项目共享；若以后需要项目局部说明，可用类似 AGENTS.md 的用户编写指令，而不是把记忆分割成互不共享的孤岛。

## 相关链接
- https://github.com/openai/codex/blob/main/codex-rs/memories/README.md
- https://github.com/openai/codex/blob/main/codex-rs/ext/memories/templates/memories/read_path.md
- https://github.com/openai/codex/blob/main/codex-rs/core/src/agents_md_manager.rs
- https://github.com/QwenLM/qwen-code/blob/main/docs/users/features/memory.md