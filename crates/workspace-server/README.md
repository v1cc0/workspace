# Workspace 服务端

本地浏览器通过 `dev-oauth.pages.dev` 完成 GitHub 授权。`workspace-server` 使用原生 Turso 文件保存账号、Workspace 会话和笔记。从仓库根目录执行以下命令即可启动。

```sh
cargo run --release --locked -p workspace-server -- serve
```

已将二进制放入 `PATH` 时，可以直接运行 `workspace-server serve`。首次启动会在 `~/.workspace-server/` 生成 `config.toml` 和 `auth.db`。重启会读取已有配置和数据库。默认数据库会在启动时升级到版本 3，并保留现有账户、会话和笔记。使用 `WORKSPACE_DB_PATH` 指定其他数据库时，先对该路径运行 `workspace-server migrate`。

从旧版本升级时，先停止旧服务，再将 `~/.config/workspace/server/` 整目录移到 `~/.workspace-server/`。若设置了 `XDG_CONFIG_HOME`，旧目录位于 `$XDG_CONFIG_HOME/workspace/server/`。整目录移动可保留数据库的 WAL 文件和相对路径引用的证书。

服务默认监听 `127.0.0.1:8789`。可在服务端配置文件中更改 `listen` 和 `public_origin`。环境变量 `WORKSPACE_LISTEN` 和 `WORKSPACE_PUBLIC_ORIGIN` 优先。使用 HTTPS 反向代理时，将 `public_origin` 设为外部访问地址，例如 `https://workspace.example.org`。在网关的 `ALLOWED_REDIRECT_URIS` 中登记该来源的完整 `/v1/auth/github/callback` 地址。本机回环地址由网关允许。反向代理的访问日志应省略回调查询参数。GitHub 密钥保存在网关。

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

API 地址填 HTTPS 443 端口的基础地址，例如 `https://api.example.org/v1`。只填写域名时默认使用 `/v1`。两个模型段可以分别配置，思考等级可省略。保存后重启 `workspace-server`。

桌面使用 Workspace 会话调用 `POST /v1/assistant/respond` 和 `POST /v1/assistant/image`。所有登录 Workspace 的 GitHub 账户均可调用配置好的模型。所有账户共享滚动一分钟的限额。`GLOBAL_RPM_ASSISTANT` 设置文字助手限额，`GLOBAL_RPM_IMAGE` 设置图片生成和改图的合计限额。填写带引号的正整数。省略时，文字助手默认 6 次，图片默认 3 次。超过限额返回 HTTP `429`。服务器同时处理最多四条请求，每个账户最多一条。用量由服务器配置的模型账号承担。反向代理须支持流式 SSE 和至少 28 MiB 请求体，以容纳编码后的 20 MiB PDF。Workspace 桌面继续将完成的对话保存在本机。发送的提示词、选中的附件和主动共享的网页文字会交给配置的供应商。

## 微信登录的接入前置（待实现）

