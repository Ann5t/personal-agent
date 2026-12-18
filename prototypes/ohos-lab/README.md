# 鸿蒙原生宿主

鸿蒙、Android 和桌面端共同使用 [Rust 客户端](../../apps/slint/src/client.rs) 和 Slint 聊天界面。鸿蒙通过 ArkUI、Node-API 和 NativeWindow 接入窗口、键盘、触摸和系统提醒。构建入口只使用 `apps/slint`，无需生成第二份界面源码。

## 两种调试包

Windows 需要 DevEco Studio 26、PowerShell 7 和 Rust 的 `aarch64-unknown-linux-ohos` 目标。在独立目录准备本工程。首次创建才复制 `build-profile.template.json5` 为 `build-profile.json5`，用 DevEco Studio 设置调试签名。不要覆盖原有签名或把私密配置放入仓库。

从仓库根目录运行。把路径换成自己的调试工程，只执行需要的那一行。

```powershell
pwsh -File prototypes/ohos-lab/package.ps1 -ProjectDirectory D:/Build/PAHarmonyLab
pwsh -File prototypes/ohos-lab/package.ps1 -ProjectDirectory D:/Build/PAHarmonyLab -Connected
```

- 第一行生成离线排版样例。只使用合成消息，不申请通知，不联网。额外的 `-GeometrySample` 仅适用于离线样例。
- 第二行生成联网调试包，启用连接、聊天和本地系统通知。联网权限写入打包清单，通知在初次连接且界面就绪后请求。拒绝后可在应用设置中再次开启。默认使用本地通知。另配注册签名和服务端凭证后，可用 [Push Kit 测试通道](../../docs/后台通知对照.md)在直连中断时发送通用提示。测试凭证不随源码提供。
- `node prototypes/ohos-lab/check-alerts.cjs` 用 DevEco SDK 中的 TypeScript 运行实际 ArkTS 逻辑并模拟系统接口，覆盖拒绝、恢复、失败不回执、消息跳转和离线样例。它不能验证真机系统弹窗、后台存活、锁屏送达或唤醒。
- 参照[平台能力首次使用检查](../../docs/需求执行检查.md#从首次使用核对系统能力)验收。记录实际安装的宿主、包和初始授权。旧样例的真机截图仅用于对照。

## 旧版离线样例实测记录

2026-12-18 Mate 90 上上述步骤通过。必须在创建平台前注册鸿蒙字体并明确通用字体族映射。系统字体文件路径仅在这台设备验证。当前全帧绘制，未测持续帧率。键盘出现时原生编辑条覆盖部分正文，竖屏状态栏需复验。未验证 Push Kit。

## 第二次真机检查

ArkUI 使用上帧的实际宽高，裁切超出窗口的部分。按窗口挖孔、系统栏及瀑布屏区域扣除已避让部分。当前是在宿主缩小可绘制宽度，尚未将各边界分别交给 Slint 控件。圆角、镜头实物仍需肉眼确认。

在同一台 Mate 90 横屏 2748 × 1182 画布滑动，PAFrame 记录 Rust 绘制到 PixelMap 创建耗时，旧调试库 587–592 ms，release 库减少重复绘制后抽样 35–39 ms。两个版本均使用新版 ArkUI 容器。耗时不包含屏幕合成和等候事件，不能换算为实际帧率。键盘弹出高度缩至 443 px，收起后恢复。仍有同步整页复制、原生编辑栏覆盖和手势跟手性问题，不作为正式客户端性能验收依据。
