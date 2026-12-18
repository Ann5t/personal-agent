# 现成记忆轮子候选调研（2026-12-15，初筛）

> 目的：回答“全局跨会话记忆是否有现成成熟方案、是否必须自造”。以下为公开 GitHub 元数据与官方 README 的初筛，不是安装实测或性能评测；星标数不等于适配成熟度。

## 结论

- “Agent 长期记忆层”已有成熟开源类别，核心能力是保存/抽取/检索跨会话记忆，与我们的需求（服务端共享全局个人记忆、当前会话局部上下文）方向一致；不需要从零发明记忆算法。
- 候选几乎都是 Python/独立 HTTP 服务，不是可直接嵌进 Rust 的库。若采用，应在**自托管服务端（云端中枢）作为 sidecar**，Rust Hub 通过 HTTP 调用；执行端不运行它、不持有记忆。
- 现成方案能提供存储/检索/整合，不等于自动实现我们全部产品规则：仍需我们定义会话归档何时写入、检索范围、引用展示、用户可查看/纠正/删除、模型成本上限、如何避免无关上下文串台。

## 初筛候选（GitHub API 读取于 2026-12-15）

| 项目 | 星标 | License | 官方定位/关键事实 | 适配判断 |
|---|---:|---|---|---|
| Hindsight（hindsightai/hindsight，原 vectorize-io 重定向） | 约73.4k | MIT | README：agent memory system；Docker 服务、REST API、retain/recall/reflect、memory banks、支持 DeepSeek 等25+模型；可接外部 PostgreSQL；MIT 宽松。 | **优先试验候选**：独立服务/HTTP 契合；MIT 简单；需验证中文记忆、按bank共享/隔离、删除、自部署重量与实际成本。 |
| Mem0（mem0ai/mem0） | 约70.5k | Apache-2.0 | README：Memory Layer for AI Agents；pip/npm library、自托管 `cd server && docker compose up`、云平台；需要LLM与embedding模型。README里新算法基准注明是管理平台并含专有优化，不能当成OSS自托管实测。 | **强备选**：生态成熟/采用广、有self-hosted server；仍需验证开源版能力是否够“全局全记忆”，以及部署组件、中文和费用。 |
| Graphiti（getzep/graphiti） | 约33.6k | Apache-2.0 | 时序知识图谱框架；Python3.11+；需Neo4j 5.26/FalkorDB 1.1.2/Neptune或嵌入引擎等。 | 偏底层图谱库与基础设施，不是开箱即用记忆服务；先不选。 |
| Cognee（topoteretes/cognee） | 约34k | Apache-2.0 | Python SDK/知识图谱记忆管线；可Docker API；偏文档/数据ETL到图的引擎。 | 也可做候选，但更像数据管线，接入重量待评。 |
| Letta（letta-ai/letta） | 约25.7k | Apache-2.0 | stateful agents 平台/App Server，记忆块在代理运行时内。 | 是另一套Agent运行时，不只是记忆组件，与我们的编排冲突，暂不选。 |
| LangMem（langchain-ai/langmem） | 约1.8k | MIT | LangChain生态的长期记忆SDK。 | 依赖生态多、非独立HTTP记忆服务，先不选。 |

其他如 Redis agent-memory-server 初筛星标仅约331、License API标NOASSERTION，暂不作为成熟选择；本表非完整市场扫描。

## 建议的验证顺序（尚未执行，需用户确认）

1. Hindsight 隔离本地/容器小样：用少量合成中文对话测试 跨会话回忆/日期与偏好/错误纠正/删除/不同bank隔离/无历史时行为；测额外内存占用、冷启动、外部依赖、模型token花费与延迟；核对REST API 是否支持删除/查看来源。
2. 若 Hindsight 在中文、部署或删除/纠正上有硬伤，再测 Mem0 self-hosted server。
3. 都通过才决定作为服务端对话记忆 sidecar；先不接入正式数据库，不改执行端，不在真实个人数据上试。

## 来源

- Hindsight GitHub: https://github.com/hindsightai/hindsight ；README 原址 https://raw.githubusercontent.com/hindsightai/hindsight/main/README.md
- Mem0 GitHub: https://github.com/mem0ai/mem0 ；OSS vs Platform: https://docs.mem0.ai/platform/platform-vs-oss
- Graphiti: https://github.com/getzep/graphiti
- Cognee: https://github.com/topoteretes/cognee
- Letta: https://github.com/letta-ai/letta
- LangMem: https://github.com/langchain-ai/langmem
- 排名/趋势是2026-12-15 GitHub元数据快照；各项目性能与成熟度需后续实测，不以此处为背书。