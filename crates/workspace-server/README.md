# Workspace 服务端

`workspace-server` 提供 GitHub 登录、笔记同步和可选的助手服务。云端浏览仅对有访问权限的账户可用。从仓库根目录执行以下命令即可启动本地服务。

```sh
cargo run --release --locked -p workspace-server -- serve
```

已将二进制放入 `PATH` 时，可以直接运行 `workspace-server serve`。首次启动会在 `~/.workspace-server/` 生成 `config.toml` 和 `auth.db`。重启会读取已有配置和数据库。默认数据库会在启动时升级到版本 3，并保留现有账户、会话和笔记。使用 `WORKSPACE_DB_PATH` 指定其他数据库时，先对该路径运行 `workspace-server migrate`。

从旧版本升级时，先停止旧服务，再将 `~/.config/workspace/server/` 整目录移到 `~/.workspace-server/`。若设置了 `XDG_CONFIG_HOME`，旧目录位于 `$XDG_CONFIG_HOME/workspace/server/`。整目录移动可保留数据库和配套的 WAL 文件。

可在服务端配置文件中更改 `listen` 和 `public_origin`。环境变量 `WORKSPACE_LISTEN` 和 `WORKSPACE_PUBLIC_ORIGIN` 优先。对外提供服务前，先在入口为发起登录的请求设置限速，并确认一个来源达到限额后，其他来源仍能登录。

登录后的桌面可通过 `/v1/notes` 查询笔记标题，通过 `/v1/notes/{id}` 读写标题和正文。服务根据登录会话识别笔记所属的 GitHub 账户。保存要求版本匹配，以防较旧的草稿覆盖新版本。每篇笔记的标题最多 120 字，Markdown 正文最多 1 MiB。

## 助手模型

将模型配置填入服务器上的 `~/.workspace-server/config.toml`，并设置权限为 `0600`。以下示例使用占位密钥。

```toml
[model.assistant]
GLOBAL_RPM_ASSISTANT = "15"
OPENAI_API_URL = "https://api.example.org/v1"
OPENAI_API_KEY = "replace-with-text-key"
OPENAI_BASE_MODEL = "gpt-6.2-sol"
OPENAI_MODEL_THINKING_EFFORT = "xhigh"

[model.image]
GLOBAL_RPM_IMAGE = "10"
OPENAI_IMAGE_URL = "https://api.example.org/v1"
OPENAI_IMAGE_KEY = "replace-with-image-key"
OPENAI_IMAGE_MODEL = "gpt-image-2.6-flare"
```

API 地址填 HTTPS 基础地址，例如 `https://api.example.org/v1`。只填写域名时默认使用 `/v1`。两个模型段可以分别配置，思考等级可省略。保存后重启 `workspace-server`。

桌面使用 Workspace 会话调用 `POST /v1/assistant/respond` 和 `POST /v1/assistant/image`。所有登录 Workspace 的 GitHub 账户均可调用配置好的模型。所有账户共享滚动一分钟的限额。`GLOBAL_RPM_ASSISTANT` 设置文字助手上游请求限额，搜索后的续答也计入；`GLOBAL_RPM_IMAGE` 设置图片生成和改图的合计限额。填写带引号的正整数。省略时，文字助手默认 6 次，图片默认 3 次。首个请求超额时返回 HTTP `429`；已开始的续答若超额，则通过事件流报告。服务器同时处理最多四条请求，每个账户最多一条。用量由服务器配置的模型账号承担。

发送的提示词、选中的附件和主动共享的网页文字会交给配置的供应商。新版桌面带 `x-workspace-note-memory: 1` 发送普通笔记聊天时，还会发送当前标题和最多 64 KiB 的 Markdown，包括未保存的编辑；上下文字段不包含文件路径、笔记 ID 或 Workspace 会话凭据。普通笔记或浏览器聊天带此请求头时，模型可用 AiMem 按关键词查找同一登录账户已保存的 Markdown 和 MDX。索引只在服务器内存中构建，不保存第二份笔记，也不调用向量或嵌入服务。模型只收到有限的标题和摘录。每个账户最多索引 128 篇 Markdown 或 MDX 笔记，标题和正文合计最多 2 MiB。超过任一上限时，笔记搜索暂不可用，普通对话仍可继续。PDF 和图片请求不使用笔记搜索。工具查询、原始结果和推理项不会写入桌面对话归档。

