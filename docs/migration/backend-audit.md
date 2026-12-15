# Rust Hub / SQLite 后端只读审计（Slint 迁移前）

- 日期：2026-12-15
- 分支/基线：`slint-rewrite`，开始审读时 HEAD `9cb0610`；期间其他代理后续 commit 只改 `docs/`（`git diff 9cb0610..HEAD -- apps/hub crates/storage crates/providers` 为空），被审 Rust 代码没有变化。
- 范围：`apps/hub`、`crates/storage`、`crates/providers`、`apps/hub/tests`、`crates/storage/tests`，以及为判断边界所需的这些 crate 的 `Cargo.toml`。没有读用户数据目录、密钥、本地 provider 配置或 `apps/client` 源码。
- 方式：只读静态审读 + 全仓 grep + 用 Python 3.12 / SQLite 3.53.1 在临时内存库按 23 个 migration 建 schema 做 `EXPLAIN QUERY PLAN` 和合成数据计时。**未修改生产代码、未 commit、未运行 `cargo test`**（工作区无 `target` 缓存，构建会写入工作区）；因此下面的毫秒数是本机合成数据基准，不是用户真实数据库的测量。
- 不覆盖：`crates/domain` 的业务规则、`crates/runner` 隔离执行、Android JNI 宿主与桌面/浏览器平台代码（只需引用常量时核对了 domain）。本文不是形式化安全审计，也没有在真实用户数据上测性能。
- 结论：**架构边界守住了，不需要重写后端，也没有发现必须现在重做 schema 的理由。** 接 Slint 的 in-process Gateway 之前，真正需要先处理的是两项小改：变更通知契约（F1）和把顶层分派 / ChatGPT 登录编排 / 错误分类从 HTTP 壳里抽出来（F2）。其余是随功能渐进优化，不是迁移阻塞。

## 0. 结论摘要

| 编号 | 归类 | 问题 | 严重度/收益 |
|---|---|---|---|
| F1 | 迁移前必修 | revision 通知有漏：多处写入不 bump revision，或 bump 后没有通知；`changed()` 在未 bump 时是空操作 | 高：新客户端按 revision 长轮询会无限期显示旧状态 |
| F2 | 迁移前必修 | ChatGPT 登录编排（browser_action / plan.browser）和错误映射只在 HTTP 层；直接复用 `client_action` 会让新入口行为分叉、拿不到错误分类 | 中高（Gateway 迁移陷阱 + 错误契约） |
| G1 | 可渐进（优先） | `next_interpretation` 实际没用上为它建的 partial index；`runs_for` 每次全表扫，而它每 420ms 被调用 | 中：历史增长后 idle 轮询变成 O(历史) |
| G2 | 可渐进 | 搜索用 `instr(lower(...))` 扫所有消息和已提取全文，线性增长 | 中：实测 27M 字符约 40–52ms/次 |
| G3 | 可渐进 | 大量 220–650ms 的 DB 短轮询（goal、stop、readout、brief） | 中：每个等待中的 goal 约 7 次查询/秒，争用全库唯一锁 |
| G4 | 可渐进 | 流式回答每 100ms 把全文 UPDATE 回库并 bump revision；`synchronous=FULL` | 中：写放大、fsync 与刷新风暴 |
| G5 | 可渐进（切片内先测） | async 任务里有不少直接同步调用 `std::sync::Mutex<Connection>` 的点；3 个 runtime 线程可能被长事务堵住 | 中：并发升高时全服务卡顿 |
| G6 | 可渐进 | 71 个 `Command` 变体 × 至少 4 个手写分派/allowlist，无编译期一致性检查 | 中低：改命令易漏（allowlist 默认拒绝，主要风险是功能不可用） |
| G7 | 可渐进 | 启动恢复漏掉 `topic_batches.state='pending'`：崩溃后占当天额度并把 anchor 排除最多 180 天 | 中低 |
| G8 | 可渐进 | 后台循环 `tokio::spawn` 后句柄丢弃，错误大多吞掉或只有一行 eprintln | 中低：后台功能可能静默停摆，难排障 |
| — | 留存即可 | 依赖边界、单一 Store 外观、短事务、备份/恢复、无自动重试、loopback/TLS 认证 | 见 §3；这些是资产，不是债 |

严重度口径：**高**＝会让新客户端看不到真实状态或出现明显语义错误；**中**＝数据/时长/并发增长后有可证实的性能或正确性风险，但不是今天的阻塞；**低-中**＝维护成本或罕见故障。本轮未发现当前已可利用的鉴权越权或静默数据损坏。

---

## 1. 迁移前必修

### F1 高：revision 长轮询的通知不是单一真相，存在确定的漏唤醒路径

**状态：已在 `slint-rewrite` 的 `bf469b7` 修复并由主代理复核。** Store observer 在真实提交并释放锁后通知；Hub watch 只向前；持久化设备配置按序列化前/后实际差异决定 bump；新增 observer/长轮询回归与重复no-op不唤醒断言。`cargo fmt --check`、storage/hub clippy -D warnings、全量测试通过。F2 仍待做。

**归类：迁移前必修（在 `client-core` 依赖「等 revision 变化 → 刷新快照」之前）。**

