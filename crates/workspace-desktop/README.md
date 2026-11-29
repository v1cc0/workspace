# Workspace NSH desktop — P0

Workspace 使用 NSH 0.7 系列，应用 ID 是 `com.v1cc0.workspace`，命令仍为 `workspace`。笔记默认显示 Markdown 源码，可按需渲染整篇。

Linux 需要 GTK4、NSH 对应的 GStreamer 开发库和 WebKitGTK 6（`webkitgtk-6.0`）。使用 fcitx5 的机器还需要 `fcitx5-gtk`；该 GTK 模块的进程环境名为 `GTK_IM_MODULE=fcitx`。

从仓库根目录执行：

```sh
cargo build --release --locked
cargo test --locked
GTK_IM_MODULE=fcitx cargo run --release --locked --bin workspace
nsh check crates/workspace-desktop
nsh test crates/workspace-desktop
# 使用单独的本地地址，避免原生测试恢复当前登录并自动保存测试草稿
WORKSPACE_PUBLIC_ORIGIN=http://127.0.0.1:1 GTK_IM_MODULE=fcitx nsh test crates/workspace-desktop --target linux
# 需要 Linux 显示会话的真实浏览器路由测试
GTK_IM_MODULE=fcitx cargo test --locked --test browser_proxy native_browser -- --ignored --nocapture
```

先按 [登录服务说明](../workspace-server/README.md) 建库并启动服务，再从仓库根目录运行桌面。点击「使用 GitHub 登录」，在系统浏览器授权，然后回到桌面确认 GitHub 用户名。服务默认位于 `http://127.0.0.1:8789`。

首次运行 `workspace` 时，应用在 `~/.config/workspace/` 创建 [config.toml.example](config.toml.example)。若设置了绝对路径 `XDG_CONFIG_HOME`，应用使用 `$XDG_CONFIG_HOME/workspace/`。应用保留目录中已有的示例和配置文件。

桌面依次查找 `WORKSPACE_PUBLIC_ORIGIN` 环境变量、桌面 `config.toml` 的 `public_origin`、`server/config.toml` 的 `public_origin` 或 `listen`，最后使用默认地址。连接本机服务时，两端可使用同一份服务端配置。连接远程服务时，可把示例复制为桌面 `config.toml`，并填入远程登录地址。修改后重启桌面。

桌面在启动时从系统凭据库恢复会话，再向服务验证。Linux 登录后保存会话时，如果钥匙串已锁定，Workspace 会请求系统弹出解锁窗口。取消解锁或凭据库不可用时，登录仅在本次运行有效。可在账户菜单选择「重试保存登录」。退出登录会撤销当前服务端会话并清除已保存的凭据。若服务不可达，桌面会提示远端会话尚未撤销。

在右上角的 GitHub 账户菜单中切换浅色、深色或跟随系统，也可在菜单底部退出登录。底部状态栏左侧显示当前页面状态，中间显示缩放比例，可点击右侧错误，查看当前错误的日志和处理建议。`Ctrl+-` 缩小，`Ctrl+=` 放大，每次调整 10 个百分点，范围为 80%–160%。`Ctrl+0` 恢复 100%。缩放应用于窗口界面、Markdown 内容和浏览器页面。

用 `workspace` 启动时，应用从 `~/.config/workspace/config.toml` 读取整数百分比。`window_scale = 130` 表示 130%。如果值缺失或无效，应用使用 100%。快捷键调整后立即保存，下次启动会恢复该比例。若配置无法写入，状态栏会提示，当前窗口仍可缩放。

点击左上角的「未命名笔记」即可编辑标题。登录后，停止输入片刻，应用就会将标题和 Markdown 正文保存到服务器。状态栏显示保存结果。也可以选「保存」或按 `Ctrl+S`（macOS 上为 `Command+S`）立即保存。

