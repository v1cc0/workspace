# Workspace 服务端

本地浏览器通过 `dev-oauth.pages.dev` 完成 GitHub 授权。`workspace-server` 使用原生 Turso 文件保存账号、Workspace 会话和笔记。从仓库根目录执行以下命令即可启动。

```sh
cargo run --release --locked -p workspace-server -- serve
```

已将二进制放入 `PATH` 时，可以直接运行 `workspace-server serve`。首次启动会在 `~/.config/workspace/server/` 生成 `config.toml` 和 `auth.db`。若设置了绝对路径 `XDG_CONFIG_HOME`，则使用 `$XDG_CONFIG_HOME/workspace/server/`。重启会读取已有配置和数据库。默认数据库会在启动时升级到版本 2，并保留现有会话。使用 `WORKSPACE_DB_PATH` 指定其他数据库时，先对该路径运行 `workspace-server migrate`。

服务默认监听 `127.0.0.1:8789`。可在服务端配置文件中更改 `listen` 和 `public_origin`。环境变量 `WORKSPACE_LISTEN` 和 `WORKSPACE_PUBLIC_ORIGIN` 优先。使用 HTTPS 反向代理时，将 `public_origin` 设为外部访问地址，例如 `https://workspace.example.org`。在网关的 `ALLOWED_REDIRECT_URIS` 中登记该来源的完整 `/v1/auth/github/callback` 地址。本机回环地址由网关允许。反向代理的访问日志应省略回调查询参数。GitHub 密钥保存在网关。

登录后的桌面可通过 `/v1/notes` 查询笔记标题，通过 `/v1/notes/{id}` 读写标题和正文。服务根据登录会话识别笔记所属的 GitHub 账户。保存要求版本匹配，以防较旧的草稿覆盖新版本。每篇笔记的标题最多 120 字，Markdown 正文最多 1 MiB。

远程浏览默认关闭。要启用它，在服务端 `config.toml` 添加以下配置并重启服务。

```toml
[tunnel]
listen = "0.0.0.0:4433"
endpoint = "workspace.example.org:4433"
server_name = "workspace.example.org"
certificate = "fullchain.pem"
private_key = "privkey.pem"
```

`listen` 是服务监听的 UDP 地址。`endpoint` 必须能从桌面访问，`server_name` 必须与证书匹配。桌面默认用系统信任库验证证书。证书和私钥可使用绝对路径，也可相对于服务端配置目录。部署时开放相应 UDP 端口，证书续期后重启服务。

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
```

在上一级目录的桌面 `config.toml` 添加 `tunnel_certificate = "server/localhost-cert.pem"`，然后重启服务和桌面。桌面只在 QUIC 握手中使用这张证书，仍会验证 `server_name`。服务启动时会打印 `Workspace QUIC tunnel listening on 127.0.0.1:4433`。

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