**位置**
- `apps/hub/src/lib.rs:89-100`：`App::changed()` 只有 `self.db.revision()` **变大**时才 `clock.send_if_modified`。revision 没变时它什么也不发。
- `crates/storage/src/lib.rs:177-187`：`Store::write` 只在 `total_changes()` 变化时 `bump()`；没走 `write` 的写入（如 `save_device_settings`）由调用者决定是否 bump。
- `crates/storage/src/devices.rs:30-41`：`save_device_settings(..., publish)` 的 `bump` 只在 `publish==true`（第 36–38 行）。
- `apps/hub/src/devices/mod.rs:339-342`：`publish` 只在 `client_access` 或 `host.device` 变化时为真。
- 调用者却普遍把 `self.changed()` 当作「通知客户端」用：`apps/hub/src/devices/jobs.rs:317-320`（切换 executor）、`apps/hub/src/devices/control.rs:286-289`（PageChecks）、`:304-308`（AutoChecks）、`apps/hub/src/devices/preview/mod.rs:307-313`、`apps/hub/src/devices/programs.rs:131-139`、`apps/hub/src/devices/directory.rs:133-134`（改 peer 名）。这些改动都不满足上面 `publish` 条件，所以 `changed()` 是空操作。
- 还有写入后根本没有调用 `changed()` 的：`apps/hub/src/devices/control.rs:211-221`（CreateLocal）、`:421-432`（Approve 新 peer）、`:440-453`（Shutdown）。它们只返回本次调用者的 snapshot。
- 反方向：`crates/storage/src/runs/readout.rs:113-119` 在过期/失效时把 readout 停止并 `save`（bump 了 revision），然后返回 `None`；`apps/hub/src/devices/readout.rs:50-55` 只在 `Some(job)` 时 `app.changed()`。于是 revision 已增加，但 watch 没被通知。
- `apps/hub/src/devices/control.rs:129,469,488,578` 已经在用 `self.clock.send_modify(|_| {})` 手动强行唤醒（不分 revision 是否改变）。这证实当前是「revision bump」+「手动 send_modify」双轨制。

**影响**
- 按 `docs/migration/architecture-proposal.md` §4.4，`client-core` 的主循环是 `wait_revision(after=cursor)` → 刷新 overview/thread。`apps/hub/src/devices/proxy.rs:215-227` 和 `apps/hub/src/devices/inbound.rs:427-434` 都等同一个 `clock` watch。没被通知时，等待会 20s（本地）/11s（远端）超时并返回**同一个 revision**；如果客户端只按 proposal 的「新 revision 才刷新」处理，设备/预览/执行器状态（或 readout 被停止）会一直显示旧值，直到别的不相关写入触发 revision。
- 这可能直接让新 Slint 客户端出现「操作成功但另一处状态不更新」「另一台设备永远收不到变更」。旧 React 客户端是否有兜底刷新不能假设，新 Gateway 不应依赖它。
- 不是安全问题，但属于「事件流契约」缺陷，适合在写 `client-core` 之前收口。

**证据/复现（静态追踪，建议补成单测）**
1. `App::open(tmp, None)` 后 `let mut rx = app.clock.subscribe();`。
2. 调 `app.db.save_device_settings(&some_config, false)`（或让 `set_executor` 走完 `links.commit`），再 `app.changed()`。
3. 此时 `db.revision()` 没变，`changed()` 里的 `send_if_modified` 返回 false，`timeout(300ms, rx.changed())` 会超时。
4. 对 `next_interpretation`：插入一个 `readout.phase='pending'` 且 `updated` 超过 120s 的 run，调一次 `next_interpretation()` 返回 `None`，revision 已 +1，但 watch 没发。

**建议**
- 最小修复：把「有状态变化」的通知与 revision 数值解耦。例如把 `App::changed()` 改成无条件 `clock.send_modify(|_| {})`（和 `control.rs` 现有手动唤醒同一语义；多一次空唤醒无正确性代价），然后在漏掉调用的路径补上（CreateLocal / Approve / Shutdown / `next_interpretation` 返回 None 的分支）；或让 `save_device_settings` 对任何外部可见状态都 `publish=true`，并把 `next_interpretation` 改成返回 `(Option<Job>, changed)` 让调用者通知。
- 长期：把通知放在 `Store::write` 成功提交后的统一出口（例如 Store 持一个回调/`watch::Sender`，或返回 `changed: bool` 由 App 统一发）。这样新加写入不用「记得调用 changed()」。
- 加一个覆盖各类 mutation 的 watch 唤醒测试（包括设备的 commit、readout 过期、普通消息写入），并把 `/api/changes` 的超时返回**同 revision** 定义为「可能只是超时，不代表无变化」；新客户端超时应主动做一次快照校验或带回退刷新。

---

### F2 中高：共享顶层分派与错误契约缺失：ChatGPT 登录编排和错误映射仍只在 HTTP 层

**归类：迁移前必修。** 对应 architecture-proposal §4.3「把 `client_action` 拆出 in-process 入口 / 共享顶层 dispatcher」。这里不是说当前 HTTP 入口有越权漏洞（`/api` 仍经 `protect` 与 `handle`，配对设备另有合法的 `/v1/command` 路径）；而是说 in-process Gateway 如果直接调用 `client_action`，会绕开本地 HTTP 的 ChatGPT 登录状态机、也拿不到和 HTTP 一致的错误分类，导致新入口行为分叉。

**位置**
- `apps/hub/src/server.rs:129-157` 的 `handle` 是本地 HTTP 入口做这些分派的地方：
  - `chatgpt_login | chatgpt_status | chatgpt_cancel` → `app.browser_action(&headers, command)`（第 144–146 行）
  - `op == "chatgpt"` 且 `input.action` 不在 `logout|models|check` → 直接 403（第 148–155 行）
  - 其余 → `app.client_action(&headers, command)`（第 156 行）
