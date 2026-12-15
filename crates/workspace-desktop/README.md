# Workspace 桌面版

Linux 和 Windows 默认使用 NSH Rust + GPUI。编辑器、Markdown 预览和助手在主程序 `workspace` 中运行。「浏览」页使用独立的 Servo 0.9.0 子进程。macOS 保留原生入口。

## 构建与启动

Linux 需要可用的 Vulkan 驱动。Windows 需要 x64 MSVC 工具链、Windows SDK 和 ANGLE。主程序和 Servo 分开构建，因为它们依赖不同版本的 ICU。云端浏览和笔记外链图片还需要单独构建的 `workspace-cloud`。请把三个可执行文件放在同一目录。Linux 在仓库根目录执行以下命令，构建并配齐三个程序：

```sh
./build-desktop.sh
./target/debug/workspace
```

发行版用 `./build-desktop.sh --release`，再启动 `./target/release/workspace`。如果终端报告 Servo 不认识 `cloud` 命令，请重新运行脚本并重启桌面。单独构建主程序不会更新同目录的 Servo。

手动构建命令如下：

```sh
cargo build --release --locked -p nsh-app-workspace --bin workspace
cargo build --release --locked --manifest-path crates/workspace-servo/Cargo.toml --target-dir target
cargo build --release --locked --manifest-path crates/workspace-xray/Cargo.toml --bin workspace-cloud --target-dir target
./target/release/workspace
```

如果所用 Cargo 忽略 `--target-dir`，把 `crates/workspace-servo/target/release/workspace-servo` 和 `crates/workspace-xray/target/release/workspace-cloud` 复制到 `target/release/`。Windows 使用相同的三条构建命令，将 `workspace.exe`、`workspace-servo.exe`、`workspace-cloud.exe` 和 Servo 构建目录 `release/build/mozangle-*/out/` 的 `libEGL.dll`、`libGLESv2.dll` 放在同一目录。

### 测试

从仓库根目录运行 `cargo test --locked` 和 `nsh check crates/workspace-desktop`。Linux 云端浏览回归测试使用主程序旁的 `target/debug/workspace-servo`。先执行 `./build-desktop.sh`，再在隔离环境中运行 `cargo test --locked -p nsh-app-workspace --lib browser:: -- --ignored`。NSH CLI 0.9.0 的无头测试使用 `nsh test crates/workspace-desktop`。无头和窗口测试都可能恢复已登录账户。测试前请使用隔离的配置、数据、运行目录、凭据和独立的 D-Bus 会话，设置 `WORKSPACE_PUBLIC_ORIGIN=http://127.0.0.1:1`。原生验收直接运行构建出的 `workspace`，检查窗口、浏览和退出。

### 账户和设置

桌面默认连接 `https://ws.studiov.top`。点击「使用 GitHub 登录」，在系统浏览器授权，再回到桌面确认 GitHub 用户名。开发或自托管时，可设置 `WORKSPACE_PUBLIC_ORIGIN` 覆盖地址，例如 `WORKSPACE_PUBLIC_ORIGIN=http://127.0.0.1:8789 workspace`。本机服务的安装见 [登录服务说明](../workspace-server/README.md)。

首次运行 `workspace` 时，应用在 `~/.config/workspace/` 创建 [config.toml.example](config.toml.example)。若设置了绝对路径 `XDG_CONFIG_HOME`，应用使用 `$XDG_CONFIG_HOME/workspace/`。应用保留目录中已有的示例和配置文件。

`config.toml` 只用于窗口缩放等本机偏好。桌面不再读取 `backend`、`public_origin` 或 `tunnel_certificate`，也不读取服务端配置。下次保存窗口缩放时会移除这些旧字段，保留其他设置。

桌面在启动时从系统凭据库恢复会话，再向服务验证。Linux 登录后保存会话时，如果钥匙串已锁定，Workspace 会请求系统弹出解锁窗口。取消解锁或凭据库不可用时，登录仅在本次运行有效。可在账户菜单选择「重试保存登录」。退出登录会撤销当前服务端会话并清除已保存的凭据。若服务不可达，桌面会提示远端会话尚未撤销。

