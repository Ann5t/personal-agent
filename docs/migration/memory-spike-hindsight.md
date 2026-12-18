# Hindsight 记忆轮子隔离试验（2026-12-15）

> 时间盒 spike：只新增本文件；不改生产代码、不 commit、不安装系统级不可回退组件。全部测试数据为合成数据，报告不含任何密钥。
> 上游：`hindsightai/hindsight` main @ `6b854ce9345b0b5bdea8084809119729231a8087`（2026-12-15 读取）；PyPI `hindsight-api-slim==1.3.2`。

## 结论

- **可部署、可跑通，但默认不是“即插即用”。** 本机 Windows 用 `hindsight-api-slim[local-onnx,embedded-db]==1.3.2` + 临时 venv 可启动；Docker 因本机没有 Docker daemon 没能验证。
- **只开本地 ONNX embedding + RRF（`LLM_PROVIDER=none`）就能做 chunk 级跨会话检索**：retain 7 个合成会话、recall 20–76ms、`/health` 200；但无 fact 抽取、无 observations、`reflect` 返回 400。本样本 8 个有答案查询 top1 命中 6/8、top2 8/8；默认会把库内 5/5 文档全部返回（无关会话也在列表里）。跨 bank 严格隔离（0 泄漏）。
- **开 DeepSeek `deepseek-flash` 后可抽取事实、后台 consolidation 生成 observations，`reflect` 能按时间把 5000→3000 的更正讲对并给依据**。但裸 `recall` 的 top1 仍是旧的 5000 字 fact，旧 fact 仍为 valid；说明“记忆里能纠正”≠“recall 自动返回最新”。显式 `PATCH state=invalidated` 与 `DELETE document` 都立即生效（已验）。
- **成本/门槛**：200 个包、venv 1,086MB、ONNX 模型约 0.47GB、pg0 约 0.24GB、进程 RSS 约 1.15–1.20GB；热启动 14–24s；LLM 侧 10 次付费调用共 46,165 input / 2,164 output tokens，峰时约 ¥0.055（估）。embedding 本地免费；默认神经网络 reranker 未测（用 `rrf` 关闭）。
- **建议**：作为云端中枢的 sidecar 候选继续验证（优先 Linux 容器 + 外部 PostgreSQL）；但应用层必须自建：来源引用展示、明确的“纠正/忘记”动作、相关性阈值/reranker、budget/异步队列。不要把裸 recall 的 top1 当权威答案。

## 环境、门槛与绕行

| 项 | 结果 |
|---|---|
| OS / CPU / RAM | Windows NT 10.0.26300，Intel Core Ultra 7 255H，16 逻辑核，31.5GB |
| Python | 3.12.14，pip 26.2.1，uv 0.12.17 |
| Docker | CLI 29.8.0 + Compose 5.5.1 存在；`docker version` 的 Server=null，`npipe:////./pipe/dockerDesktopLinuxEngine` 不存在；找不到 `Docker Desktop.exe`、无 Docker 服务 → 容器路线未执行（不是镜像失败） |
| WSL | Ubuntu-26.04 已注册，本次未用 |
| 磁盘 | 可用 275GB（初检） |

### 安装与模型

以下用 `%TEMP%/hindsight-spike` 作为脱敏后的临时目录示例，记作 `$R`。

```powershell
uv venv "$R/venv" --python 3.12
uv pip install --python "$R/venv/Scripts/python.exe" `
  --default-index https://pypi.tuna.tsinghua.edu.cn/simple `
  "hindsight-api-slim[local-onnx,embedded-db]==1.3.2" "hindsight-client==1.3.2"
```

- 直连 pypi.org 第一次：解析 200 包耗时 1m50s，下载 `sentry-sdk==3.1.0` 重试 3 次后超时（约 125s）失败；换清华镜像（`--default-index`）后 53s 成功。
- 关键版本：hindsight-api-slim 1.3.2、hindsight-client 1.3.2、onnxruntime 1.32.0、transformers 5.27.1、pg0-embedded 0.18.1；200 包，venv 1,086MB。
- ONNX embedding 模型 `intfloat/multilingual-e5-small`（384 维）：经 huggingface_hub 的 xet 下载在本机卡在 0 字节 >90s（`HF_HUB_DISABLE_XET` 后仍 0 字节）。改从 ModelScope 同文件下载（约 13s）：`https://www.modelscope.cn/models/intfloat/multilingual-e5-small/resolve/master/onnx/...` 的 `model.onnx`、`tokenizer.json`、`tokenizer_config.json`、`special_tokens_map.json`、`sentencepiece.bpe.model`、`config.json` 放入 `$R/models/multilingual-e5-small/onnx/`，共 492,991,554 字节（约 470MiB）。走本地 `MODEL_PATH` + `TOKENIZER_NAME_OR_PATH`，不再依赖启动时联网下载。