- 但 `apps/hub/src/devices/proxy.rs:112-213` 的 `client_action`、`apps/hub/src/commands.rs:303-452` 的 `execute_as`、`apps/hub/src/commands.rs:454-659` 的 `local` **都没有**上述 ChatGPT action 限制。本地路径 `client_action` 无 connection 时 `self.execute(input)`（proxy.rs:129）→ `execute_as` 的 `Chatgpt` 分支 `self.plan_action(None, input)`（commands.rs:332）→ `chatgpt/mod.rs:138-270` 的 `plan_action` 接受 `Begin { port, id }`、`Finish`、`Cancel` 等全部 `Action`（`chatgpt/mod.rs:52-72`）。HTTP 的 `browser_action`（`chatgpt/browser.rs:38-110`）额外校验 Host 的 loopback 端口和 `x-workspace`，并在 `plan.browser` 里登记 attempt（之后 `chatgpt_status`/`chatgpt_cancel` 从这张表读，见 browser.rs:90-109），决定哪些请求可开始 OAuth。
- 远端配对设备是另一条**合法**路径：`apps/hub/src/devices/inbound.rs:382-414` 认证并过 `allowed` 后，`Command::Chatgpt` 直接 `app.plan_action(Some(actor), input)`（第 399 行）；`allowed` 包含 `Chatgpt { .. }`（第 196 行），配对设备按设计可管理 ChatGPT 设置。所以 `server.rs:148-155` 不是「权限的唯一闸门」，而是本地 HTTP 的流程编排：本地必须走 `browser_action` 才会把 attempt 写进 `plan.browser`。
- 常规命令的错误映射集中在 `server.rs:159-181` 的 `result` 里（`chatgpt` 另有 `chatgpt/mod.rs:74-84` 的 `public_error`，是第二份手写映射）：`Invalid`/`RemoteError`/`Fault` 取文案，其它错误统一变成「无法完成操作，请检查存储空间后重试。」；并根据 `devices::access_lost` / `pairing_revoked`（`apps/hub/src/devices/mod.rs:44-53`，用 `Invalid.0` 的中文字符串做相等比较）返回 403、`revoked` 标志。`result` 返回的是 `axum::response::Response`，in-process Gateway 用不上。
- 未预期错误没有日志：`server.rs` 中无 `eprintln!`/`tracing`；grep 显示的运行期错误日志只有 `main.rs` 启动失败、`inbox.rs` 一行、`goals/mod.rs:25` 等极少数。SQLite 错误、serde 错误、任务 `JoinError` 都走到第 169–171 行的通用文案。

**影响**
- 如果 Slint Gateway 为了省事直接调 `client_action`：`{"op":"chatgpt","input":{"action":"begin","port":...}}` 会经 `execute → plan_action(None, Begin)`（proxy.rs:129、commands.rs:332、chatgpt/mod.rs:142-163）直接返回授权 URL，但绕过了 `browser_action`：`plan.browser` 没有登记，随后 `chatgpt_status` 会因查不到 attempt 返回 `SESSION`（browser.rs:90-109），OAuth 回调也对不上。结果不是“绕过授权漏洞”（begin 本身配对设备也能做），而是**新入口登录流程坏掉或与 HTTP 不一致**。
- 如果 Gateway 只调 `client_action` 而自行复制错误映射，就会复制 `access_lost`/`pairing_revoked` 的中文字符串比较，并把内因分类错误；而 `server::result` 现在也只给 HTTP 调用者保留 `revoked`/403 信息。新客户端要正确做「回到可恢复状态 / 退出工作区 / 只提示业务错误」必须依赖这些分类（proposal §4.4.4）。
- 不知道未知错误是什么（磁盘满 vs `SQLITE_BUSY` vs 逻辑 bug）已经影响排障；迁移到原生 UI 后，错误反馈更少、更难让用户复报。

**证据/复现**
- 静态追踪：`server.rs:148-155` 的过滤只在 `handle`；`client_action` 的 `_ => {}` 会直接 `connection.send("/v1/command")` 或本地 `execute()`（proxy.rs:129）。`apps/hub/tests/peers.rs:252-275` 验证了 HTTP 的 `chatgpt_login/status/cancel` 可用、直接 `{op:"chatgpt", action:"models"}` 经 `/api` 失败，但没有覆盖 in-process `client_action`，也未验证 `browser_action` 缺登记时的行为。
- 可直接写一个 HTTP/in-process 一致性测试：同一 `{"op":"chatgpt",...}` 经 `/api` 的行为，与经共享 Gateway 入口的行为必须等价；在抽取共享入口前，这条测试当前会暴露分叉。现在没有这个测试。

**建议**
- 在 hub 内先抽一个不依赖 `HeaderMap`/`Response` 的共享顶层入口，例如 `execute_request(ctx: RequestContext, command: Value) -> Result<Value, ApiError>`，`server::handle` 只是认证/解析/套 HTTP 状态的薄壳，Gateway 调同一个函数。ChatGPT 的本地流程（`browser_action`/`plan.browser`/callback 端口）要整体并入或明确由共享层暴露；不要只把 `client_action` 公开出去。
- 定义稳定的 `ApiError { code, message, revoked, access_lost }`（或 `enum`）；`server::result` 与 in-process Gateway 共用同一分类。不要在 client-core 重写中文文案比较。
- 未知错误记录结构化日志（错误链、命令 op、耗时；不要记录请求体/密钥），用户仍看友好文案。给 403/401 保留机器可读 code。
- 在接入 Slint Gateway 前加一条「HTTP 与 in-process 对同一命令的拒绝/错误语义必须一致」的往返合同测试（可复用 `apps/hub/tests/peers.rs` 的设备 harness）。

