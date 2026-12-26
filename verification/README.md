# 附件、协作文稿、远程计算与并发规则的独立验证

在仓库根目录运行。检查器会验证 Lean 证明，重放要求出现的反例，再穷尽三个有限模型。它只在临时目录运行工具，不启动主服务、不打开工作区数据。应用回归需要另外执行。

```sh
python3 -B verification/check.py --traces
python3 -B -m unittest discover -s verification -v
```

第一条适合 Ubuntu x86-64 CI，要求 Python 3.10+、Java 17+、curl、GNU tar 和 zstd。Windows x64 用 `python -B verification/check.py`，使用 Python 自带的 ZIP 解压。默认每次都从 GitHub 下载工具，临时空间建议留 2 GB。`--traces` 打印反例的每一步，可省略。

Linux 下 Python 3.12 通过 GNU tar 调用 zstd。Python 3.14 没有安装 zstd 命令时改用标准库流式解压。WSL 建议将 `TMPDIR` 指向有足够空间的 `/tmp` 并使用 Linux 版 Java，Windows 版 Java 可能无法解析 WSL 网络路径。可用 `JAVA` 显式指定本机 Java 可执行文件。

无网络时加 `--archives DIR`。将下列两个原始文件放在同一目录，无需解压。也可在 CI 缓存这两个文件，每次仍会核对 [SHA-256](toolchain.py)。