右上角缩放尺可点击或拖动，范围为 50%–200%，每格 10 个百分点。点亮尺下的粉色线后，可在尺上滚动鼠标滚轮调整；移开鼠标即退出滚轮调整。也可用 `Ctrl+-`、`Ctrl+=` 调整，或用 `Ctrl+0` 恢复 100%。缩放应用于窗口界面、Markdown 内容和浏览器页面。日食图标单击切换浅色或深色，启动时跟随系统。GitHub 账户菜单只保留账户操作。

底部状态栏中间的放大镜可搜索当前草稿、有权访问的本机和云端笔记，以及当前账户在本机的助手对话文字。点击结果可打开笔记或跳到对话。左侧显示当前页面状态；点击右侧错误可查看日志和处理建议。

用 `workspace` 启动时，应用从 `~/.config/workspace/config.toml` 读取整数百分比。`window_scale = 130` 表示 130%。如果值缺失或无效，应用使用 100%。快捷键调整后立即保存，下次启动会恢复该比例。若配置无法写入，状态栏会提示，当前窗口仍可缩放。

点击左上角的「未命名笔记」即可编辑标题。登录后，停止输入片刻，应用就会将标题和 Markdown 正文保存到服务器。状态栏显示保存结果。也可以选「保存」或按 `Ctrl+S`（macOS 上为 `Command+S`）立即保存。

点当前选中的「笔记」标签打开菜单。选择「新建笔记」开始写作。「打开云端笔记」和「打开本机笔记」都可按标题和正文搜索。未登录时可用「打开 Markdown 文件」打开任意位置的单个文件。

登录后选择「导入 Markdown 文件目录」，再在系统选择器中选择文件夹。Workspace 导入该目录直属的 `.md` 和 `.markdown` 文件，不扫描子目录，不修改源文件。相同路径和内容不会重复导入。文件先写入当前账户的本机库，再自动同步。窗口重开后，验证账户即可继续同步。可以在「打开本机笔记」中查看已导入的文件。

桌面将账户资料、隧道设置、本机笔记和助手对话放在同一个加密 Turso 数据库 `~/.config/workspace/workspace.db`。数据库密钥与登录令牌都保存在系统钥匙串。断网时，如果钥匙串中的凭据与此前已验证的会话相符，仍可打开本机笔记和对话；云端服务仍需在线验证。

升级后首次打开本机笔记库时，Workspace 会复制同一登录地址、同一账户的旧笔记，保留旧库。先通过「打开本机笔记」和「恢复待同步笔记」检查每个旧账户，再删除 `notes/`。旧地址的笔记不会归到新地址名下。若 `server/` 中曾有自托管数据库，请先按服务端说明迁移或备份；桌面不会把服务端数据复制到 `workspace.db`。

可用「另存为 Markdown」保留正文的本地副本。手动保存已打开的本地文件时，应用检测到磁盘版本有改动会保留草稿。打开其他笔记或关闭窗口前，应用会先尝试保存；若草稿未写入本机或服务器，应用会询问是否放弃。

在「笔记」菜单选择「删除笔记」并确认，可删除当前草稿或 Workspace 笔记。删除已同步的笔记需连接服务器，成功后会移除云端笔记和本机副本。直接打开的 Markdown 文件会移到系统废纸篓。

选择「另存为 PDF」，在系统对话框中指定文件名和位置。PDF 在本机排版并包含当前标题和正文。不加载引用图片，不覆盖已有 PDF，也不修改笔记。Mermaid 在 PDF 中保留代码块。导出中文时，系统需要安装覆盖中文的字体，例如 Noto Sans CJK。