近期对话与笔记搜索分开处理。桌面发送同一作用域最多四组已完成问答，每条历史消息不超过 1,024 UTF-8 字节、合计不超过 6,144 字节。服务端按原角色发送问答，当前消息最后；上游 Responses 请求使用 `store:false`，不引用供应商的历史 ID。工具续答复用同一份问答，并另外附上本轮需要的工具结果和推理项。请核对供应商的数据处理政策。

部署顺序：先更新服务器，再发布发送 `history` 的桌面版本。旧版桌面的当前消息仍可用，但旧格式的多条消息不作为历史回放；不识别 `history` 的旧服务器会拒绝带该字段的请求。文字供应商需要支持 Responses 函数调用和无存储续答。本次功能不需要迁移笔记数据库。

## 微信登录的接入前置（待实现）

Workspace 桌面端可使用微信开放平台的「网站应用」扫码授权。先完成开发者资质认证、网站应用审核和微信登录权限申请。准备可访问的产品官网、应用名称和图标、用户协议及审核资料。官网、申请主体和备案资料须满足平台审核规范。个人类目、境外主体和备案材料以申请后台的适用要求为准。[应用审核规范](https://developers.weixin.qq.com/doc/oplatform/Website_App/operation.html) · [网站应用授权登录](https://developers.weixin.qq.com/doc/oplatform/developers/dev/auth/web)

获批后准备 `AppID`、`AppSecret` 和公开可达的 HTTPS 回调。在平台登记回调域或精确地址。先复用系统浏览器与桌面轮询。服务端校验一次性 `state`，用授权码向微信换取账号标识，再签发 Workspace 会话。`AppSecret` 留在服务端。后续可在受控登录页使用官方 `WxLogin` 组件显示扫码入口。[网站应用开发配置](https://developers.weixin.qq.com/doc/oplatform/developers/product/webapp/)

接入时需要将外部身份与 Workspace 账户分开。保留既有账户及其笔记和本机加密库归属，另存 GitHub 与微信的身份映射。微信身份用网站应用 `AppID` 下的 `openid`。同一个人用两种方式访问原笔记时，绑定须由用户确认并证明对两边账号的控制。

## 笔记数据库

- `DELETE /v1/notes/{id}?revision=N` 删除当前账户指定版本的笔记。笔记缺失时返回 `204`，版本不符时返回 `409`。
- `GET /v1/notes?q=关键词` 搜索标题和正文。省略 `q` 时，列表返回由 Turso 物化视图增量更新的账户笔记总数。
- `PUT /v1/notes/{id}/embedding` 接受 `revision`、`model` 和 `vector`。`POST /v1/notes/search/vector` 接受 `model` 和 `vector`，按余弦距离返回最多 20 条当前版本的笔记。向量由调用方生成，支持 1–4096 个数字。两条接口都需要账户会话。
- `WORKSPACE_DB_IO=io_uring` 在 Linux 启用异步磁盘 I/O。Windows 可指定 `iocp`，其他情况默认使用 `syscall`。
- `WORKSPACE_DB_MULTIPROCESS_WAL=1` 启用实验性多进程 WAL。使用支持共享 WAL 的本地文件系统，并让共享数据库的进程使用相同 Turso 版本和配置。Windows 需要同时启用 `iocp`。先停止所有实例再迁移数据库。
- `WORKSPACE_DB_KEY_FILE` 可指向一个包含 64 个十六进制字符的密钥文件，为新库启用 AEGIS-256。迁移和运行必须使用同一密钥文件。将密钥与数据分开保管。现有明文库需先备份并导出，再导入新加密库。

服务端使用 Turso 0.9.0 预发行版。此版本修复了 0.8.4 的全文索引构建问题。物化视图需要 WAL。MVCC 与该版本的物化视图互斥，因此笔记库使用 WAL。Turso 的 `tursopg` 前端需要自己的 PostgreSQL 模式和关系目录。现有笔记库基于 SQLite 模式，接入 PostgreSQL 协议需先制定数据迁移或单独数据库的同步方案。

## 本地测试

从仓库根目录运行 `cargo test --locked`。测试使用本机服务和测试数据库。桌面启动与登录见[桌面说明](../workspace-desktop/README.md)。