- [Lean 4.22.0 官方发行包](https://github.com/leanprover/lean4/releases/tag/v4.22.0)，选择 `lean-4.22.0-linux.tar.zst`（394 MB）或 `lean-4.22.0-windows.zip`（554 MB）。
- [TLA+ 1.8.0 官方发行包](https://github.com/tlaplus/tlaplus/releases/tag/v1.8.0) 中的 `tla2tools.jar`（4.5 MB）。

脚本每次都重新编译并检查模型。只有末行出现 `PASS: proofs, examples, 8 counterexamples and 3 exhaustive models` 且退出码为 0 才算通过。网络或依赖缺失、工具报错、旧故障不能重现、缺少证明、时序检查未执行或状态数偏离基线都会失败。第二条命令只检查验证脚本识别缺失证据的能力，不能单独用来验收模型。

## Lean 证明了什么

### 附件与同版副本

[Attachments.lean](Attachments.lean) 固定任意一个不复用的附件编号和一个连接，状态从已创建、尚未传入内容的附件开始。数据和请求可取任意自然数，操作列表长度不设上限。按事件归纳，11 条公开定理覆盖下列规则。

- 写入限当前连接、同一附件和对话、上传者、上传阶段和正确偏移。每块携带仅供证明的写入者标记。进入草稿、排队或已发状态时，分块内容与预期完全相同。
- 彻底删除后，无论重试、断开、重连、提交或恢复多少次，该编号始终没有分块且不可读。断连前的请求不能用于新连接。其他已授权设备可读同一范围的已发附件，不能读上传者的草稿。
- 同版副本只保留已发或随已接收消息排队的附件。即使输入已有失去父记录的分块，复制也会排除它。恢复不带回原连接的操作权。重新配对属于另一次授权。

[Examples.lean](Examples.lean) 另有 20 个具体例子，包括有效续传、错误房间、相同长度不同尾块、仅有草稿和连续两次复制。它们防止一律拒绝或清空也能满足部分安全性质。运行时以 `-t0` 检查导入并将警告视为错误，逐项检查 [#print axioms](https://lean-lang.org/theorem_proving_in_lean4/Axioms-and-Computation/)，只接受 Lean 的 `propext` 和 `Quot.sound`。信任基础包括官方工具链、Lean 内核及这两项基础公理。

这里把上传偏移按块计，提交用内容相等抽象整文件校验。模型假定设备身份已核实，授权范围、连接代次和删除事件输入正确，每次事件原子生效。连接代次是区分旧请求的逻辑标记，不要求线上协议有同名字段。备份只涉及取样时的状态，无法追溯抹去删除前已另存的副本。换版从空数据开始，跨版本迁移不在证明范围。

### 协作文稿

[Retention.lean](Retention.lean) 从一份已保存的稿件出发。6 条定理覆盖任意有限序列中的普通对话彻底删除、项目解散和操作受阻。9 个示例同时检查允许和拒绝的路径。检查器单独报告 `manuscript retention, 6 proofs and 9 examples checked`，上述公理检查同样生效。

- `saved` 比较稿号、当前版号、每版各段正文和保留标记、打印版 HTML 与纸质标记。删除讨论可以解除来源和未采纳建议，不能撤销已合入的改动。示例从第 1 版原稿到第 2 版合稿，再到第 3 版独立手改并打印。`rewindV1` 验证删贡献者后退回第 1 版会违反预期。
- `editorsAfter`、`oldRoles`、`lastEditor` 核对原对话入口。仍有编辑入口时，未删除的编辑、只读与无入口对话各自保持原权限。`widerAccess` 检出解散项目后把只读或无关对话当作编辑者的错误。
- `isolated` 核对最后一个编辑入口消失后清空引用、脱离原项目，只有新建的私人入口能编辑。模型用独立标识表示这个入口，假定实际分配的新编号不会复用。`discardExactly` 另验整稿删除。通过外层检查后，须选中该私人入口，并明确确认匹配的稿号和当前版号。漏确认、错稿、旧版及正确确认都有对照。

输入只包含同一访问域内合格的编辑链接和所有者可见的只读引用。模型不计算 SQL 可见性、项目内的模型发现权限、编辑入口优先级或临时回收站状态。移动、隔离、其他编辑入口暂不可用等冲突可以阻止操作，`blocked` 表示事务未生效，冲突识别由实现测试验证。操作间不插入新编辑。普通删除与单独撤销已交办任务的依据分开，后者可能撤回依赖该依据的派生版本，超出上述定理。

### 远程计算与回执

[Dispatch.lean](Dispatch.lean) 检查同一轮内任意长度的操作序列，另报 4 条定理与 5 个例子。对照 [Pool::submit 和 drain](../apps/chat-service/src/execution.rs) 及[派发许可](../apps/chat-service/src/execution/remote.rs)。

- `once` 检查同一逻辑调用只登记一次。实现优先取 `callId`，缺失时才用 RPC 编号。`sealedTurn` 检查已派发的计算进入未确认状态后，本轮即便重连或换调用编号也不得新登记，迟到结果不能把该计算改成成功。此前已登记的另一项计算可以独立完成。用户核对后另发一条消息会开始新一轮。
- `commitGuard` 和 `needsReceipt` 要求对应计算在等待结果时，主服务已验证完整的成功结果才能新增确认。仅执行端发出结果、重连或回复完成都不足以确认。示例另查重复请求、不同计算并存和新一轮成功。
- 模型把登记、丢失回执和验证成功分别抽象为原子事件，假定调用编号、轮次、设备身份与回执判定正确。它不检查网络帧、并发事务或权限，也不保证进程实际启动、一定完成或实体动作只发生一次。不能据此推断所有换号请求都会被拦截，尤其是第一项仍在进行时。

## TLC 检查了哪些交错

[check.py](check.py) 为每项生成独立配置。单工作线程进行广度优先搜索，固定指纹多项式 0、种子 19 和 256 MiB Java 堆。状态指纹有碰撞可能。修改模型后须审查新轨迹和覆盖，再更新数目。

| 有限模型 | 边界与性质 | 生成数 / 不同状态数 |
| --- | --- | --- |
| [Upload](Upload.tla) | 甲的两块上传，乙删除或尝试续传。比较尾块先到和删除先完成。每个状态核对副本筛选，另验提交后的备份与恢复 | 30 / 23 |
| [Reading](Reading.tla) | 一次滚动、一次同对话的匹配回执、两把互斥锁。两条路径均按 `LINK` → `READER` 嵌套取锁。检查持锁区间和互斥性，并验证两个回调都能结束，最终保存位置与内存一致 | 45 / 37 |
| [Download](Download.tla) | 一个容量为 2 的输出队列、3 块下载和另一端的一次查询。下载方可以永远不读，独立查询仍须最终收到回答 | 61 / 27 |

### 阅读位置与回执的持锁区间

对照 [direct.rs](../apps/slint/src/direct.rs) 和 [Reader](../apps/slint/src/resume.rs) 的真实作用域。`GuardLayout` 在正确模型中逐步比较持有的锁，能识别同样可以完成、但提前释放一把锁的变异。负例关闭这项检查，让错误锁序走到死锁，让提前释放走到保存值不一致。脚本不自动提取 Rust 的锁序，需要人工对照代码。

| 路径 | 只持有 LINK | 同时持有 LINK 和 READER | 先释放哪把锁、接着做什么 | 最后释放 |
| --- | --- | --- | --- | --- |
| `remember_position` | 取到 LINK 后等待 READER | 发送滚动位置 | 显式释放 LINK，持 READER 调用 `moved` 并保存位置 | READER |
| `accepted` | 查找匹配的待发记录 | `accepted` 更新位置，借用返回值直到保存完成 | 释放 READER，持 LINK 清理待发记录 | LINK |

模型只看同一房间的一次已连接滚动与一次命中待发编号的回执。位置用不同标记表示，允许任一操作先执行。`FinalPosition` 检查双方完成时保存值等于最后一次内存更新。`Progress` 假定临界区操作均能结束，持续可执行的任务最终会被调度。磁盘写入失败、掉线、迟到历史页、其他锁与多个连续回执要另验。改动实际临界区时，同时核对两条路径的取锁、借用寿命、显式释放与作用域结束，不能只看死锁检查是否通过。

### 附件和下载的抽象边界

- **上传与副本。** 实现会清除已删除上传的连接槽位，`append_upload` 还在事务里复核上传者、目标和状态。模型故意让旧槽位留到尾块到达，单独检验即使槽位过期也不能追加。模型比较父记录筛选后的分块集合，未模拟 SQL 事务、启动清理、临时移入回收站后的续传、项目共享附件或真实文件摘要。对话附件与项目资料的适用范围不能互换。实际删除交错和已有孤块的过滤分别对照 `test_late_part_after_purge_never_reaches_storage_or_copies` 与 `test_copy_removes_preexisting_orphans_on_both_backup_and_restore`。
- **下载与调度。** `pump_downloads` 每轮至多处理 4 个队列项，每项至多一帧（数据片不超过 48 KiB）。通过 `try_send` 和写入窗口让慢端让出服务循环，窗口由写线程写完一行后重置。模型以 `Inline = FALSE` 表示另一端无需等待下载完成即可响应。容量 2 是构造阻塞的测试值，实际套接字输出队列容量为 256。没有模拟窗口唤醒、满队列帧重试、权限复核、失败终帧、调度批次或套接字超时。模型只对持续可执行的入队和回答要求弱公平，不假设消费会发生。结论不提供响应时限，也不覆盖不限数量的客户端。

### 反例验收

八个负例必须出现约定的[退出码](https://github.com/tlaplus/tlaplus/blob/v1.8.0/tlatools/org.lamport.tlatools/src/tlc2/output/EC.java)和轨迹。六项违反不变量（12），另两项为死锁（11）与活性违反（13）。

| 名称 | 必须观察到的结果 |
| --- | --- |
| `late-copy` | 首块 → 回收站 → 打开 → 彻底删除 → 尾块仍获确认 → 提交失败 → 备份含尾块 → 恢复仍含尾块 |
| `late-row`、`late-ack` | 只放松追加检查，分别发现失去父记录的分块和错误确认 |
| `dirty-copy` | 只恢复旧的过滤条件，注入的孤立分块混入副本 |
| `wrong-device` | 故意允许另一台设备接管上传，断连后乙取得甲的槽位。这是人为改坏的条件 |
| `lock-cycle` | 旧滚动持 READER 等 LINK，匹配回执持 LINK 等 READER。检查死锁轨迹的最终持锁者 |
| `stale-save` | 故意让滚动更新位置后先释放 READER，再保存先前复制的位置。回执已更新并保存后，迟到的滚动覆盖了新值。该变异用于检查保存顺序 |
| `blocked-loop` | 在处理查询的同一个循环中等待写入，队列已满且另一端查询一直待处理 |

## 与实际实现交叉核对

下表是集成回归的操作与断言。形式化结果无法代替 Rust、SQLite、实际网络和界面测试。所有样本都应使用同一版、隔离目录、合成数据。

| 路径 | 操作 | 独立观察点 |
| --- | --- | --- |
| [分块与提交](../apps/chat-service/src/materials.rs)、[彻底删除](../apps/chat-service/src/lifecycle.rs)、[连接槽位](../apps/chat-service/src/main.rs) | 甲传首块后保持连接。乙把同一对话移入回收站，打开并彻底删除。甲再传带唯一标记的 38 字节尾块并提交。另试先到尾块再删除 | 删除后尾块不得确认新偏移。提交失败后也要查原库，不能只看错误提示 |
| [同版复制](../tools/pa_maintenance.py)、[现有备份测试](../tools/test_pa_maintenance.py) | 生成并恢复删除后的备份。另放普通未完成上传、独立草稿、已发附件和有排队记录的附件。再用带孤块的合成库单独测过滤 | 原库、备份、恢复库都查下方 SQL 和尾块标记。普通未完成上传允许留在原库，副本中没有它和独立草稿，已发与排队附件逐字节保留 |
| [续传](../apps/chat-service/src/materials.rs)、[设备](../apps/chat-service/src/peers.rs) | 甲断开后由乙尝试接续，再由甲用同名不同内容、正确原件重试，另验撤销授权和旧连接 | 乙不能取得甲的进度或草稿。只有正确原件可以续传，失效连接不得追加或读取 |
| [滚动](../apps/slint/src/client.rs)、[回执](../apps/slint/src/direct.rs)、[位置](../apps/slint/src/resume.rs) | 同一待发编号，交错触发已连接的滚动和匹配回执，反向再做一次 | 两个回调均完成，最终保存位置与最新内存位置一致，没有误清后续草稿。对照 `scrolling_and_matching_receipts_do_not_block_reconnect`，另验实际重连 |
| [服务循环](../apps/chat-service/src/main.rs)、[输出队列](../apps/chat-service/src/transport.rs) | 甲停读，填满真实发送队列，乙发查询。另做甲正常读取的对照 | 在甲恢复读取前核对乙的响应。对照 `download_tests.rs` 的独立查询、撤权、终帧和慢写端用例，分别记录管理探测、实际下载结果和超时 |

对正常测试库及两个副本执行以下查询，结果应为 0。故意注入孤块的输入库作为反例，先确认查询非零，再检查清理后的副本。

```sql
SELECT count(*) FROM parts p
LEFT JOIN assets a ON a.id = p.asset
WHERE a.id IS NULL;
```

### 交办后换设备接手

在 Linux 上用同版 `agent-chat-service`、系统 Python 3、`bubblewrap` 和 `prlimit`。临时目录须允许执行程序。以下从仓库根目录运行，已有同版二进制时把第一行换成它的路径。

```sh
export PA_TEST_NATIVE_EXECUTOR="$PWD/target/debug/agent-chat-service"
python3 -B tools/test_remote_handoff.py -v
python3 -B -m unittest discover -s tools -p 'test_task_trace.py' -v
```

[交接回归](../tools/test_remote_handoff.py) 也由 Linux 的 `tools/preview/check.py --tools-only` 自动发现。直接执行测试时没有指定服务将报错。普通测试发现允许未配置执行端的环境跳过，跳过不算验收。全程使用独立临时目录、回环网络、两个配对的协议客户端、真实主服务和独立的 Linux 执行端。[模型替身](../tools/fixtures/remote_handoff_model.py) 从实际目录取得资料编号并发起工具调用，不使用账号。

1. 电脑端在一个对话上传项目 CSV，在另一个对话指定计算设备。收到发送回执后关闭电脑连接，手机端从历史和进度核对相同的任务编号。
2. 在执行端报告启动后中断该进程。原设备重连且可用后，重复原调用再换号请求。主服务仍只有一项未确认计算、没有交付文件，手机的计算记录显示未重试。
3. 手机端明确另发一轮，核对同一设备、同一份输入和下载的合计 `454`。切出项目后再次请求原资料及结果，均不得返回文件。逐轮核对数据库、派发记录、执行端启动记录及[诊断报告](../tools/task_trace.py)。启动记录在进入沙箱前写入，不代表已执行到程序的某一行。

`pa trace` 分开显示回复状态与主服务的计算记录。一轮可能有多个步骤或重复回执，报告保留成功和未确认两类观察，不按回执条数推算执行次数。`compute_unconfirmed` 也可能表示请求被拒或程序失败，具体情况回到原对话查计算记录。只有执行端记录或只有派发记录时，报告说明缺少主服务结果记录。上述测试没有启动 Slint 窗口或 Android 系统，不覆盖手机后台、异网切换或真实模型的工具选择。

### 文稿实现回归

- [文稿模块](../apps/chat-service/src/documents.rs) 的 `retention.rs` 和 `tests/retention.rs` 对照删除贡献者、转交已有编辑者及私人整稿确认。用 `tools/test_chat_documents.py` 复验删除顺序、解散项目、备份恢复后的版本与手改，并比较下载的打印字节。另验复用历史段落产生新版本，不影响其他段落。
- [项目测试](../apps/chat-service/src/projects/tests.rs) 的 `purge_preserves_only_existing_document_editors_and_readers` 核对重开后的编辑、只读和无入口对话。另试移出项目或隔离编辑入口，确认操作受阻且恢复范围后仍可用。
- 对照[文稿触发器](../apps/chat-service/src/documents/schema.sql)和[跟进测试](../apps/chat-service/src/documents/tracking/tests.rs)。普通删除先解除修订与讨论的关联。单独撤销任务依据另验 `withdrawn_basis_rolls_back_just_the_derived_versions_and_removes_its_quote`。
