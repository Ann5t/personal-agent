# Personal Agent 原型范围

依据 docs/首版交互设计任务书.md。个人使用的跨端 AI 助手，服务于日常思考、学习和远程工作。目标是能快速提问，离开后接续，核对依据，随时打断，知道何时需要自己参与。项目资料与独立对话分离，主动发现不影响当前输入。

交互试验仅使用本地模拟资料。键盘、鼠标和窄屏触控都应能完成核心任务。比较首次提问、核对变更、回看历史、处理中断和异步发现。视觉和交互路径仍未定案。

双击 index.html 即可离线试用，顶部切换 A / B，问号内可重置模拟数据。请用示例内容，输入会保存在当前浏览器本地。

可选回归测试在仓库根目录运行。需要 Node.js、playwright-core 和 Edge，可用 EDGE_PATH 指定浏览器路径。

```powershell
npm install --prefix target/ux-tools playwright-core
$env:NODE_PATH=(Resolve-Path target/ux-tools/node_modules).Path
node prototypes/paths/check.cjs
```
