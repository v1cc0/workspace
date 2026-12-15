# 桌面浏览器验收计划

Linux 和 Windows 的桌面主程序使用 NSH Rust + GPUI。「浏览」页使用 Servo 0.9.0。GPUI Fast 与 Servo 的 SpiderMonkey 需要不同版本的 ICU，因此 [Servo](crates/workspace-servo/Cargo.toml) 保留独立的 Cargo 工作区和子进程。主程序管理窗口和工具栏，Servo 离屏渲染网页，双方通过[管道协议](crates/workspace-protocol/src/servo.rs)交换帧和输入事件。[构建与启动](crates/workspace-desktop/README.md)

Linux Wayland 和 Windows 11 x64 的受控页面已验证同窗显示、网页按钮和英文键盘输入。Windows 使用 ANGLE，还验证了前进、后退、切回云端时回收本机进程和正常退出。

## 云端浏览

默认选择云端并显示暂不可用。只有用户选择本机网络时，Servo 才能直接访问网页。切回云端必须关闭本机进程。登录、笔记同步和外链图片保留各自的网络路径。

Servo 0.9.0 的 HTTP(S) 代理支持带认证的 CONNECT，但 WebSocket 加载器会直接建立 TCP 连接。启用云端前需要在两个平台完成以下验收。

1. 限制浏览器子进程出站，验证认证代理和 QUIC 出口。使用可直连的受控源站覆盖 HTTP、HTTPS、重定向、子资源、fetch、WS 和 WSS，确认没有旁路请求。
2. 验证代理认证失败、隧道中断、代理退出、注销和更换会话。各场景均应停止云端浏览，不得回退到本机直连。单独验证 DNS、WebRTC、本机地址和外部协议。
3. 验证切换网络后旧页面和登录状态不被复用。检查退出后无残留子进程。

## 页面与安装

- 在全新 Linux 和 Windows 安装中检查启动、浏览器依赖、缩放、窗口调整和助手开合。验证中文输入法、键盘焦点、读屏、视频播放、登录跳转和新窗口。
- 接入网页选区、助手读取和操作网页后，验证仅在明确共享时发送可见文字，切换页面后取消过期操作。
- 卖家工作流使用获授权的测试账户。验证商品和评论筛选、[Seller Central](https://sell.amazon.com/tools/seller-central) 登录与[两步验证](https://sellercentral.amazon.com/seller-forums/discussions/t/ea9e275d-0806-4f1e-8c76-c0fc39fb08c6)、商品编辑、图片上传、文件下载和消息回读。网络中断时先检查提交记录再重试。