---

## 2. 可随功能渐进优化

### G1 中：readout 轮询没用到预期 partial index；goal 的 `runs_for` 每 420ms 全表扫

**位置**
- `crates/storage/src/runs/readout.rs:101-106`：注释写「The partial index makes the idle poll independent of the size of history.」，查询为 `WHERE active=0 AND json_extract(data,'$.readout.phase')='pending' ORDER BY due LIMIT 1`。
- 索引定义在 `crates/storage/src/021_result_reading.sql:2`：`pending_readouts ON runs(due) WHERE active=0 AND json_extract(data,'$.readout.phase')='pending'`。
- `crates/storage/src/goals/mod.rs:98-103` 的 `runs_for`：`SELECT data FROM runs WHERE message=?1 ORDER BY rowid`；由 `crates/storage/src/goals/control.rs:95-105` 的 `goal_snapshot` 调用。
- `apps/hub/src/goals/mod.rs:112-128`：等待设备 run 时每 420ms 调一次 `goal_snapshot`。
- `crates/storage/src/runs.rs:88-92` 的 `propose` 里也有 `SELECT count(*) FROM runs WHERE message=?1`（无按 message 起头的索引）。

**证据（合成 SQLite 实测）**
- 建完整 23 个 migration schema，插入 5,000 条非 active 的 runs + 1 条 pending readout：
  - `EXPLAIN QUERY PLAN` for `next_interpretation`：`SEARCH runs USING INDEX runs_active (active=?)` + `USE TEMP B-TREE FOR ORDER BY`（**没有**用 `pending_readouts`）；测 2.26–2.39ms。
  - 同一 SQL 加 `INDEXED BY pending_readouts`：`SCAN runs USING INDEX pending_readouts`，0.01ms。`ANALYZE` 后原查询计划仍不变。
- `EXPLAIN QUERY PLAN` for `runs_for`：`SCAN runs`（全表）；同一数据一次 0.16–0.30ms，返回 17 行但要遍历 5,000 行。该调用在 goal 等待设备期间每 420ms 一次。
- 代码路径：`apps/hub/src/goals/mod.rs:120-122` 的 `tokio::time::sleep(420ms)` 循环在 `state.runs.iter().any(|r| r.stage.active())` 为真时继续，每次循环都重新 `goal_snapshot`（`crates/storage/src/goals/control.rs:95-105`）→ `runs_for`。
- （Python 3.12 sqlite3 3.53.1；rusqlite bundled 版本可能略异，但 schema/SQL 相同；上正式用 `EXPLAIN QUERY PLAN` 回归。）

**影响**
- 历史 run 越多，idle 的 readout 轮询（650ms 一次，`apps/hub/src/devices/readout.rs:44-57`）和等待设备的 goal 轮询越慢，而且全程持有全库唯一的 `std::sync::Mutex`。1 万条 inactive runs 时每次约 2–5ms，乘以 1.5 次/秒；这是随历史线性增长的常驻开销，且会和 UI 的 overview/thread 查询争锁。

**建议**
- 最小：在 `next_interpretation` 的查询加 `INDEXED BY pending_readouts`（或改写成能确定选中该 partial index 的形式），并用 `EXPLAIN QUERY PLAN` 测试固定下来；注释与计划要对上。
- 给 runs 增加按 message 的索引（例如 migration 24：`CREATE INDEX runs_by_message ON runs(message, rowid)`），或在 `runs_for` 里带上 `space` 并用现有 `runs_thread(space,message)`（`002_runs.sql:14`）；把 `propose` 的 count 也一起改。
- 若不想动 schema，至少把 goal 的 420ms 轮询改为「收到 run 状态变更通知才查」（与 F1 的 watch/Notify 一起做）。

### G2 中：搜索是全量 `instr(lower(...))` 扫描，随数据线性变慢

**位置**：`crates/storage/src/spaces.rs:172-250`（核心 SQL 在 191–218 行，`instr(lower(m.body),?2)` 等）。它 UNION 扫描 `messages` 全文、`documents` 名、`revisions.extracted`（每条最多 400,000 字符）、`visible_notices`、`memories`；没有 FTS5，也无按关键字索引。

**证据（合成 SQLite 实测）**：80 个 spaces、600 条 message、300 个 revision、`extracted` 合计 27,002,590 字符（约 27MB）：`search_page` 每次 40.6–52.1ms（查询 `needle299` / `needle100` / `unique599` / 不存在词都差不多），限定 `space007` 仍 42.3ms。`EXPLAIN QUERY PLAN` 明确有 `SCAN m`、`SCAN r`。

**影响**：这是 27MB 合成文本；用户全量资料/长对话越大越慢，并且是同步在 `spawn_blocking`（`commands.rs:439-449`）里、持全局锁的查询，搜索框每敲一个字（如未防抖）会放大。首切片（首轮 DeepSeek 对话）不含搜索，可后置。

**建议**：迁移搜索功能时再评估 FTS5（trigram 分词对中文；或按 token 预索引）／在文档数超阈值前不做复杂索引；先加查询耗时日志与前端防抖。不要为此现在重做全文 schema。