点当前选中的「笔记」标签打开菜单。选择「新建笔记」开始写作，选择「打开云端笔记」找回此 GitHub 账户下的笔记，也可以搜索标题和正文。选择「导入 Markdown 文件」可从启动目录下的 `notes/` 将本地文件复制到云端。未登录时可以打开本地文件。可用「另存为 Markdown」保留正文的本地副本。手动保存已打开的本地文件时，应用检测到磁盘版本有改动会保留草稿。已登录账户的待同步草稿会保存在独立的本机 Turso 库中。该库使用 AEGIS-256 加密，并通过 MVCC 的 `BEGIN CONCURRENT` 事务写入草稿。密钥由系统钥匙串保管。网络恢复后会重试，重新打开应用并验证账户后也会恢复。菜单中的「恢复待同步笔记」可打开其他待同步草稿。打开其他笔记或关闭窗口前，应用会先尝试保存。如果草稿未写入本机或服务器，应用会询问是否放弃。

在「笔记」菜单选择「渲染笔记」可预览整篇。预览会在本机把 `mermaid` 代码块渲染成图表，例如流程图和时序图。单个图表的源码上限为 16 KiB。遇到语法错误或不支持的写法时，预览会保留该图的源码并显示提示。点击「返回源码」可继续编辑原有草稿。

在「笔记」菜单中选择「启用 Vim」。普通模式可用 `h` `j` `k` `l` 移动，`0` 和 `$` 跳到行首、行尾。`i` 在当前位置插入，`a` 在下一个位置插入，`Esc` 返回普通模式。在同一菜单选择「关闭 Vim」。

「笔记」和「浏览」位于窗口顶部正中。点未选中的标签可切换页面，点当前标签可打开菜单。Linux 桌面可用 `Alt+1` 和 `Alt+2` 切换。浏览器页内按 `Ctrl+L` 聚焦地址栏。服务启用 QUIC 后，登录用户可输入地址或使用「浏览」菜单中的常用网站。网站要求验证时，请按网页提示手动完成。WebKit 通过本机代理和已认证的 QUIC 连接访问网页。注销或隧道中断会关闭网页并清空地址和历史。连接恢复后可重新打开网页。

`tests/browser_proxy.rs` 使用正式的本机代理和受控 QUIC 测试出口，验证 HTTP、HTTPS、重定向、子资源、WebSocket 及断连后无直连。测试证书只在临时测试会话中受信任。

根目录的 `cargo build --release` 生成 `workspace`（NSH 桌面）和 `workspace-server`（登录服务）。二进制位于 Cargo 构建目录的 `release/` 下，本项目默认路径为 `target/release/`。如果 Cargo 配置了自定义构建目录，运行 `cargo metadata --no-deps --format-version 1` 查看 `target_directory`。要直接输入 `workspace` 启动，请将对应的 `release/` 目录加入 `PATH`。

### 在另一台 Linux 机器构建

从仓库根目录运行 `./build-remote.sh dev`，通过 SSH 在 `dev` 上构建桌面和服务端 Release 版。也可以运行 `./build-remote.sh`，使用本地 `.cargo-remote.toml` 中第一个 `[[remote]]` 的 `host`（需 Python 3.11 或更新版本）。脚本同步 Git 已跟踪的源码及其未提交修改。新文件需先 `git add`。

构建机需要 Rust、`rsync`、`flock` 和上文的 Linux 开发库。`dev` 的 WebKitGTK 6 库也可以放在 `~/.cache/workspace-remote/webkitgtk-6.0/usr`，其中的 `.pc` 文件应指向该目录下的头文件和库。构建产物在 `dev:~/.cache/workspace-remote/target/release/`，供同架构且系统库兼容的机器使用。

根目录的 `cargo test --locked` 同时测试桌面和登录服务。使用 NSH CLI 0.7.1 运行 `nsh` 命令。Cargo 锁定到 0.7.1，Linux 后端针对 GTK 4.20 及以上版本使用 `gtk-interface-color-scheme`。Linux 的 `workspace` 进程默认使用 OpenGL 渲染器。如果设置 `GSK_RENDERER`，则使用该值。设计与验证记录见 `DESIGN.md`。