在「笔记」菜单选择「渲染笔记」可预览整篇。预览会在本机把 `mermaid` 代码块渲染成图表，例如流程图和时序图。单个图表的源码上限为 16 KiB。遇到语法错误或不支持的写法时，预览会保留该图的源码并显示提示。预览正文、表格和代码使用与编辑器相同的字号。外链 PNG、JPEG、GIF 和 WebP 通过已认证的 Xray 隧道加载，不会从桌面直连。支持网站默认端口上的 HTTPS 和 HTTP，单张最多 8 MiB、每边最多 4096 像素；离线时内嵌 PNG 仍可预览。点击「返回编辑原文」可继续编辑原有草稿。

在「笔记」菜单中选择「启用 Vim」。普通模式可用 `h` `j` `k` `l` 移动，`0` 和 `$` 跳到行首、行尾。`i` 在当前位置插入，`a` 在下一个位置插入，`Esc` 返回普通模式。在同一菜单选择「关闭 Vim」。

「笔记」和「浏览」位于窗口顶部正中。点未选中的标签可切换页面，点当前标签可打开菜单。Linux 桌面可用 `Alt+1` 和 `Alt+2` 切换。浏览器页内按 `Ctrl+L` 聚焦地址栏。

「浏览」默认选择云端网络。登录 Workspace 并建立 Xray 隧道后，状态栏会显示「正在使用云端网络」。Linux 需要 `/usr/bin/bwrap`（Bubblewrap）和可用的非特权用户命名空间。Windows 使用独立的 AppContainer，首次打开网页时会把 Servo 和 ANGLE 复制到临时配置目录。网络隔离或隧道不可用时，不会改用本机直连。

同一会话短暂断线时，已打开的页面仍可操作。客户端每 60 秒检查登录状态并尝试恢复已断开的隧道。原连接上的请求可能失败，应用不会自动重发。重连后可刷新。退出登录或会话失效时关闭云端页面。

在「浏览」菜单选择「使用本机网络浏览」可直接访问网页，无需登录。切换网络会关闭旧进程，历史和网站登录状态不跨进程保留。切到已连接的云端会重新打开当前网页。切回本机后需手动打开地址。详见[浏览器验收计划](../../BROWSER_MIGRATION_PLAN.md)。

当前内嵌 Servo 构建未启用视频播放后端，YouTube 搜索页也可能无法完整显示。本机模式下，可在「浏览」菜单选择「在默认浏览器打开」。系统浏览器使用自己的网络和登录状态，不使用 Workspace 的云端隧道。

### 云端隧道设置