### G3 中：多个 220–650ms 的 DB 轮询；每个等待中的 goal 约 7 次查询/秒

**位置/频率**
- `apps/hub/src/goals/mod.rs:54-61`：`monitor` 每 **220ms** 调 `goal_live`（`crates/storage/src/goals/control.rs:107-112`）；`work` 在设备 run active 时每 **420ms** 调 `goal_snapshot`。→ 一个等设备的 goal ≈ 4.55 + 2.38 ≈ **6.9 次查询/秒**。
- `apps/hub/src/engine.rs:215-222`：`until_stopped` 每 **300ms** 调 `db.active(id)`；每个正在流式回答的普通 turn 3.3 次/秒。
- `apps/hub/src/devices/readout.rs:44-57`：每 **650ms** 调 `next_interpretation`（1.5 次/秒，常驻）；`analyzing` 期间每 350ms（`:30-33`）。
- `apps/hub/src/inbox/briefs.rs:22-29`：简报运行期间每 600ms 调 `accepts_brief`（`links` 锁 + `brief_allowed` DB 查询），最长 150s → 最多约 250 次。
- `apps/hub/src/devices/jobs.rs:334-342`：每 2s 执行一次写事务 `expire_runs`；`apps/hub/src/inbox.rs:13-53`：每 12s / 15 分钟各一轮。

**影响**：都是「在 async 任务里直接拿 `std::sync::Mutex<Connection>`」的同步查询，每次还可能与 UI 的 overview/thread 查询争用同一把锁；活跃 goal/回答越多线性增加。单用户低并发下可接受，但它是 G1/G5 的放大器。

**建议**：用已有的 `clock` watch 或新的 `tokio::sync::Notify`/per-id watch 触发，写入提交时通知；例如 `until_stopped` 直接等 stop 的 Notify（`stop` 返回值本来就能知道是否命中）；goal_live/snapshot 等 `write()` 后 `notify_waiters()`。先保留 20s 的安全超时兜底。不要把轮询改成新 HTTP 推送协议。

### G4 中：流式回答每 100ms 全量回写正文并 bump 全局 revision（`synchronous=FULL`）

**位置**
- `apps/hub/src/assistant/mod.rs:407-424`：provider 的部分文本回调里，距上次 ≥100ms 就 `text.clone_into(body)`，并 `self.db.stream(id, body)`；成功则 `self.changed()`。
- `crates/storage/src/turns.rs:834-841`：`stream` 是 `UPDATE messages SET body=?1 WHERE id=?2 AND phase='running'`。
- `crates/storage/src/lib.rs:177-187`：`Store::write` 每次有变更就 `bump()`（第二次 UPDATE），再 commit。
- `crates/storage/src/lib.rs:100`：`PRAGMA synchronous=FULL`（WAL 下每次 commit 都 fsync WAL）。

**影响**：一个 20 秒的回答约 200 个 tick；每个 tick 重写一次越来越大的完整正文 + bump + fsync。正文/前缀越大，写放大越明显（SQLite 每次 UPDATE 要写完整新值；WAL 只能整页/整行追加），同时 revision 每 100ms +1，所有 `/api/changes`  watcher 被唤醒→（若按 proposal）overview/thread 全量刷新被节流后仍造成 CPU/IO 波峰。当前未做真实长回答的基准，归「渐进」。

**建议**：把进度回写节流到 250–500ms（或只在内存流式显示、在 stop/complete 时落库，代价是进程崩溃丢失最后一段）；`stream` 成功提交后避免额外的 `bump`（进度展示重要但 revision 频率可降）或让 `changed()` 以节流方式合并；用 `p95` 长回答实测再定阈值。

### G5 中：async 路径直接同步拿全局 `Mutex<Connection>`；长事务可堵住 3 个 runtime 线程

**位置（典型的几处，不是全部）**
- 锁本体：`crates/storage/src/lib.rs:52-59`（`Arc<Mutex<Connection>>`）、`:172-176`（`lock()`）；runtime 只有 3 个工作线程（`apps/hub/src/lib.rs:119-125`）。
- 明显在 async 请求/后台任务中直接同步 DB：`apps/hub/src/devices/jobs.rs:179-251`（`worker_message` 在 async 中调 `next_job`/`withdraw_tools`/`unavailable`/`received`/`grant`/`report` 等，还拿着 `links` 锁）、`apps/hub/src/goals/mod.rs:56-58,114-115`（每 220/420ms 的 `goal_live`/`goal_snapshot`）、`apps/hub/src/inbox.rs:68,81,96,113`、`apps/hub/src/devices/readout.rs:52`、`apps/hub/src/assistant/mod.rs:416-424`（流回调里 `stream` + `changed`→`revision` 都是 sync）、`apps/hub/src/lib.rs:89-99` 的 `changed()`、`apps/hub/src/commands.rs:313,344,354,388-405,417-421`（特殊分支）。
- 主要写入用 `spawn_blocking` 是对的（`commands.rs:425-449` 等），但长事务仍会独占锁：`crates/storage/src/turns.rs:559-815` 的 `Store::write` 闭包（`begin`）里调用 `context`（`turns.rs:218-479`：多次查询、拼取最多 18,000 字摘录、24 条历史等）；`crates/storage/src/backup/mod.rs:166-173`（restore 全量导入）；`crates/storage/src/documents.rs:305-333`（`upload_import` 可插 12 份内联文件）；`crates/storage/src/parts.rs:233-251`（仅逐个文件短暂拿锁，内部 `prepare_part` 读最多 1.6MB 前缀），这些事务期间任何 runtime 线程上的 sync 调用都会阻塞等待。

