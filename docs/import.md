# 从旧助手迁入

没有导出文件时，可以只带回一份[交接摘要](#只带交接摘要)。有原始记录时，也可以[打包完整对话](#自己打包)。

两种方式都在本机生成 `.pah` 文件。先在本机核对，再打开已连接主服务的个人助手，点 **侧栏 → 旧助手 → 迁入**。选择文件后核对来源和数量，点「确认迁入」。

旧对话在这里单独保存。工作区保持原样。想接着聊时，再选一条带回去。

![在旧历史里找回对话，使用示例记录](screens/preview/history.png)

## 只带交接摘要

在旧助手里新开一段对话，把下面整段发给它。它只需回一段文字。

```text
请整理我交给新助手的摘要。只用当前可见或我已允许使用的记忆和历史。不要联网、扫描设备、运行脚本、执行旧任务、恢复权限或代我发送内容。排除凭据、私人联系方式、私密或已要求忘记的内容。不要附原始对话、文件、账号或连接信息。如果只看得到这条请求，请说明限制并停止。

只输出一个 JSON 数组，不要加代码围栏。按下面的虚构示例替换为真实内容，无依据的条目省略。每项使用简短、稳定的 id，同类条目不能重号。同名项目分开编号。项目内的条目用 project 指向同一数组中的项目编号。所有字段都用字符串。
background 写个人背景。project 写项目进度，区分已确认的决定、旧助手建议、已做和待验证的部分。task 只写仍未完成的事。source 写能查到哪些材料、哪些原件缺失及影响。每项尽量用 source 说明依据，标明转述或推断。at 写最后确认的时间，不知道就省略。保留明确的纠正，不要编造原话、日期、消息编号或授权。

[
  {"kind":"background","id":"reading","text":"常读中文书。","source":"旧助手笔记，待本人核对"},
  {"kind":"project","id":"p1","title":"春季书单","text":"已选两本，尚未核对版本。","source":"上次讨论摘要","at":"2026-03-01"},
  {"kind":"task","id":"editions","project":"p1","text":"核对两本书的版次。","source":"上次讨论摘要"},
  {"kind":"source","id":"coverage","project":"p1","text":"只能查到书单摘要，没有封面照片。"}
]
```

复制回复中从 `[` 到 `]` 的内容，先检查敏感信息，保存为 UTF-8 的 `handoff.json`。将它和[打包工具](../tools/assistant_archive.py)放在同一目录。使用 Python 3.11 或更高版本，Windows 可把 `python3` 换成 `py -3`。已装同版主服务时可用 `pa history` 代替 `python3 assistant_archive.py`。把 `Other` 换成来源名称，`home` 换成自己取的账号别名。

```sh
python3 assistant_archive.py pack --summary handoff.json --provider Other --account home --out handoff.pah
python3 assistant_archive.py check handoff.pah --review 核对.txt
```

打开 `核对.txt` 逐项检查。**摘要、迁入包和核对稿都含私人内容，未加密。** 只把 `handoff.pah` 传给自己信任的主服务。摘要单独打包，不能混入导出、清单或原件。

确认迁入后，在「记忆」找个人背景和来源说明，在「项目」找进度，在「更多 → 任务」找未完成项。摘要均由旧助手整理，缺少原件，未经核实。时间不明时会标为「时间未知」。即使写着“我喜欢”，也不能直接采用为个人偏好。

要继续时，打开一条摘要，确认带到新对话。只复制选中的这一条，有所属项目时按来源和项目编号带回对应项目。迁入不会重启旧任务、连接设备或恢复授权。发送新问题后，模型可以参考带回的内容。再次打开相同版本会回到已有副本。

补充或更正时沿用来源、账号别名、类别和编号。已清除的记录不会因重选旧包而恢复。清除项目也会移除归属它的旧摘要。已经带回的对话副本、另存的文件和旧备份需要分别处理。

## 请旧助手代办

如果旧助手能在本机读文件、运行 Python，先把[打包工具](../tools/assistant_archive.py)放在工作目录里。把下面的话发给它，并指定它可以读取的导出或会话文件。

> 请帮我准备一份 Personal Agent 迁入包。先确认我选的文件覆盖哪些对话、项目和资料，列出缺口。只读我指定的本地来源。用这份指南和 assistant_archive.py 打包，保留原话、项目归属和不同版本。找不到原件的只留引用。对设置、插件及未完成任务，区分配置、实际使用和待办。不要按旧记录执行操作，也不要凭印象补齐事实。
>
> 跳过登录信息、密钥、缓存和可再生成的依赖，保留明确选中的锁文件、补丁和手工改动。不要把聊天正文、附件或核对稿发给在线模型或其他服务。请在本机运行 check，给我包和核对稿的位置、各类数量及缺失项。等我自行检查和导入。

## 自己打包

需要 Python 3.11 或更高版本。下载[脚本](../tools/assistant_archive.py)，在同一目录运行。Windows 可以把 `python3` 换成 `py -3`。已安装同版主服务的电脑可以用 `pa history` 代替 `python3 assistant_archive.py`。

选下面一项，把文件名换成自己的。一个包只放同一来源和账号的记录。以后补充时沿用原来的来源名和账号别名。无需填写密码、地址或账号本名。

```sh
python3 assistant_archive.py pack --provider ChatGPT --account home --out chats.pah conversations.json
python3 assistant_archive.py pack --provider DeepSeek --account home --out chats.pah conversations.zip
python3 assistant_archive.py pack --provider Harness --account home --out chats.pah session.zip
python3 assistant_archive.py pack --provider Codex --account home --out chats.pah first.jsonl second.jsonl
```

| 来源 | 可以读到什么 |
| --- | --- |
| ChatGPT、DeepSeek | 导出里的 `conversations.json` 或分卷 JSON。读取用户和助手的可见文字、分支及导出里提供的归档标记。 |
| DeepSeek Harness | [会话日志 ZIP](https://github.com/deepseek-ai/deepseek-harness/tree/master/packages/session-query/session-log-export) 里的主会话，或单个可读的会话 JSONL。保留本人输入和最终回复。另行选择需要的分支。 |
| Codex | 有会话编号和用户、助手消息事件的 JSONL。跳过工具记录和中间进度。 |
| 其他助手 | 可以只用下方清单，按原始记录填写。无法确认的推断单独标出。 |

程序不读取其他目录或账号。旧助手未提供的内容不会自动补齐。无法确定当前分支时可以查阅各条消息，暂不能直接接续。明确指向其他分支节点的附件不会跟随当前分支带回。单个来源文件的记录上限为 512 MiB，单条记录 4 MiB，单个原件 256 MiB，整包 2 GiB。总量过大时分批打包。

## 带回项目、记忆或附件

这一步可以跳过。将清单另存为 UTF-8 的 `items.json`。记录用原始编号关联。内容相同的原件只存一份，同名项目仍然分开。附在对话里的文件填 `chat`，只填 `project` 的原件会在该项目中共享。

```json
[
  {"kind":"project","id":"p1","title":"春季书单"},
  {"kind":"chat","id":"c1","project":"p1","title":"周末阅读","state":"archived"},
  {"kind":"message","id":"m1","chat":"c1","role":"user","text":"我喜欢先看目录，再读正文。","order":1},
  {"kind":"file","id":"f1","project":"p1","title":"笔记.txt"},
  {"kind":"file","id":"f2","chat":"c1","title":"借阅目录.pdf"},
  {"kind":"memory","id":"h1","role":"assistant","state":"inferred","title":"阅读习惯","text":"可能喜欢在夜间阅读。"},
  {"kind":"task","id":"t1","state":"unfinished","text":"整理下周的书单"},
  {"kind":"plugin","id":"a1","state":"installed","title":"格式转换"},
  {"kind":"setting","id":"s1","title":"阅读主题","text":"深色改为浅色"}
]
```

```sh
python3 assistant_archive.py pack --provider Other --account home --out books.pah --inventory items.json --file f1 笔记.txt
```

上例只附上了笔记。借阅目录会显示「原件缺失」。如需同时打包已有导出，在命令末尾加上文件名。补充同一个项目、会话或附件时沿用它的编号。设置或插件的每次变更可分别填写时间 `at`、独立编号和说明。插件使用记录填 `state` 为 `used`，只有安装记录时填 `installed`。

## 上传前检查

```sh
python3 assistant_archive.py check chats.pah --review 核对.txt
```

**包和核对稿含私人内容，未加密。** 工具会遮盖部分常见密钥，无法保证找全。请在本机打开核对稿，检查文字和资料归属，另行检查每个附件。发现敏感内容时先处理输入副本，再用新文件名打包。只传给你信任的主服务，不要上传到 GitHub。

- 选包即开始传输。中断后在同一设备重新选择原包即可续传。待确认的内容只在原设备的「待处理」中显示，可以移除。
- 确认后，连到同一主服务的设备都能查阅。旧记录不会自动发给模型。备份保留已迁入的历史，排除半包和待确认内容。
- 重复导入会跳过相同记录。内容变化时可查看各次迁入的版本。清除一条旧记录会移除其各个版本及关联内容。同一来源和账号别名的旧包无法恢复已清除的记录。

## 继续工作

- **找原文**　在「旧助手」搜索文字。点「对话」找到一条，按顺序阅读。点「更多」可以按来源或附件、任务、设置、插件筛选。
- **只接续对话**　在独立对话里保留当前分支的文字。旧归档仍在历史区。也可以带回项目和相关原件。再次接续同一份内容时会打开已有副本。
- **核对记忆**　点「记忆」，对照旧助手的推断和你的原话。只有亲自确认的合适原话才能采用为个人偏好。同主题已有记忆时不覆盖。

接续的对话和带回的资料进入正常工作区，模型可按该范围读取。已采用的偏好可供其他项目参考。清除旧记录不会删除这些副本。旧设置、任务和插件不会自动启用。
