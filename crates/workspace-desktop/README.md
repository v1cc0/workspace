# Workspace NSH desktop — P0

NSH 0.6.0 桌面支持 GitHub 登录、编辑与原生 Markdown 预览。草稿目前保存在内存，关闭窗口后丢弃，后续接入现有 `notes/`。NSH 是仓库唯一的桌面入口。

Linux 需要 GTK4、NSH 对应的 GStreamer 开发库和 WebKitGTK 6（`webkitgtk-6.0`）。使用 fcitx5 的机器还需要 `fcitx5-gtk`；该 GTK 模块的进程环境名为 `GTK_IM_MODULE=fcitx`。

从仓库根目录执行：

```sh
cargo build --release --locked
cargo test --locked
GTK_IM_MODULE=fcitx cargo run --release --locked --bin workspace
nsh check crates/workspace-desktop
nsh test crates/workspace-desktop
GTK_IM_MODULE=fcitx nsh test crates/workspace-desktop --target linux
# 需要 Linux 显示会话的真实浏览器路由测试
GTK_IM_MODULE=fcitx cargo test --locked --test browser_proxy native_browser -- --ignored --nocapture
```

先按 [登录服务说明](../workspace-server/README.md) 建库并启动服务，再从仓库根目录运行桌面。点击「使用 GitHub 登录」，在系统浏览器授权，然后回到桌面确认 GitHub 用户名。服务默认位于 `http://127.0.0.1:8789`。

首次运行 `workspace` 时，应用在 `~/.config/workspace/` 创建 [config.toml.example](config.toml.example)。若设置了绝对路径 `XDG_CONFIG_HOME`，应用使用 `$XDG_CONFIG_HOME/workspace/`。应用保留目录中已有的示例和配置文件。

桌面依次查找 `WORKSPACE_PUBLIC_ORIGIN` 环境变量、桌面 `config.toml` 的 `public_origin`、`server/config.toml` 的 `public_origin` 或 `listen`，最后使用默认地址。连接本机服务时，两端可使用同一份服务端配置。连接远程服务时，可把示例复制为桌面 `config.toml`，并填入远程登录地址。修改后重启桌面。

桌面在启动时从系统凭据库恢复会话，再向服务验证。Linux 的 Secret Service 锁定或不可用时，登录界面显示「仅本次运行」。解锁后重新登录可保存会话。退出登录会撤销当前服务端会话并清除已保存的凭据。若服务不可达，桌面会提示远端会话尚未撤销。

桌面外观跟随系统的浅色或深色设置。`Ctrl+-` 缩小，`Ctrl+=` 放大，每次调整 10 个百分点，范围为 80%–160%。`Ctrl+0` 恢复 100%。缩放应用于窗口界面、Markdown 内容和浏览器页面。

在笔记的 Markdown 编辑器旁点击「启用 Vim」。普通模式可用 `h` `j` `k` `l` 移动，`0` 和 `$` 跳到行首、行尾。`i` 在当前位置插入，`a` 在下一个位置插入，`Esc` 返回普通模式。点击模式按钮可关闭 Vim。

Linux 桌面可用 `Alt+1` 和 `Alt+2` 切换「笔记」和「远程浏览」。浏览器页内按 `Ctrl+L` 聚焦地址栏。服务启用 QUIC 后，登录用户可在「远程浏览」输入地址或打开快捷链接。WebKit 通过本机代理和已认证的 QUIC 连接访问网页。注销或隧道中断会关闭网页并清空地址和历史。连接恢复后可重新打开网页。

`tests/browser_proxy.rs` 使用正式的本机代理和受控 QUIC 测试出口，验证 HTTP、HTTPS、重定向、子资源、WebSocket 及断连后无直连。测试证书只在临时测试会话中受信任。

根目录的 `cargo build --release` 生成 `workspace`（NSH 桌面）和 `workspace-server`（登录服务）。二进制位于 Cargo 构建目录的 `release/` 下，本项目默认路径为 `target/release/`。如果 Cargo 配置了自定义构建目录，运行 `cargo metadata --no-deps --format-version 1` 查看 `target_directory`。要直接输入 `workspace` 启动，请将对应的 `release/` 目录加入 `PATH`。

根目录的 `cargo test --locked` 同时测试桌面和登录服务。使用 NSH CLI 0.6.0 运行 `nsh` 命令。

本机已通过真实 fcitx 中文组合输入、撤销/重做、选择和 GTK 键盘预览滚动检查。Tab 到预览，End 滚动，Shift+Tab 返回编辑器。已核实 GTK 运行时减弱动画设置传到 NSH；完整屏幕阅读器体验仍待验收。官方 0.6.0 的 headless 批量输入仍会报 `a kept row is gone`，现有内容断言通过并不代表缺陷已修复。设计约束与验证范围见 `DESIGN.md`；完整迁移关卡见根目录 `NSH_MIGRATION_PLAN.md`。