**影响**：这是 std Mutex 的阻塞，不是死锁；但一旦 `spawn_blocking` 的 `begin`/restore 持锁几十到上百 ms，恰好在 3 个 runtime 线程上同步查询的请求、`changed()` 或 long-poll 唤醒就会把线程占住，HTTP 响应与其他后台任务一起停顿。新 Slint Gateway 会与 Hub 共用一个 runtime（proposal §4.1/§5.1），所以首个切片联调时应把它作为测量项。

**建议**：第一优先不是重写：给 `begin`/restore 加耗时日志与并发测试；把所有 `async fn` 中可能拿到长锁的同步 Store 调用包进 `spawn_blocking`（或把 Store 变成单线程 DB actor / 连接池+spsc——这是后话）。现有的「网络调用不在事务内」原则保持（`crates/storage/src/lib.rs:1` 的约定，实际也如此）。

### G6 中低：71 个 `Command` 变体 × 至少 4 处手写分派／allowlist，缺编译期一致性

**位置/证据**
- `apps/hub/src/commands.rs:10-297` 的 `Command` enum 共 **71** 个变体（脚本统计）；`execute_as`（303–452）与 `local`（454–659）都要同步维护。
- `apps/hub/src/devices/inbound.rs:191-262` 的 `allowed(&Command)` 是远端设备允许列表；`apps/hub/src/devices/proxy.rs:12-25` 的 `phone_setup` 是 Android 本地设置允许列表；`apps/hub/src/server.rs:144-156` 的 `handle` 还有一条 ChatGPT action 白名单。
- 这些列表都是 `matches!/match`，编译器不能检查「新命令是否已分类」；`allowed` 是默认拒绝（fail-closed），所以漏掉主要是新功能在远端/手机上莫名 403，而不是越权。
- 另外，同一个 `Chatgpt` op 在本地 HTTP 走 `browser_action`（`server.rs:144-156`）、在远端设备走 `inbound::command → plan_action(Some(actor))`（`inbound.rs:399`）、在本地 `client_action` 走 `execute → plan_action(None)`（`commands.rs:332`）：三条路径语义不同（见 F2），是这套手写分派最容易出错的地方。

**建议**：不要现在为 71 个命令重构。新增命令时用一份小元数据（例如 `Command::capability()` 返回 `Local/Remote/AndroidSetup`）或在测试中做「所有 op 一一列出、HTTP 与 in-process 一致」的对照；至少把 `server.rs` 的 ChatGPT 本地特例收进 F2 的共享顶层入口，并说明与远端路径 `plan_action(Some(actor))` 的关系。

### G7 中低：启动恢复漏 `topic_batches.state='pending'`，崩溃后占用额度并排除 anchor 最多 180 天

**位置**
- `crates/storage/src/inbox/review.rs:163-177`：`reserve_topic_review` 插入 `topic_batches(state='pending')` 与若干 `topic_review` 行；`:111-190` 是选批次的整个事务。
- `crates/storage/src/inbox/review.rs:64-70` 的 `usage` 用 `count(*) FROM topic_batches WHERE started>?1`（**包括 pending**）限制 `model_daily`；`:195-228` 的 `finish_topic_review` 是唯一把 pending → 终态的地方。
- `crates/storage/src/lib.rs:129-155` 的启动恢复处理了 receipts/parts/goals/briefs/readout/inbox_calls/messages，**没有**处理 `topic_batches`。
- 清理只在 `review.rs:164-166`：`DELETE FROM topic_batches WHERE started<?1`（180 天窗口；`pub const INTEREST_WINDOW: i64 = 180 * DAY` 见 `crates/domain/src/inbox.rs:14`）；`topic_review.anchor` 是主键（`016_inbox_model.sql:9-11`）且 `reserve_topic_review` 会 `NOT EXISTS topic_review` 排除 anchor（`review.rs:132`）。

**影响/复现**：`reserve_topic_review` 返回 job 后、`finish_topic_review` 前进程被杀（用户关闭/崩溃很常见，模型调用可长达数十秒）。重启后该 batch 永远是 pending：当天的 `usage` 少 1 个名额（24h）；该批最多 12 个 anchor 在 `topic_review` 中，直到 180 天的清理或用户修改话题模型设置（`review.rs:52` 清空 `topic_review`）前都不会再被选入。多次崩溃可累积。

**建议**：在 `Store::with_secret` 的恢复事务里把 `state='pending'` 的 `topic_batches` 关闭为 `failed`/`discarded`（并清掉对应 `topic_review`，或保留计入额度但允许其 anchor 重选）；至少 `UPDATE ... SET state='failed' WHERE state='pending'`，与 `inbox_calls` 的 `started→failed` 一致。补一条「pending batch → 重开 Store → 不再阻塞」的测试。是否重试该模型调用由产品决定（现在代码不重试，符合省费原则）。

### G8 中低：后台 `tokio::spawn` 的错误/panic 基本无监督，失败后功能静默停摆