### 启动环境

```powershell
# 两个模式都设置：
HINDSIGHT_API_HOST=127.0.0.1
HINDSIGHT_API_PORT=18888        # LLM 模式用 18889
HINDSIGHT_API_EMBEDDINGS_PROVIDER=onnx
HINDSIGHT_API_EMBEDDINGS_ONNX_MODEL_ID=intfloat/multilingual-e5-small
HINDSIGHT_API_EMBEDDINGS_ONNX_MODEL_PATH=$R/models/multilingual-e5-small/onnx/model.onnx
HINDSIGHT_API_EMBEDDINGS_ONNX_TOKENIZER_NAME_OR_PATH=$R/models/multilingual-e5-small/onnx
HINDSIGHT_API_RERANKER_PROVIDER=rrf     # 关闭神经网络 rerank；日志: RRF passthrough provider initialized (neural reranking disabled)

# 模式一：无 LLM（chunk-only）
HINDSIGHT_API_LLM_PROVIDER=none

# 模式二：DeepSeek（另加）
HINDSIGHT_API_LLM_PROVIDER=deepseek
HINDSIGHT_API_LLM_MODEL=deepseek-flash
HINDSIGHT_API_LLM_BASE_URL=https://api.deepseek.com
HINDSIGHT_API_DATABASE_URL=pg0://hindsight-llm
HINDSIGHT_API_LLM_API_KEY=<由本机安全配置注入测试子进程>
```

启动：`$R/venv/Scripts/hindsight-api.exe --host 127.0.0.1 --port 18888 --log-level info`（LLM 模式 18889）。实际用 `scripts/run_server_nollm.py` / `run_server_llm.py` 以 `subprocess.Popen` 设置 env 后启动（脚本从本机安全配置读取密钥，只传给测试服务子进程，不打印也不另存）。

`GET /health` 返回 200：

```json
{"status":"healthy","database":"connected","db_acquire_ms":0.0,"db_pool_waiting":0,"db_pool_in_use":0,"db_pool_max":100,"db_pool_idle":5}
```

另有 `/metrics`，默认还开 `/mcp/`。本次只 bind 127.0.0.1，未启用认证、未暴露公网；生产要另加鉴权。热启动：无 LLM 24s（17:25:30.366→17:25:54.657），LLM 14s（17:27:44.869→17:27:58.48）；不含首次模型下载。

### 隔离实情（重要）

- venv、模型、脚本、日志、结果都在 `$R`。
- **`pg0-embedded` 不理会 `USERPROFILE`/`HOME` 重定向**：PostgreSQL 18.7 安装与实例被写到真实的 `%USERPROFILE%/.pg0`（本次测试前该目录不存在；271,196,752 字节，内含 `hindsight`、`hindsight-llm` 两个实例，均只有合成数据）。停服后已 `Remove-Item` 并确认不存在；`~/.hindsight` 未创建。需要更强隔离就用容器、VM 或独立 OS 账号；这是本地 pg0 测试的安全注意点。

## 合成中文测试数据

全部虚构（开头的《城市公共政策导论》、人名、日期都是编的）；`document_id` 就是一次“会话”，`metadata={synthetic:"true",session:"<id>"}`，带 `timestamp`。

| bank | 会话文档 | 关键事实（节选） |
|---|---|---|
| A `spike-a-20261215` | `s1-2026-12-01` | 《城市公共政策导论》；“老城区夜间公交接驳”；小组 4 人；正文至少 5000 字；12-20 18:00 前交 PDF |
| | `s2-2026-12-03` | 周三晚 7 点三教 204 讨论；不喝咖啡、爱无糖乌龙茶；“受访者编号+日期”的尾注（不能用脚注） |
| | `s3-2026-12-05` | 更正：字数从 5000 改成 3000，其他不变 |
| | `s4-2026-12-06` | 周末去青禾书店买《海边的卡夫卡》，试桂花拿铁（微糖） |
| | `s5-2026-12-07` | 生日 3-14，橘猫叫“团子” |
| B `spike-b-20261215` | `b1-2026-12-02` | 周航：机器人社团招新 11-30 晚 8 点，工科楼 502，3 台演示机器人 |
| | `b2-2026-12-04` | 周航：储物柜 B-27；《材料力学》复习第三章 |