Workspace 桌面端可使用微信开放平台的「网站应用」扫码授权。先完成开发者资质认证、网站应用审核和微信登录权限申请。准备可访问的产品官网、应用名称和图标、用户协议及审核资料。官网、申请主体和备案资料须满足平台审核规范。个人类目、境外主体和备案材料以申请后台的适用要求为准。[应用审核规范](https://developers.weixin.qq.com/doc/oplatform/Website_App/operation.html) · [网站应用授权登录](https://developers.weixin.qq.com/doc/oplatform/developers/dev/auth/web)

获批后准备 `AppID`、`AppSecret` 和公开可达的 HTTPS 回调。在平台登记回调域或精确地址。先复用系统浏览器与桌面轮询。服务端校验一次性 `state`，用授权码向微信换取账号标识，再签发 Workspace 会话。`AppSecret` 留在服务端。后续可在受控登录页使用官方 `WxLogin` 组件显示扫码入口。登录页须在建立 QUIC 隧道之前可达。[网站应用开发配置](https://developers.weixin.qq.com/doc/oplatform/developers/product/webapp/)

接入时需要将外部身份与 Workspace 账户分开。保留既有账户及其笔记和本机加密库归属，另存 GitHub 与微信的身份映射。微信身份用网站应用 `AppID` 下的 `openid`。同一个人用两种方式访问原笔记时，绑定须由用户确认并证明对两边账号的控制。登录后的远程浏览继续使用 Workspace 会话。

## 笔记数据库

- `DELETE /v1/notes/{id}?revision=N` 删除当前账户指定版本的笔记。笔记缺失时返回 `204`，版本不符时返回 `409`。
- `GET /v1/notes?q=关键词` 搜索标题和正文。省略 `q` 时，列表返回由 Turso 物化视图增量更新的账户笔记总数。
- `PUT /v1/notes/{id}/embedding` 接受 `revision`、`model` 和 `vector`。`POST /v1/notes/search/vector` 接受 `model` 和 `vector`，按余弦距离返回最多 20 条当前版本的笔记。向量由调用方生成，支持 1–4096 个数字。两条接口都需要账户会话。
- `WORKSPACE_DB_IO=io_uring` 在 Linux 启用异步磁盘 I/O。Windows 可指定 `iocp`，其他情况默认使用 `syscall`。
- `WORKSPACE_DB_MULTIPROCESS_WAL=1` 启用实验性多进程 WAL。使用支持共享 WAL 的本地文件系统，并让共享数据库的进程使用相同 Turso 版本和配置。Windows 需要同时启用 `iocp`。先停止所有实例再迁移数据库。
- `WORKSPACE_DB_KEY_FILE` 可指向一个包含 64 个十六进制字符的密钥文件，为新库启用 AEGIS-256。迁移和运行必须使用同一密钥文件。将密钥与数据分开保管。现有明文库需先备份并导出，再导入新加密库。

服务端使用 Turso 0.9.0 预发行版。此版本修复了 0.8.4 的全文索引构建问题。物化视图需要 WAL。MVCC 与该版本的物化视图互斥，因此笔记库使用 WAL。Turso 的 `tursopg` 前端需要自己的 PostgreSQL 模式和关系目录。现有笔记库基于 SQLite 模式，接入 PostgreSQL 协议需先制定数据迁移或单独数据库的同步方案。

## 远程浏览

远程浏览默认关闭。要启用它，在服务端 `config.toml` 添加以下配置并重启服务。

```toml
[tunnel]
listen = "0.0.0.0:4433"
endpoint = "workspace.example.org:4433"
server_name = "workspace.example.org"
certificate = "fullchain.pem"
private_key = "privkey.pem"
```

`listen` 是服务监听的 UDP 地址。`endpoint` 必须能从桌面访问，`server_name` 必须与证书匹配。如果登录域名通过 Cloudflare 代理，请用公网 IP 或仅 DNS 的记录作为 QUIC `endpoint`，并开放对应的 UDP 端口。普通 HTTPS 反代不转发这个 QUIC 隧道。证书和私钥可使用绝对路径，也可相对于服务端配置目录。证书续期后重启服务。

登录和恢复会话时，`/v1/me` 返回隧道设置。桌面使用系统信任库验证 QUIC 证书。若证书由私有 CA 签发，在服务端 `[tunnel]` 设置 `trust_certificate` 为该 CA 的公用 PEM 文件。服务端通过已认证的登录 API 下发证书。不要将 `trust_certificate` 指向私钥。

桌面和服务在同一台 Linux 机器上时，可使用本机证书。进入 `server/config.toml` 所在目录，生成一张有效期为 365 天的证书。

```sh
(umask 077 && openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 \
  -noenc -days 365 -subj /CN=localhost \
  -addext subjectAltName=DNS:localhost -addext basicConstraints=critical,CA:FALSE \
  -keyout localhost-key.pem -out localhost-cert.pem)
```

在服务端 `config.toml` 添加以下配置。

```toml
[tunnel]
listen = "127.0.0.1:4433"
endpoint = "127.0.0.1:4433"
server_name = "localhost"
certificate = "localhost-cert.pem"
private_key = "localhost-key.pem"
trust_certificate = "localhost-cert.pem"
```

重启服务和桌面。桌面只在 QUIC 握手中使用服务器下发的证书，仍会验证 `server_name`。服务启动时会打印 `Workspace QUIC tunnel listening on 127.0.0.1:4433`。

如果 VPS 已有 `he-router` 的 HE 路由，可在 `[tunnel]` 加上 `he_router_config = "/data/he-router/config.toml"`。Workspace 读取 `ipv6_prefix` 和 `[server]` 的 `auth-token`，用它们为每个已认证的 Workspace 会话派生源 IPv6。密钥留在 VPS。支持 IPv6 的目标优先使用 HE 地址。仅支持 IPv4 的目标继续走 VPS 的 IPv4。VPS 需要启用 `net.ipv6.ip_nonlocal_bind`，并将该前缀路由到本机。可将 `certificate` 和 `private_key` 指向已有的 QUIC 证书和私钥。

QUIC 只接受有效的 Workspace 会话。服务限制出口为公网 IP 的 TCP 80 和 443 端口，并拒绝包含私网结果的域名解析。部署时用出口防火墙阻止访问本机和部署环境中的内部网段。注销会关闭当前会话的活动隧道。

从仓库根目录运行 `cargo run --release --locked --bin workspace` 可使用 NSH 桌面验收登录、重启恢复和退出。也可以在另一个终端运行下面的 API 冒烟测试。浏览器完成授权后，命令显示当前 GitHub 用户并注销测试会话。

```sh
python3 - <<'PY'
import base64, hashlib, json, secrets, time, urllib.error, urllib.request, webbrowser

origin = "http://127.0.0.1:8789"
verifier = secrets.token_urlsafe(32)
challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip("=")


def request(path, data=None, token=None):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    body = None if data is None else json.dumps(data).encode()
    try:
        with urllib.request.urlopen(urllib.request.Request(origin + path, body, headers), timeout=10) as response:
            return response.status, json.loads(response.read() or b"{}")
    except urllib.error.HTTPError as error:
        return error.code, {"error": error.reason}


status, flow = request("/v1/auth/flows", {"code_challenge": challenge})
if status != 201:
    raise SystemExit(f"创建登录流程失败，HTTP {status}")
print("请在浏览器完成 GitHub 授权", flow["login_url"], flush=True)
webbrowser.open(flow["login_url"])
deadline = time.monotonic() + flow["expires_in"]
while time.monotonic() < deadline:
    status, session = request(f"/v1/auth/flows/{flow['flow_id']}/exchange", {"verifier": verifier})
    if status == 200:
        token = session["token"]
        try:
            status, profile = request("/v1/me", token=token)
            if status != 200:
                raise SystemExit(f"读取用户失败，HTTP {status}")
            print(profile)
        finally:
            status, _ = request("/v1/auth/logout", {}, token)
            if status != 204:
                print(f"注销失败，HTTP {status}")
        break
    if status != 202:
        raise SystemExit(f"登录失败，HTTP {status}")
    time.sleep(flow["interval"])
else:
    raise SystemExit("登录已过期")
PY
```

`cargo test --locked` 使用本机 HTTP 服务器、模拟网关和真实 Turso 数据库验证流程。桌面启动与登录见 [桌面说明](../workspace-desktop/README.md)。QUIC 鉴权见 [迁移计划](../../NSH_MIGRATION_PLAN.md)。