**位置**：`apps/hub/src/inbox.rs:13-54`（两个 `tokio::spawn` 循环；第一轮的 `if let Ok(Ok(n))` 直接丢掉两层错误，第二个 `eprintln!("助手暂时无法更新。")` 不区分原因）；`apps/hub/src/devices/readout.rs:44-57`、`apps/hub/src/devices/jobs.rs:334-342`、`apps/hub/src/goals/mod.rs:348-350`（`AdjustGoal` 里的 `tokio::spawn`）、`apps/hub/src/lib.rs:110-114` 等都未保存 `JoinHandle`，也没有重启/健康标志。`goals/mod.rs:20-26` 只在 pause 保存失败时 `eprintln`。
**影响**：后台循环如果 panic/遇到持续 DB 错误，只有那一个任务消失（或每 15 分钟打印一行）；用户看到的是「提醒/收件箱/readout 不再更新」，没有可诊断状态。
**建议**：保留 `JoinHandle` 在 App（或 supervisor），给循环外层加 `catch_unwind`/日志与退避重启；至少把 `eprintln!` 换成带错误链的结构化日志并对 DB 错误做可见健康状态。不要为此改业务状态机。

---

## 3. 现状可保留（已守住的架构资产）

1. **依赖边界干净**：`crates/storage/Cargo.toml` 只依赖 domain/protocol 等，不依赖 hub/providers；`crates/providers` 不依赖 storage；`apps/hub/src` 里 grep `rusqlite|query_row|Connection::` 为 **0**（只有 `execute(...)` 是自身方法名）。Hub 是唯一数据所有者，SQL 全在 storage。不要为迁移拆散/复制它。
2. **Store 外观是合理的**：45 个 storage 源文件按领域分模块，`Store` 是组合门面（`crates/storage/src/lib.rs:52-59`）；没有发现「一个函数包办全部业务」的必拆对象。真正复杂的是四个已隔离的状态机（turns / runs / goals / readout）与历史数据兼容，不是缺少架构。
3. **事务/并发核心是正确的做法**：全局单连接 + `Mutex` + `IMMEDIATE`，写事务只在 storage 内、网络调用不在锁内（`lib.rs:1,177-187`）；`total_changes()` 变化才 bump revision；`commands` 幂等（`turns.rs:557-571,801-804`）；审批/授权靠条件 UPDATE 和 UNIQUE；有真实多线程 barrier 测试（`crates/storage/tests/device_run.rs:104-139`、`journeys.rs:430`、`goals.rs:88` 等）。G5 的改进是「调度边界」而不是推翻这个模型。
4. **数据持久性与恢复**：迁移前 `backup` + `quick_check`（`lib.rs:106-121`），每步 migration 单独事务（123-128）；WAL/synchronous=FULL、foreign_keys/trusted_schema（99-100）；启动恢复把未完成状态改为 interrupted/paused/failed（129-155）；备份「先 inspect 再 transaction 重放、两次验证」、allowlist records、PBKDF2 600k + AES-GCM STREAM 且测试截断/篡改（`crates/storage/src/backup/*`）。这些覆盖了大多数真实数据损坏场景。
5. **Provider 超时/错误/重试边界清楚**：显式 `retry(never)`（`crates/providers/src/lib.rs:174`）、redirect none（171）、connect timeout 12s（172）、普通 client 总 600s + read 150s（178-180）、持久 goal client 24h 由 goal monitor 的 deadline 取消（`goals/mod.rs:54-61`）；`response_status` 把 401/403、402/429、404/405、408/504、5xx 分开（`lib.rs:89-98`）；`limited` 限制响应体（156-165）；`check_turn` 只有明确的能力拒绝才回退（101-154）；现有 16 个 provider 单测分布在 models/request/search/stream/tools。**没有自动重试**是刻意的省费/不重复副作用设计，应保留。
6. **认证/安全边界总体严谨**：loopback `protect` 要求精确 Host、Origin（若有）、常量时间 Bearer、CSP/no-store（`server.rs:66-96`）；`active.lock` 单实例（`lib.rs:65-73`）；paired TLS 自签证书钉住、TLS1.3、仅 numeric-address、no proxy/redirect、每设备 43 字符 token 只存 SHA-256 常量时间比较（`devices/tls.rs:139-210,444-461`）；远端 `trusted_device` 每请求重认证、`command` 前后重认证（`devices/inbound.rs:175-190,382-414`）；工作区 epoch `x-workspace` 校验贯穿 proxy（`devices/proxy.rs:97-108` 等）；密钥仅 vault 密文 + DPAPI（`vault.rs`），不返回给客户端；外网读取做地址归一/公网性检查（`public.rs` 的 `global` 与测试）。这些不要动。
7. **备份/迁移与「旧数据不迁移」决策相容**：ADR 0004 只换前端、不保旧协议/旧数据；当前 SQLite schema 有 `user_version` + migration 备份可保留。不要借本次迁移重构 schema；G1 若要做，是单独小 migration。

---

## 4. 测试盲区（按价值排序）

现有测试量并不小：storage 源内 15 + 集成 54 = 69 个测试；hub 源内 44 + 集成 11 = 55；providers 16。强项是 storage 的状态机、幂等、审批/回执、备份和 `device_run` 的多线程并发测试。盲区：

