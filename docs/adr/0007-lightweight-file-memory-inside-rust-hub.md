# 0007：在 Rust 中枢内建轻量文件式记忆

- 状态：用户已确认方向（2026-12-15）。最小样已独立核验；2026-12-15 晚用户确认 Q1：先把原型接入 Hub 的后台会话提炼与按需召回钩子，管理 UI 后做；可关闭地接入，未通过质量门槛不默认开启。具体数据模型、搜索方式与最终验收仍待最小样后的轮次定案。

## 决定

全局个人记忆在既有 Rust 中枢内实现：以 SQLite 中的原始会话为事实源，用现有模型异步提炼带来源的可编辑 Markdown 记忆和小索引，需要时搜索/读取并引用；不把 Hindsight、Mem0 等独立记忆服务作为主引擎，也不为记忆引入 Codex、Pi、DeepSeek Harness 的整套运行时。

## 原因

Hindsight 实测额外占用约 1.2GB 内存、1.5GB 磁盘，启动十几到二十几秒，且纠正后裸 recall 仍会取到旧事实；把 Python 记忆服务、嵌入模型和数据库加在 Rust 中枢旁是两套运行时。Codex 的公开实现表明「模型异步两阶段提炼 + 全局 Markdown 记忆 + 小索引按需读取」可以不含独立向量库；Claude Code 的自动记忆也只是 Markdown 文件和小索引，更轻但按项目、按机器隔离。因此借鉴这些成熟模式在 Rust 内做薄记忆核心，Hindsight/Mem0 仅保留为质量/性能对照或后备；若内建最小样达不到「好用」门槛，不把半成品接入正式助手。

## 可借鉴来源

- Codex（Apache-2.0，公开源码）：`docs/migration/codex-memory-architecture.md`。
- Claude Code（官方公开文档，源码未公开发布）：`docs/migration/claude-codex-memory-comparison.md`。
- Hindsight 隔离试验及资源/缺陷数据：`docs/migration/memory-spike-hindsight.md`。