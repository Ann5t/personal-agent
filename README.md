<h1 align="center"><img src="apps/slint/src/icons/app.svg" alt="" width="36" height="36"> Personal Agent</h1>

<p align="center">自托管 AI 助手，电脑交办，手机接着做。</p>

<p align="center">
  <a href="https://github.com/Ann5t/personal-agent/releases/download/v0.20.0-preview.1/personal-agent-0.20.0-preview.1-windows-x64-setup.exe"><b>Windows&nbsp;x64</b></a> · <a href="https://github.com/Ann5t/personal-agent/releases/download/v0.20.0-preview.1/personal-agent-0.20.0-preview.1-linux-x64.run"><b>Linux&nbsp;x64</b></a> · <a href="https://github.com/Ann5t/personal-agent/releases/download/v0.20.0-preview.1/personal-agent-0.20.0-preview.1-android-arm64.apk"><b>Android&nbsp;ARM64</b></a>
</p>

<p align="center"><a href="https://github.com/Ann5t/personal-agent/releases/tag/v0.20.0-preview.1">预览版 0.20.0-preview.1</a> · 先装电脑端。<a href="docs/独立服务端与直连.md#预览版换版">换版前请另存重要内容</a>。</p>

[![电脑上整理的几何光学复习稿，手机补充考试限制后保留全文，另出一份双面 A4 摘录](docs/screens/preview/continuity.png)](docs/长期协作.md#另一段对话改了条件)

## 两段对话，一份讲义

在电脑上整理期末复习资料，出门后才收到老师的通知。你在手机上打开同一个项目，另起一段对话。

> 几何光学三班老师正式通知，本次考试只允许携带一张双面 A4 纸。

助手可以找到受影响的文稿，保留完整推导，另做一份考场摘录。打开摘录，核对它依据的原话和[打印出来的页数](docs/screens/preview/study-print.png)。图中使用示例资料和模拟的模型回复，客户端与主服务实际运行。

- [换个对话接着改](docs/长期协作.md#在两处对话改同一份稿)　同一份稿子可以从不同对话打开。你改过的段落和新建议撞在一起时，逐条决定用哪一版。
- [让助手留意后续](docs/长期协作.md#决定投入多少)　发现新线索后，可以先放着、让它用空闲余量跟进，或现在交办。后台探索需要你开启，用量估计有误差。
- [交给另一台电脑计算](docs/独立服务端与直连.md#指定计算设备)　连接受信任的 Linux 计算设备，在隔离环境运行 Python，再回项目核对结果。

## 先在一台电脑上用

需要可登录 Codex 的 ChatGPT 账号。只在保存工作区的电脑上设置一次，之后可以从手机连接。**预览版换版从空白开始**，旧版用户请先[另存内容并停止旧服务](docs/独立服务端与直连.md#预览版换版)。

**Windows x64 · 15.9 MB**　打开[安装程序](https://github.com/Ann5t/personal-agent/releases/download/v0.20.0-preview.1/personal-agent-0.20.0-preview.1-windows-x64-setup.exe)，选「在这台电脑开始」。无需先装 WSL，也不用给自己发连接码。

**Linux x64 · 36.9 MB**　复制下面的命令下载并打开安装菜单。已下载 [安装包](https://github.com/Ann5t/personal-agent/releases/download/v0.20.0-preview.1/personal-agent-0.20.0-preview.1-linux-x64.run) 时只运行最后一行。用桌面选 `1`，只想给手机提供主服务选 `2`。通过 SSH 也能操作。

```sh
curl -fLO https://github.com/Ann5t/personal-agent/releases/download/v0.20.0-preview.1/personal-agent-0.20.0-preview.1-linux-x64.run &&
sh personal-agent-0.20.0-preview.1-linux-x64.run
```

程序会检查本机代理和运行环境。可直接联网，也可选检测到的 Clash / Mihomo 端口。缺少 Codex CLI 或 Python 时，先显示大小，经你确认再补齐。两项都缺时约需另下 160 MB。可以先跳过登录，发消息前再登录 ChatGPT。

**Android ARM64 · 25.7 MB**　让电脑保持在线。在电脑「设置 → 连接聊天设备」里选择手机可达的地址，按提示生成二维码。手机打开应用扫码，核对地址后连接。相机不可用时可以手输连接码。锁屏提醒可能延迟。

试着在电脑上新建项目，发一句「请帮我列一份复习提纲」。在手机上打开这个项目，能看到刚才的对话就连好了。

[安装、离线准备与排错](docs/独立服务端与直连.md)　·　[备份与换版](docs/独立服务端与直连.md#服务端维护)　·　[验证下载](tools/preview/README.md#验证下载)

<details>
<summary>已有主服务、更多安装包和旧版说明</summary>

- [Windows 连接包](https://github.com/Ann5t/personal-agent/releases/download/v0.20.0-preview.1/personal-agent-0.20.0-preview.1-windows-x64.zip)只含客户端。Linux 在安装菜单选 `3`。
- [Android 通用包](https://github.com/Ann5t/personal-agent/releases/download/v0.20.0-preview.1/personal-agent-0.20.0-preview.1-android.apk)支持 ARM64 和 x86_64，最低 Android 8。
- [Linux x64 独立服务端](https://github.com/Ann5t/personal-agent/releases/download/v0.20.0-preview.1/personal-agent-0.20.0-preview.1-server-linux-x64.tar.gz)供无桌面的主机使用。解压后进入 `server` 目录运行 `sh pa-server.sh`。
- [正式版 0.16.16](https://github.com/Ann5t/personal-agent/releases/tag/v0.16.16) 使用旧版界面和协议，保留[同版安装与使用手册](https://github.com/Ann5t/personal-agent/blob/v0.16.16/README.md)。

</details>

## 资料和权限

对话和资料保存在你选择的主服务上。关掉聊天窗口后它仍可工作，主机休眠或断网时手机会断开。配对的聊天设备能访问工作区，请只邀请自己的设备。主服务、客户端和计算设备须使用同一版。

工作区包含明文内容。提问时模型服务会收到问题、相关历史和所用材料。请在可信网络中使用，保管好邀请文件和登录目录。项目尚未经过独立安全审计。

## 参与开发

[从源码构建](tools/preview/README.md#从源码构建)　·　[服务端开发](apps/chat-service/README.md)　·　[开发进度](docs/开发进度.md)　·　[实测范围](docs/日用版交付核对.md#连续协作与实验)　·　[持续集成](https://github.com/Ann5t/personal-agent/actions/workflows/ci.yml)

[提交问题](https://github.com/Ann5t/personal-agent/issues)时请附版本、系统和复现步骤。请勿上传真实对话、连接码和私钥。安全问题请私下联系维护者。

项目自有代码和独立服务端采用 [MIT](LICENSE) 许可，包含 Slint 的客户端按 [GPLv3](COPYING) 分发。第三方许可见发布附件 `THIRD-PARTY.txt`。