1. **通知/长轮询完全没测**：全 hub 没有对 `/api/changes`、`/v1/changes`、`App::changed()`、watch 唤醒的测试（grep `changes|changed\(\)|send_modify` 只命中 src，无 tests）。F1 的两个反例可直接写成回归测试。
2. **迁移路径没测**：测试中没有使用 `MIGRATIONS`、`user_version` 或 `before-schema` 的文件；一次坏 migration / 升级备份逻辑不会被 `cargo test` 捕获。至少测「v=N 数据库 → open 生成备份 + user_version=N+1 + 数据仍在」和「v>len 拒绝」。
3. **Providers 的真实 HTTP 传输层没测**：16 个 provider 测试全是 decoder/request/搜索解析/tools；没有测 `response_status` 分类、`limited` 超限、连接/读取超时的 `Fault` 分类、非 JSON 响应、SSE 截断、`NoPersistent` 回退、redirect/重试不出站。可加 wiremock/httpmock 的本地 axum 路由（hub 已有这种 pattern）。
4. **Hub 的编排/超时/后台任务缺测**：只有 11 个 HTTP 集成测试；没有覆盖 goal driver 的 monitor/timeout/取消、inbox loop、readout 队列、后台任务 panic 后的状态；现有 storage 测试不经过 tokio 调度，因此 G3/G5 的同步阻塞与取消延迟没被触发。
5. **查询计划/长历史性能没有回归**：G1 注释说用了 partial index，但 `EXPLAIN QUERY PLAN` 不会用；建议对最热的 3 条轮询查询做 plan 断言或基准门槛。
6. **新 Gateway 的合同未定**：没有「同一命令经 HTTP 与 in-process 返回/错误一致」的测试；F2 的 ChatGPT 登录编排与错误分类尤其需要一致性测试。

---

## 5. 优先顺序（建议，不是后端重写计划）

1. **接 `client-core` 之前**：F1（通知统一）→ F2（共享 dispatcher + 类型化错误）→ 两条合同测试。工作量小，不改 schema。
2. **第一个 DeepSeek 对话切片联调时**：用真实/合成长回答测 G4（流式 100ms 回写 + FULL fsync）与 G5/G3 的 p95/卡顿；若确有瓶颈，按 G3→G4→G5 的顺序做小改，不做新协议。
3. **搜索/资料/目标/通知按功能重新进入 Slint 时**：先修随该功能暴露的问题：G1（goal/readout 查询计划）、G2（搜索，迁移该功能时再评估 FTS）、G7（topic review 恢复）、G6（加命令时补分类元数据与测试）。
4. **一直保留**：单个 Hub/Store 所有权、SQLite 事务模型、备份/恢复、provider 不重试与超时、loopback/TLS 认证。

---

## 附：关键事实索引（方便复核对齐）

| 事实 | 位置 |
|---|---|
| `changed()` 只在 revision 增长时发 watch | `apps/hub/src/lib.rs:89-100` |
| `save_device_settings` 仅 `publish` 时 bump | `crates/storage/src/devices.rs:30-41` |
| `publish` 条件只含 client_access / host.device | `apps/hub/src/devices/mod.rs:339-342` |
| 强制唤醒的工作区写法 | `apps/hub/src/devices/control.rs:129,469,488,578` |
| HTTP-only 的 ChatGPT 路由特例 | `apps/hub/src/server.rs:144-156` |
| `client_action` 直接进 `execute`/`plan_action` | `apps/hub/src/devices/proxy.rs:112-130`、`apps/hub/src/commands.rs:332` |
| HTTP 结果错误映射 | `apps/hub/src/server.rs:159-181` |
| 全局 DB 锁 & 3 个 runtime 线程 | `crates/storage/src/lib.rs:52-59,172-176`、`apps/hub/src/lib.rs:119-125` |
| `begin` 的大事务/上下文 | `crates/storage/src/turns.rs:541-816`、`:218-479` |
| readout 查询 & 注释宣称的 partial index | `crates/storage/src/runs/readout.rs:101-106`、`021_result_reading.sql:2` |
| `runs_for` / goal_snapshot 420ms | `crates/storage/src/goals/mod.rs:98-103`、`apps/hub/src/goals/mod.rs:112-128` |
| 流式 100ms 回写 | `apps/hub/src/assistant/mod.rs:407-424`、`crates/storage/src/turns.rs:834-841` |
| `synchronous=FULL` | `crates/storage/src/lib.rs:100` |
| 搜索全文扫描 | `crates/storage/src/spaces.rs:191-218` |
| 启动恢复范围（无 topic_batches） | `crates/storage/src/lib.rs:129-155` |
| topic review 状态 | `crates/storage/src/inbox/review.rs:111-228` |
| 迁移备份 + migration 事务 | `crates/storage/src/lib.rs:94-128` |
| 备份 inspect/restore 两阶段 | `crates/storage/src/backup/mod.rs:134-173` |
| provider 超时/无重试/大小限制 | `crates/providers/src/lib.rs:156-185` |

### 合成基准复现要点

- 工具：Python 3.12 / sqlite3 3.53.1；依次执行 `crates/storage/src/001_init.sql` … `023_imports.sql` 的全部 SQL 到内存库；然后：
  - 5,000 条 `runs`（`active=0`, `readout.phase='complete'`）+ 1 条 `readout.phase='pending'`；执行 `EXPLAIN QUERY PLAN SELECT id FROM runs WHERE active=0 AND json_extract(data,'$.readout.phase')='pending' ORDER BY due LIMIT 1`，对比加 `INDEXED BY pending_readouts`；插入时每条 `data` 约几百字节 JSON。
  - 80 个 spaces + 600 messages + 300 revisions，每条 `extracted` 200,000 字符；计时 `search_page` 的 SQL 文本（`spaces.rs:191-218`）。结果为单次 40.6–52.1ms（5 次不同关键词），非批量/缓存后数字。
- 这些数字用于说明「随历史线性增长」的方向与量级；真正决策请在目标机器用 `rusqlite` 的 SQLite 版本跑同一 `EXPLAIN QUERY PLAN`，并用真实（或匿名化）数据量测 p95。
