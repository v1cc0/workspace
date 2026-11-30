# CloakBrowser 迁移评估

先在 Linux 上把 CloakBrowser 作为按需打开的独立浏览窗口。它提供跨平台的 Chromium 引擎和 Playwright 控制接口。Workspace 继续负责登录与浏览隧道。等实际页面、代理隔离和内存预算都通过，再决定是否将它设为默认浏览器。

## 资源预算

| 指标 | 当前基线 | 候选数据 | 差值 |
| --- | ---: | ---: | ---: |
| Linux x86_64 引擎下载 | WebKitGTK 37.9 MiB | CloakBrowser 146 公共包 206.8 MiB | +169.0 MiB，5.46 倍 |
| Linux x86_64 引擎安装 | WebKitGTK 134.5 MiB | 原版 Arch Chromium 447.5 MiB | +312.9 MiB，3.33 倍 |
| 单页进程树 PSS | 354.5 MiB | 原版 Chromium 412.0 MiB | +57.5 MiB，+16% |
| 五个同站页的进程树 PSS | 565.4 MiB | 原版 Chromium 450.2 MiB | −115.2 MiB，−20% |
| 单页就绪 | 691.5 ms | 原版 Chromium 536.6 ms | −154.9 ms |
| 五页全部就绪 | 687.6 ms | 原版 Chromium 548.2 ms | −139.4 ms |

CloakBrowser 156 的下载 API 要求密钥。本轮查询返回 HTTP 401。按历史公开包的大小和 Arch Chromium 的安装与下载比粗估，引擎约为 `206.8 × (447.5 ÷ 144.4) ≈ 641 MiB`。为并存方案预留 **约 0.65 GiB 的额外引擎空间**。若机器没有 Node.js，Node.js 26 与 Playwright Core 1.65 两者还约需 77 MiB，未计其它依赖、浏览资料和更新峰值。只有当部署环境可以移除 WebKitGTK，才从增量里扣除其安装空间。

基准在 Ryzen 7 7840HS 的 Linux x86_64 上运行。WebKitGTK 2.54.3 使用 GTK4 小程序和临时会话。原版 Arch Chromium 158.0.8127.88 使用独立窗口和隐私会话。两个引擎都在隔离网络、独立 D-Bus 和同规格 Xvfb 显示器中运行。每个场景交替重开引擎五次，取中位数。每次使用新资料目录，操作系统文件缓存未清空。就绪点为最后一页在 `load` 后发出本机 HTTP 请求。再等两秒，从 `/proc` 汇总浏览器进程树的 PSS。PSS 按比例分摊进程共享的内存。页面同源，各有 200 段本地文本。该测试省略 Workspace 本体、QUIC、许可证检查和自动化驱动。五页结果会随站点隔离和渲染进程复用变化。

数据来源：[Arch Chromium](https://archlinux.org/packages/extra/x86_64/chromium/) · [CloakBrowser 146 资产](https://api.github.com/repos/CloakHQ/CloakBrowser/releases/tags/chromium-v146.0.7680.177.5) · [Playwright Core 1.65 包元数据](https://registry.npmjs.org/playwright-core/1.65.0)。WebKitGTK 数据来自本机 pacman 数据库及包缓存。

## 接入与验收

1. **先做一个可退出的 Linux 试点。** Rust 复用本机 HTTP/CONNECT 代理和 QUIC 隧道。用户主动选择 CloakBrowser 时，启动一个本机 Node 辅助进程。它调用项目支持的 Playwright Core，打开一个独立 Chromium 窗口和一个临时会话。Chromium 自带窗口、地址栏与导航。Workspace 管理会话启动、错误和关闭。暂以标准输入和输出传递必要参数与状态，将代理凭据留在当前会话。保留默认 WebKitGTK 入口。[代理与隧道入口](crates/workspace-desktop/src/browser/remote.rs)
2. **保住浏览边界。** 现有 WebView 使用临时网络会话，检查代理认证，并且将导航限制为 HTTP(S)。用已有的代理集成场景验证 HTTP、HTTPS、WebSocket、重定向及子资源。验收还需覆盖本地地址、外部协议、DNS 和 WebRTC 出站限制。隧道断开、退出登录或更换会话时，关闭浏览器并清理临时资料。验证 Chromium 沙箱生效。若保留上游默认的 `--no-sandbox`，必须先验证等效的进程、文件与网络隔离。以正式授权渠道取得引擎，保留签名验证。确认许可证联网校验能和网页出站限制同时工作。[现有 WebView](crates/workspace-desktop/src/browser.rs) · [代理集成场景](crates/workspace-desktop/tests/browser_proxy.rs)
3. **用真实授权的指定版本做决策。** 对用户实际使用的页面和任务，重新量下载、解压、空闲与一页/五页 PSS、冷暖启动，以及关闭后的回收。记录页面成功率、登录状态和错误。若站点兼容性或 Playwright 接入确有收益，且安全与性能验收通过，再切默认入口。确认无其它消费者后才能移除 WebKitGTK 依赖。若必须保留同窗呈现，先确定可以接受的嵌入方案及成本。现有地址栏、历史和页面事件依赖 NSH 的 GTK 原生组件。保留同窗浏览需要实现可嵌入的渲染区及事件桥接。[GTK 原生组件](crates/workspace-desktop/src/browser/view.rs)

本地评估的 CloakBrowser 快照为 `8a5dafd`。封装代码采用 MIT，修改版 Chromium 引擎由 CloakHQ 许可分发。文档要求每次启动提供密钥。若要随 Workspace 打包或为第三方提供浏览功能，先向供应商确认对应授权。[二进制许可条款](https://github.com/CloakHQ/CloakBrowser/blob/main/BINARY-LICENSE.md)