LLM 模式另用新 bank（`spike-llm-a-20261215` / `spike-llm-b-20261215`），只做 3 次 retain：A 的 s1/s2（同上 5000→3000 更正）和 B 的 b1。

## 实测 A：LLM=none（chunk-only，本地 ONNX + RRF）

7 次 retain 每次 42–63ms（`usage` 全 0）；recall 20–76ms。每个 document 1 个 memory unit（`fact_type=world`，没有 observation）。

| 查询（bank A） | top1 来源 | top1 对? | 说明 |
|---|---|---|---|
| 期末报告正文的字数要求是多少？ | s3 | ✅ | top1 原文“…从 5000 字改成了 3000 字…”；旧 s1 的 5000 字也仍返回（#2） |
| 我们小组的期末报告选了什么题目？ | s2 | ❌ | 正确“老城区夜间公交接驳”在 s1（#2） |
| 我们组约了周几、几点、在哪里讨论大纲？ | s2 | ✅ | 周三晚 7 点、三教 204 |
| 林晓雨平时喜欢喝什么？ | s4 | ❌ | top1 是“桂花拿铁”；“不喝咖啡、喜欢无糖乌龙茶”在 s2（#2） |
| 报告里引用访谈要用什么格式？ | s2 | ✅ | 尾注、“受访者编号+日期” |
| 林晓雨养的猫叫什么名字？ | s5 | ✅ | 团子 |
| 林晓雨想买哪本书？（删除前） | s4 | ✅ | 《海边的卡夫卡》 |

再加 bank B 的 1 个查询“机器人社团招新报名什么时候截止？”→ top1 `b1` ✅。**合计 top1 6/8，正确答案在 top2 内 8/8**。

- **同 bank 无关会话不过滤**：每个查询都返回 5 条结果（s1–s5 的 chunk 整包返回；`results` 数=该时刻库里的文档数：删除后 4、invalidate 后 3）。在 bank A 问“周航的储物柜编号是多少？”也返回 A 的 5 条、无 B-27——这是“相关度低但仍返回”，不是跨 bank 泄漏。
- **跨 bank 严格隔离**：bank A 无 B 内容，bank B 无 A 内容（两个反向查询验证）。
- **来源引用（结构化）**：recall 结果含 `document_id`、`chunk_id`、`metadata`；请求带 `include:{"chunks":{}}` 会返回原始 chunk 文本（`chunk_index`、`truncated`）。A5 的 top1 例：`document_id=s2-2026-12-03`、`chunk_id=spike-a-20261215_s2-2026-12-03_0`、`scores.semantic=0.890`、`metadata.session=s2-2026-12-03`。API 给的是结构化出处，不会自动生成“答案+引文”。

### 纠正、删除、invalidate（均实测生效）

- **自然语言更正（chunk 模式）**：新会话 s3 说“改成 3000 字”。recall top1 是 s3（含 3000），但 s1 的 5000 字仍以 #2 返回；chunk 模式无 observation、无矛盾消解。
- **同 `document_id` 重写（replace）**：把 s3 换成“最终定为 3500 字”再 retain → 200、75ms；recall top1 即新 s3“3500 字”；`GET .../documents/s3-2026-12-05/chunks` 只有 1 个 chunk（新文本），旧“3000”已消失；旧 s1 的 5000 不受影响。
- **删除文档**：`DELETE /v1/default/banks/spike-a-20261215/documents/s4-2026-12-06` → 200；GET 同 URL → 404；recall“想买哪本书？”由 5→4 条，s4 内容消失；documents 列表无 s4。
- **invalidate 单条 memory**：`PATCH .../memories/e822e0a7-…` body `{"state":"invalidated","reason":"spike deletion test"}` → 200；`memories/list?state=invalidated` 可见（state、invalidation_reason）；再 recall“猫叫什么名字”5→3 条、无“团子”；`stats.total_nodes` 5→3。
- **无 LLM 时不可用**：`POST .../reflect` → 400（`Reflect requires an LLM provider. Current provider is set to 'none'`）。

占用（LLM=none）：进程工作集 1,148MB（私有 1,622MB）；venv 1,086MB；模型+tokenizer 470MiB；pg0 安装+实例 241MB。384 维，CPU。仅 5 个短文档，未做并发/负载。

## 实测 B：DeepSeek `deepseek-flash`（extract + consolidation + reflect）

配置：`LLM_PROVIDER=deepseek`、`LLM_MODEL=deepseek-flash`、base URL 默认 `https://api.deepseek.com`；embedding 仍本地 ONNX，reranker 仍 `rrf`。启动有 1 次连通性验证（成功）。