登录、同步和助手只使用 Workspace HTTPS API，默认是 `https://ws.studiov.top`。云端浏览和笔记外链图片使用 [Workspace 网关](../workspace-server/README.md#远程浏览)。API 下发网关主机名、内层 TLS 名称、端口和可选的公开信任证书。主程序在内层 TLS 中验证 Workspace 会话。Servo 不接收 Xray 凭据，Xray 不接收 Workspace 登录令牌的明文。

桌面无需本地隧道配置文件。管理员在服务端按 GitHub 数字 ID 授权。未授权的账户仍可登录、同步或使用助手。桌面按服务器和账户把非敏感网关信息保存到加密的 `workspace.db`。Xray 认证信息只通过已登录的 HTTPS 请求取得，留在内存，经匿名管道交给 `workspace-cloud`，不写入数据库或命令行。应用不会读取或自动删除旧的明文文件。迁移后请撤销旧凭据并自行清理旧文件。

`hysteria_address` 必填，必须是 IPv6 地址；Hysteria 2 直接连接该地址，不查询 DNS，仍以 `endpoint` 作为 TLS SNI 并验证证书。VLESS/XHTTP 使用 `endpoint` 作为连接域名、HTTP Host 和 TLS 名称。两个入口都要提供该域名的受信任证书。优先尝试 Hysteria 2；若建立连接失败，尝试 Ferron 后的 VLESS/XHTTP，后续优先复用成功的通道。网关拒绝认证时立即停用会话，不切换入口。发出目标地址后不重试。没有匹配配置或可用通道时，云端浏览和外链图片不可用，不影响登录或本机浏览。

根目录的 `cargo build --release` 生成 `workspace`（NSH 桌面）和 `workspace-server`（登录服务）。二进制位于 Cargo 构建目录的 `release/` 下，本项目默认路径为 `target/release/`。如果 Cargo 配置了自定义构建目录，运行 `cargo metadata --no-deps --format-version 1` 查看 `target_directory`。要直接输入 `workspace` 启动，请将对应的 `release/` 目录加入 `PATH`。

### 助手

通过 GitHub 登录 Workspace 后，桌面向 Workspace 的 HTTPS API 发送助手请求。服务器使用 `~/.workspace-server/config.toml` 中的模型和密钥调用供应商。文字回复逐段显示，图片完成后返回原始 PNG。所有已登录用户都可使用服务器配置好的模型。助手可独立于浏览用的 Xray 隧道运行。见[服务端模型配置](../workspace-server/README.md#助手模型)。

拖动分隔线或按 `Alt+Shift+←/→` 调整助手宽度。点分隔线旁的 `›` 收起右栏，点窗口右缘的 `‹` 恢复原来的宽度。笔记和浏览共用对话与输入草稿。`Enter` 发送，`Shift+Enter` 换行，生成时可点「停止」。

助手知道当前标签页。在「笔记」中，可以说「把这篇文章追加到当前笔记」或「画 Mermaid 流程图并预览」。追加会写入当前编辑器，替换正文前会显示拟写入的内容。写入后的笔记沿用现有的保存与同步流程。

在「笔记」页的助手输入区选择「添加 PDF」，一次可附加一个不超过 20 MiB 的 PDF。选择文件后，可输入摘要要求，也可直接点「发送」使用默认摘要。文件在发送时才交给模型。确认摘要后点「追加到笔记」，应用会检查原笔记是否仍是发送时的版本，再把摘要写入编辑器。

输入描述后点「生成图片」，再选 4:3、16:9、16:10、3:4、9:16 或 10:16。配置的图片模型需要支持自定义尺寸。双击结果可在系统图片查看器中打开，也可保存原始 PNG、追加到当前笔记或加入聊天草稿。大图会缩小副本以适应笔记的 1 MiB 上限。可先点结果下方的「插入到聊天」，输入想改的内容，然后点「生成图片」并选比例。选比例后，原图和修改说明才会发送到图片 API 的 `/images/edits`，修改结果作为新图保留，不覆盖原图。普通「发送」仍把附件交给聊天模型。

在笔记或助手消息中选中文字，右键选择「加入当前笔记」。选区会作为引用追加到当前笔记。Servo 的网页选区、网页共享和助手网页操作仍待接入。

完成的对话（含图片）按服务器和账户保存在本机，重开后可继续。未发送的草稿、中断的回复、PDF 原件和待确认操作不保存。每次发送会附带当前标签页最近 12 轮普通成功对话。附加过 PDF 或图片、生成过图片的对话不会随之后的请求重发，已有笔记和浏览历史也不会自动发送。请求关闭 Responses 对象存储。API 用量由配置的服务商计费。

### GPUI 笔记性能与复测

桌面使用 NSH Rust。入口在 `src/main.rs` 的 `AppSource::Rust`，`App.test.tsx` 用于测试。GPUI 负责编辑和 Markdown 预览，Servo 子进程负责「浏览」页。云端浏览的启用条件见[桌面浏览器验收计划](../../BROWSER_MIGRATION_PLAN.md)。

性能基线为 `258f2a2`。当时编辑器已把大段 Base64 显示为省略号，但每次改字仍会重新扫描整篇笔记。助手追加图片另有缩图、编码和自动预览开销。

1. **先测优化构建。** 在同一机器和窗口下比较开发版与下方的 release 主程序，保持 Servo 版本不变。使用隔离的测试配置、凭据和本地服务。用相同正文分别测试纯文本、单图和多图，编码总量取 64、512、960 KiB，整篇不超过 1 MiB。分别测图片前后连续输入、粘贴、助手追加、进入预览和返回编辑。记录按键到画面的中位数和第 95 百分位、最长主线程停顿、峰值内存和预览首图耗时。只记录耗时与大小。
2. **先处理实测最慢的环节。** 若输入慢，分别计时折叠扫描、文本复制、光标位置转换和排版。优先复用未变的折叠区间，仅重扫改动附近及相邻折行。跨区删除、撤销或无法确定边界时回退全文扫描。若复制仍占主要时间，再评估共享草稿快照或增量编辑。若追加或预览慢，分开测缩图、Markdown 解析和图片解码，再决定是否复用解码结果或把耗时工作移出界面线程。
3. **达到目标即停止。** 建议在 Linux 和 Windows 各测至少 200 次按键。目标为 60 Hz 下 95% 的按键在 33 毫秒内显示，且带图笔记比同正文纯文本多用不超过一帧。检查中文输入、选区、复制、撤销、预览往返、自动保存和重新打开，图片数据须逐字节一致。保留现有 Markdown 和同步格式。

```sh
cargo build --release --locked -p nsh-app-workspace --bin workspace
```

#### 实测结果

Linux Ryzen 7 7840HS、rustc 1.100.1、隔离 Wayland 窗口 1400×900。使用含有效 PNG 的合成笔记，在图片前后分别交替输入字母和退格各 100 次，采集字符区域的像素变化。下表是图片后方的输入 p95 和打开预览至首图出现的中位数，单位均为毫秒。预览每组测 5 次，计时从释放菜单项开始。原 Release 使用优化前代码，四图预览基线取仅完成输入优化时的结果。

| 编码量 | 原 Release 输入 | 优化后输入 | 优化前预览 | 优化后预览 |
| --- | ---: | ---: | ---: | ---: |
| 纯文本 | 4.71 | 4.76 | — | — |
| 64 KiB 单图 | 5.54 | 5.31 | 45.94 | 33.62 |
| 512 KiB 单图 | 5.77 | 6.31 | 82.69 | 48.84 |
| 960 KiB 单图 | 8.09 | 7.30 | 104.24 | 52.03 |
| 960 KiB 四图 | 8.39 | 6.73 | 103.00 | 51.45 |

原开发版在 960 KiB 单图后的输入 p95 为 71.31 毫秒。建议使用 Release。编辑器在短行插入单个字符时可复用折叠区间，光标和选区计算按 ASCII 字节数跳过编码。遇到可能改变折行的编辑则重新扫描。最终单图粘贴和返回编辑中位数分别为 11.63 和 52.69 毫秒。

相同单图的独立微测中，Markdown 解析中位数为 84.53 毫秒，Base64 解码为 0.28 毫秒。预览临时缩短至少 4096 字节的 PNG 编码，解析后按顺序恢复完整图片地址。只在所有替换项都被解析为顶层段落图片时使用该结果。否则按原文解析。编辑、复制原文、保存与同步均使用完整 Markdown。

Windows 11 的独立 Release 测试窗口从合成文件初始化草稿。纯文本、960 KiB 单图前后各测 100 次，窗口消息至屏幕采样的 p95 分别为 78.87、78.86、78.69 毫秒。单次空采集中位数约 18 毫秒，读数还包含探针的 8 毫秒等待。图片带来的额外延迟很小，绝对值未达到 33 毫秒目标。该测试只覆盖输入改动，未测 Windows 的预览提速。

### 在另一台 Linux 机器构建

从仓库根目录运行 `./build-remote.sh dev`，通过 SSH 在 `dev` 上构建桌面和服务端 Release 版。也可以运行 `./build-remote.sh`，使用本地 `.cargo-remote.toml` 中第一个 `[[remote]]` 的 `host`（需 Python 3.11 或更新版本）。脚本同步 Git 已跟踪的源码及其未提交修改。新文件需先 `git add`。

构建机需要 Rust、`rsync`、`flock` 和桌面及 Servo 的构建依赖。两个 Cargo 工作区共用输出目录。使用标准 Cargo 时，桌面主程序、Servo 和服务端位于 `dev:~/.cache/workspace-remote/target/release/`。
