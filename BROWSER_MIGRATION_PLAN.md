# 桌面浏览器验收计划

Linux 和 Windows 的桌面主程序使用 NSH Rust + GPUI。「浏览」页使用 Servo 0.9.0。GPUI Fast 与 Servo 的 SpiderMonkey 需要不同版本的 ICU，因此 [Servo](crates/workspace-servo/Cargo.toml) 保留独立的 Cargo 工作区和子进程。主程序管理窗口和工具栏，Servo 离屏渲染网页，双方通过[管道协议](crates/workspace-protocol/src/servo.rs)交换帧和输入事件。[构建与启动](crates/workspace-desktop/README.md)

Linux Wayland 和 Windows 11 x64 的受控页面已验证同窗显示、网页按钮和英文键盘输入。Windows 使用 ANGLE，还验证了前进、后退、切回云端时回收本机进程和正常退出。

## 云端浏览

云端模式下，Servo 的 HTTP、HTTPS、WS 和 WSS 请求经过隔离环境内的回环代理。Linux 通过只挂载给该进程的 Unix 套接字连接主程序。Windows 使用无网络能力的 AppContainer 和私有命名管道。主程序验证当前浏览进程的代理凭据，经 Xray 子进程连接 Workspace TLS 网关。Hysteria 2 和 Ferron 后的 VLESS/XHTTP 仅承载内层 TLS。主程序验证网关身份并完成会话认证后才发送目标主机名与端口。服务端解析域名，限制目的地址和端口。Workspace 登录令牌留在主程序。

[servo-net](vendor/servo-net) 来自 crates.io 的 0.9.0 版，保留 MPL-2.0 源文件头。修改限定在 `connector.rs` 和 `websocket_loader.rs`，修正普通 HTTP 的默认 CONNECT 端口，让 WebSocket 共用代理连接器。升级 Servo 时复测这两项。

- 先构建 Servo。在 Linux 仓库根目录运行 `cargo test -p nsh-app-workspace --lib browser:: -- --ignored --nocapture`。Windows 在交互桌面运行同一测试，需将 Servo 和 ANGLE 放在测试可执行文件旁。测试使用临时证书、模拟 Xray 回环代理、TLS 网关和合成网页，覆盖重定向、子资源、fetch、WS 升级、HTTPS 和 WSS 的 TLS 握手起始、断线恢复与会话更换。
- 先运行 `cargo build --locked --manifest-path crates/workspace-xray/Cargo.toml --bin workspace-cloud` 构建 `workspace-cloud`，再运行 `cargo test -p nsh-app-workspace --lib sidecars_contact -- --ignored`。两个 `workspace-cloud` 子进程应分别连接测试 UDP 和 TCP 端口，而非桌面上的网关地址。该检查不代表已完成真实服务端认证或转发。
- Linux 补充验收使用隔离的临时根证书，验证 HTTPS 加载和 WS、WSS 收发。窗口测试检查断网期间的页面点击和恢复后的刷新。切换网络使用不同进程，云端页面不得自动在本机重发。
- 发布前继续验证实际部署的服务器、WebRTC、外部协议、系统权限限制和目标站点登录。服务端出口检查和笔记外链图片测试独立运行。

## 页面与安装

- 在全新 Linux 和 Windows 安装中检查启动、浏览器依赖、缩放、窗口调整和助手开合。验证中文输入法、键盘焦点、读屏、视频播放、登录跳转和新窗口。
- 接入网页选区、助手读取和操作网页后，验证仅在明确共享时发送可见文字，切换页面后取消过期操作。
- 卖家工作流使用获授权的测试账户。验证商品和评论筛选、[Seller Central](https://sell.amazon.com/tools/seller-central) 登录与[两步验证](https://sellercentral.amazon.com/seller-forums/discussions/t/ea9e275d-0806-4f1e-8c76-c0fc39fb08c6)、商品编辑、图片上传、文件下载和消息回读。网络中断时先检查提交记录再重试。