- **retain A1**（2.94s，3,586 in / 265 out）：抽出 2 条 world fact（“至少 5000 字、12-20 18:00 前交 PDF”；“课程/题目/4 人”）。
- **retain A2 更正**（1.65s，3,564 in / 301 out，cached 3,200）：新增 2 条 world；后台 consolidation 几秒后生出 5 条 observation（如“老师要求期末小组报告正文为 3000 字；此前要求至少 5000 字。”）。此时 `memories/list` 共 10 条 = 4 world + 6 observation。
- **更正后 recall**（“正文至少多少字？”）：返回 10 条；**top1 是旧 5000 字 world**（final 1.092，semantic 0.92993），新 3000 的 world 排 #2（final 0.985，semantic 0.92957），“3000；此前至少5000” observation 排 #3。旧 5000 fact 仍 `state=valid`。⇒ 裸 recall 的 top1 不能当最新答案。
- **`reflect`**（query “林晓雨的期末报告有什么要求？请注明依据来源。”，`include:{facts:{}}`）→ 200、**5.235s**。回答明确：当前字数 3000（2026-12-05 已更正，旧 5000 不再适用）；尾注、PDF、12-20 18:00；还给“依据来源”的日期/说话人描述。`usage`：input 20,936 / output 820 / total 21,756 / cached 13,184 / thoughts 396。
  - `based_on.memories` 共 10 条：4 条 world **带 `document_id` 与 `chunk_id`**（如 `llm-s1-2026-12-01`、`llm-s2-2026-12-05`）；6 条 observation 的 document_id/chunk_id 为 null。界面要做“原话出处”需用带 doc/chunk 的 raw fact，或 recall 的 `include.source_facts`（本次未测）。
  - 回答正文写的是日期与说话人，不是 `document_id` 原词；引用展示要应用层用 based_on 组装。
- **bank 隔离**：bank A 问“周航的储物柜编号是多少？”→ 10 条全来自 A，无 B-27；bank B 问“林晓雨的报告题目？”→ 仅 2 条 B 的 fact，无 A 内容。仍无相关性截断（10/10、2/2 全返回）。
- **invalidate**：选 world `460b8a75-…`（“课程/题目/4 人”）PATCH `state=invalidated` → 200；`memories/list` 10→6（连带 3 条派生 observation 消失：课程、题目、4 人）；再问“小组一共有几个人？”→ 6 条，没有任何“4 个人”。✅
- **删除文档**：`DELETE .../spike-llm-b-.../documents/llm-b1-2026-12-02` → 200；此后 bank B recall 返回 0 条。✅
- 未测：PATCH 改 `text` 的编辑路径（文档称会 re-embed + re-consolidate）、`include.source_facts`、`prefer_observations`、`min_scores`、真实 reranker。

### LLM 用量与费用（`GET /v1/default/banks/{bank}/llm-requests`，全部 success）

| bank | 阶段 | LLM 调用 | input | cached | output | 峰时估价（CNY） |
|---|---|---:|---:|---:|---:|---:|
| A | retain | 2 | 7,150 | 3,200 | 566 | 0.0126 |
| A | consolidation | 2 | 9,967 | 4,224 | 411 | 0.0149 |
| A | reflect | 4 | 20,936 | 13,184 | 820 | 0.0226 |
| A | 小计 | 8 | 38,053 | 20,608 | 1,797 | 0.0501 |
| B | retain | 1 | 3,564 | 3,200 | 242 | 0.0028 |
| B | consolidation | 1 | 4,548 | 4,224 | 125 | 0.0018 |
| B | 小计 | 2 | 8,112 | 7,424 | 367 | 0.0046 |
| **合计** | | **10** | **46,165** | **28,032** | **2,164** | **0.0547** |

- 计价公式（人民币，2026-12-15 官方价；`deepseek-flash`）：`(input−cached)×2 + cached×0.04 + output×8` 元/百万 token（高峰）；闲时半价（1 / 0.02 / 4）。当时周二 17:28 属高峰。合计峰时约 **¥0.055**，闲时约 ¥0.027。来源：https://api-docs.deepseek.com/quick_start/pricing 。
- `llm-requests` 记录里另有 A 13 条 / B 5 条 embedding 调用（本地、0 token），不计费；启动的连通性验证调用不在 bank 统计内，未计。
- 10 次付费调用 vs “3 个短会话”说明：写入一次会被拆成 retain + consolidation 多次 LLM 调用；reflect 是多次 agent 工具调用（4 次）。大规模对话成本会上升，需预算/批处理/只在需要时 reflect。

