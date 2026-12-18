# Claude Code 与 Codex 的记忆机制对照（2026-12-15）

> 依据：Claude Code 官方文档 https://code.claude.com/docs/en/memory （公开文档，下载于 2026-12-15）；Codex 公开源码 https://github.com/openai/codex main @ c618b1008b55b01f44ffd6f6e836641906725ac6（`codex-rs/memories/README.md`、`ext/memories/templates/memories/read_path.md`、`core/src/context/memory.rs`、`core/src/agents_md_manager.rs`）。Claude Code 的 GitHub 仓库 anthropics/claude-code 的 GitHub API 返回 `license: null`，且没有作为完整源码发布；只能依据官方文档，不能把泄露/反编译材料当官方实现。

## Claude Code：两套东西

### 用户写的 instruction：CLAUDE.md，各作用域叠加
官方加载顺序（宽→窄）：
1. Managed policy：OS 级组织策略路径；
2. User：`~/.claude/CLAUDE.md`，个人偏好，对全部项目生效；
3. Project：`./CLAUDE.md` 或 `./.claude/CLAUDE.md`，随代码仓共享；
4. Local：`./CLAUDE.local.md`，个人对这个项目的私有补充（应被 gitignore）；
5. 当前工作目录之上的各级 CLAUDE.md/CLAUDE.local.md 在启动时加载；子目录下的文件在 Claude 第一次读/写其中文件时按需加载。
- 支持 `@path` 导入（最多4层），import 文件随 CLAUDE.md 一起加载，不减少上下文成本。
- `~/.claude/rules` / 项目 `.claude/rules` 可按路径作用域加载；`AGENTS.md` 也可读取但有条件（有 CLAUDE.md 时采用/合并规则由设置决定）。
- 是 context/提示，不是强制配置；要强制规则用 hook。

### Claude 自动写的 auto memory：按 git 仓库项目分目录、机器本机
- 位置：`~/.claude/projects/<project>/memory/`，`<project>` 由 git 仓库派生；同一仓库的所有 worktree/子目录共享这一份；不是 git 仓库时用项目根。**机器本地，不跨机器/云环境共享**。
- 目录：`MEMORY.md` 是索引（每行一条记忆），另有 `user_role.md`、`feedback_testing.md` 等主题文件；auto memory 在 `~/.claude/settings.json` 的开关控制，默认本地会话开启，也可每项目/环境变量关；`autoMemoryDirectory` 可改存储目录。
- 加载：每次会话启动只载入 MEMORY.md 的前 200 行或 25KB（更先到者）；其他主题文件不启动加载，Claude 需要时用普通文件工具按需读。MEMORY.md 过限会提醒精简；memory 目录不受会话清理期限删除。
- 写什么：四类 frontmatter type——user/偏好、feedback/纠正、project/长期工作决策、reference/外部资料位置。跳过代码库能推断的信息，也跳过 CLAUDE.md 已经写过的内容；不是每次会话都写。写入后记录修改时间，方便判断过期。`/memory` 可查看/编辑/开关。
- 作用域：主会话的 auto memory 不默认注入子代理（fork继承例外）；子代理可维护自己的 auto memory。
- 结论：Claude Code 的自动学习记忆是 **per repo、per machine** 的；跨项目共享的是用户手写的 `~/.claude/CLAUDE.md`，不是自动记忆。

## Codex：自动记忆是全局，项目差异靠 AGENTS.md
- 自动记忆根目录 `codex_home.join(memories.version.directory_name())`（通常 `~/.codex/memories`），不是按项目分库；线程可开关 ThreadMemoryMode。
- 两阶段：Phase1 从近期已空闲的线程 rollout 提取 `raw_memory`/`rollout_summary` 存DB（有租约/并发/退避/脱敏）；Phase2 全局锁、按使用/时间挑有限输入、用 git baseline diff，启动禁网无审批子代理整合到 `MEMORY.md`/`memory_summary.md`/`skills/`。
- 读：每次注入有界 memory_summary/读取规则（<10k token）；模型按需用 tools 查 MEMORY.md → 1-2 rollout summaries；引用要写文件行范围+rollout UUID。用户明确要求才写 ad hoc notes，之后整合。
- 项目/仓库差异来自 AGENTS.md 层级 instructions（global/thread/repository snapshot），不是独立项目自动记忆库；主线程的自动记忆全局共享。

## 两者根本区别
| 维度 | Claude Code | Codex |
|---|---|---|
| 自动记忆范围 | 每 git 仓库项目一份，机器本地，不跨项目/机器 | 同一 CODEX_HOME 全局一份（不按项目分库） |
| 项目指令 | CLAUDE.md 分层 + .claude/rules/skills 等 | AGENTS.md global/thread/repo 指令快照 |
| 写入时机 | 会话中 Claude 判断值得记就写实际 markdown 文件，后台细节未在公开文档详述 | 空闲 rollout 批量两阶段抽取+全局 consolidation 子代理（源码公开） |
| 读取 | MEMORY.md前200行/25KB每次加载，主题文件按需读 | 注入有界摘要+记忆工具搜索/读取，附citation |
| 跨设备 | 不共享（文档明确 machine-local） | 本地 codex_home（是否由用户同步/云共享不是内置保证） |

## 对我们设计的可使用结论
- 我们要的是**服务端统一保存、跨设备/跨项目自动可检索**，Claude Code 原样不够（它按仓库、机器本地）；Codex 的全局自动提炼更接近目标。
- 可融合的三层：① 会话内工作上下文（短、压缩，借 Pi/Claude compact 思想）；② 项目级资料/用户指令（类似 CLAUDE.md/AGENTS.md 的显式文件；项目自有资料用于本主题）；③ 全局个人自动记忆（Codex式后台提炼/整合 + Hindsight 语义检索后端，跨项目共享但来源可追溯）。
- 项目级自动记忆可以作为‘来源/倾向’而不是硬隔离；全局 recall 可搜全球，回答里标明这条来自哪个项目/会话/资料。
- Claude Code 的 memory 目录全是可编辑 markdown、索引很小、主题文件按需读、记忆带时间，适合我们做透明可审查的用户界面。
- 因 Claude Code 官方源码不公开，不能照搬内部实现；Codex 是 Apache-2.0 但代码和其 runtime 耦合，需借鉴设计而非整段复用。