## 额外依赖判定（是否需要 embedding / LLM）

| 组件 | 本次实际 | 能否不装 | 说明 |
|---|---|---|---|
| LLM | DeepSeek `deepseek-flash` | 可关（provider=none） | 关了只剩 chunk 语义检索，无 fact/observation/reflect。要“真记忆”需 LLM |
| Embedding | 本地 ONNX `intfloat/multilingual-e5-small`，384 维，0 token | 未发现可关 | 无外部费用；470MiB 模型，CPU 加载 |
| Reranker | `rrf`（关闭 neural） | 可关 | 1.3.2 默认 local 用 `hindsight-ai/hs-rerank-1`；本样本 top1 6/8 说明需要它，下一步应测 |
| 数据库 | pg0 18.7 + pgvector | 可换外部 PG | 241MB；官方不建议生产用 pg0 |
| Python 依赖 | 200 包，venv 1,086MB | — | `hindsight-api` 全量还会拉 torch；slim+onnx 避开了 |
| 内存/启动 | RSS 1.15–1.20GB；热启动 14–24s | — | 16 核/31.5GB 机器；未测并发 |

## 对产品的含义与建议

1. **bank 按用户（或租户）划，不按会话划**：跨会话共享同一 bank 已验证；跨 bank 严格隔离已验。
2. **不能把裸 recall 当答案**：同一 bank 内无阈值时全返回（5/5、10/10），RRF 无 rerank 时 top1 命中 6/8、纠正后 top1 仍可能旧。建议接 Hindsight 的默认/ONNX reranker，再用 `min_scores`/预算裁剪，或让调用方只挑 top-k 喂给 LLM；“遗忘/纠正”用显式 PATCH invalidate / document 替换删除。
3. **引用**：recall + `include.chunks` 给 `document_id/chunk_id`+原文；observation 的 doc/chunk 为空，需要 `include.source_facts` 回溯；reflect 的 `based_on.memories` 可做引用底稿（但正文里只有日期，没有 document_id）。来源 UI 须由应用层实现。
4. **纠正的用户体验**：用户说“更正为…”时，Hindsight 会保留旧 fact 并生成新 observation；reflect 会按时间选新值，但列表/裸 recall 仍有旧值。若要强一致，需要应用层调用 invalidate/重写文档，或把 reflect 作为问答入口。
5. **成本**：每次写入可能 1 次 retain + 1 次 consolidation；一次 reflect 是多次 LLM 调用。给预算、超时、异步队列；缓存命中可大幅降成本（本次 46,165 input 中 28,032 是缓存命中）。
6. **部署**：本机 Windows 验证只算开发级。生产优先 Linux 容器 + 外部 PostgreSQL/pgvector；pg0 只适合临时/开发且不会遵守 HOME 隔离。

## 限制与未验证

- 小样本（7 短会话/3 次 LLM retain）、单进程、单机、大模型只有 DeepSeek Flash；无并发、长时、规模、跨语言或失败恢复测试。
- 未测 Docker 镜像、Control Plane/UI、MCP、PATCH 改 text、reranker（默认 local/onnx/flashrank）、`prefer_observations`、`min_scores`、`include.source_facts`、外部 PostgreSQL。
- 未做正式计费对账；¥0.055 是按官方当日牌价的估算，未含启动连通性验证调用。
- 评测的“对/错”来自本合成场景的预设标准答案，不是通用 Benchmark。

## 证据与复现

- 临时结果与日志（未入库）：`$R/results/nollm_results.json`、`$R/results/llm_results.json`、`$R/logs/server-nollm.log`、`$R/logs/server-llm.log`；脚本 `$R/scripts/test_nollm.py`、`test_llm.py`、`run_server_nollm.py`、`run_server_llm.py`。
- 结束时两个服务已杀、pg0 已停；`%TEMP%` 内 venv/模型保留供复查；`%USERPROFILE%/.pg0` 已删。
- 密钥：仅通过测试服务子进程环境提供；扫描日志/结果/脚本 0 命中、不在报告里。
- 官方来源：Hindsight README（https://github.com/hindsightai/hindsight）；安装/配置文档（https://hindsight.ai/oss/developer/installation 、https://hindsight.ai/oss/developer/configuration）；DeepSeek 价目（https://api-docs.deepseek.com/quick_start/pricing）；ModelScope 模型页（https://www.modelscope.cn/models/intfloat/multilingual-e5-small）。
