use std::{
    future::Future,
    sync::LazyLock,
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use sha2::{Digest, Sha256};

const START: &str = "/v1/auth/github/start";
// Keep the credential service name so an app ID change preserves existing sign-ins.
const VAULT: &str = "com.example.workspace.session";
const NOTES_VAULT: &str = "com.v1cc0.workspace.notes";

static RUNTIME: LazyLock<std::io::Result<tokio::runtime::Runtime>> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Configuration,
    Unavailable,
    InvalidResponse,
    Unauthorized,
    Expired,
    Denied,
    Browser,
    LoginTunnel,
    NoteConflict,
    NoteTooLarge,
    NoteDirectory,
    LocalNotes,
    TunnelUnavailable,
    TunnelStorage,
}

impl Error {
    pub fn message(self) -> &'static str {
        match self {
            Self::Configuration => "登录服务地址无效。请检查 WORKSPACE_PUBLIC_ORIGIN。",
            Self::Unavailable => "无法连接登录服务，请重试。",
            Self::InvalidResponse => "登录服务返回了无效响应，请重试。",
            Self::Unauthorized | Self::Expired => "登录已过期，请重新登录。",
            Self::Denied => "GitHub 授权未完成，请重试。",
            Self::Browser => "无法打开系统浏览器，请重试。",
            Self::LoginTunnel => {
                "无法使用 GitHub 登录通路。请确认 Zen、Firefox、Chromium 或 Chrome 已安装，并检查网络连接。"
            }
            Self::NoteConflict => "云端已有新版本，当前草稿仍保留。",
            Self::NoteTooLarge => "标题最多 120 字，正文最多 1 MiB。",
            Self::NoteDirectory => "无法读取所选目录。",
            Self::LocalNotes => "无法访问本机加密数据库。",
            Self::TunnelUnavailable => "云端隧道未配置。",
            Self::TunnelStorage => "无法保存服务器下发的隧道设置。",
        }
    }
}

pub(crate) fn start_proxy(
    task: impl Future<Output = std::io::Result<()>> + Send + 'static,
) -> std::io::Result<tokio::task::AbortHandle> {
    let runtime = RUNTIME
        .as_ref()
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let task = runtime.spawn(async move {
        if let Err(error) = task.await {
            log::error!("Local cloud proxy stopped: {error}");
        }
    });
    Ok(task.abort_handle())
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub async fn network<T: Send + 'static>(
    task: impl Future<Output = Result<T, Error>> + Send + 'static,
) -> Result<T, Error> {
    let handle = RUNTIME
        .as_ref()
        .map_err(|_| Error::Unavailable)?
        .spawn(task);
    let abort = AbortOnDrop(handle.abort_handle());
    let result = handle.await.map_err(|_| Error::Unavailable)?;
    drop(abort);
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VaultError {
    #[cfg(target_os = "linux")]
    Locked,
    #[cfg(target_os = "linux")]
    UnlockCancelled,
    Unavailable,
    Access,
    Storage,
    Worker,
}

impl VaultError {
    pub(crate) fn detail(self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::Locked => "Secret Service 报告系统钥匙串已锁定。",
            #[cfg(target_os = "linux")]
            Self::UnlockCancelled => "已取消系统钥匙串的解锁请求。",
            Self::Unavailable => "无法打开系统凭据库。",
            Self::Access => "系统拒绝访问凭据库。",
            Self::Storage => "凭据库未能完成读取、写入或删除操作。",
            Self::Worker => "凭据操作的后台任务未能完成。",
        }
    }

    pub(crate) fn suggestion(self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::Locked => "在系统密码管理器中解锁钥匙串，再重试。",
            _ => "确认系统密码管理器可用并允许 Workspace 访问，再重试。",
        }
    }
}

enum UnlockPrompt {
    Allow,
    Disallow,
}

pub(crate) enum DatabaseKeyMode {
    ExistingOnly,
    CreateIfMissing,
}

async fn vault<T: Send + 'static>(
    service: &'static str,
    username: String,
    prompt: UnlockPrompt,
    operation: impl FnOnce(keyring::Entry) -> keyring::Result<T> + Send + 'static,
) -> Result<T, VaultError> {
    RUNTIME
        .as_ref()
        .map_err(|_| VaultError::Worker)?
        .spawn_blocking(move || {
            #[cfg(target_os = "linux")]
            vault_unlocked(service, &username, prompt)?;
            #[cfg(not(target_os = "linux"))]
            let _ = prompt;
            let entry =
                keyring::Entry::new(service, &username).map_err(|_| VaultError::Unavailable)?;
            operation(entry).map_err(|error| match error {
                keyring::Error::NoStorageAccess(_) => VaultError::Access,
                _ => VaultError::Storage,
            })
        })
        .await
        .map_err(|_| VaultError::Worker)?
}

#[cfg(target_os = "linux")]
fn vault_unlocked(
    service_name: &str,
    username: &str,
    prompt: UnlockPrompt,
) -> Result<(), VaultError> {
    use secret_service::{EncryptionType, Error, blocking::SecretService};

    // Only an explicit save can show the system's password prompt.
    let allow_prompt = matches!(prompt, UnlockPrompt::Allow);
    let check = || {
        let service = SecretService::connect(EncryptionType::Plain)?;
        let collection = service.get_default_collection()?;
        if allow_prompt && collection.is_locked()? {
            collection.unlock()?;
        }
        collection.ensure_unlocked()?;
        let attributes = [("service", service_name), ("username", username)];
        let items = service.search_items(attributes.into())?;
        if items.locked.is_empty() {
            return Ok(());
        }
        if allow_prompt {
            service.unlock_all(&items.locked.iter().collect::<Vec<_>>())?;
            if service.search_items(attributes.into())?.locked.is_empty() {
                return Ok(());
            }
        }
        Err(Error::Locked)
    };
    check().map_err(|error| match error {
        Error::Locked => VaultError::Locked,
        Error::Prompt => VaultError::UnlockCancelled,
        _ => VaultError::Unavailable,
    })
}

#[derive(Clone)]
pub struct Api {
    origin: Url,
    client: Client,
}

#[derive(Clone, Deserialize)]
pub struct Flow {
    flow_id: String,
    pub login_url: String,
    pub expires_in: u64,
    pub interval: u64,
    pub login_tunnel: Option<workspace_protocol::login::Offer>,
}

#[derive(Deserialize)]
pub struct Session {
    pub token: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize, serde::Serialize)]
pub(crate) struct Profile {
    pub id: i64,
    pub login: String,
}

#[derive(Deserialize)]
struct AccountResponse {
    #[serde(flatten)]
    profile: Profile,
    tunnel: Option<serde_json::Value>,
}

impl Api {
    pub fn new(origin: &str) -> Result<Self, Error> {
        let origin = Url::parse(origin).map_err(|_| Error::Configuration)?;
        let loopback = matches!(origin.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if origin.host().is_none()
            || origin.path() != "/"
            || origin.query().is_some()
            || origin.fragment().is_some()
            || !origin.username().is_empty()
            || origin.password().is_some()
            || !(origin.scheme() == "https" || (origin.scheme() == "http" && loopback))
        {
            return Err(Error::Configuration);
        }
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| Error::Unavailable)?;
        Ok(Self { origin, client })
    }

    fn url(&self, path: &str) -> Result<Url, Error> {
        if !path.starts_with('/') || path.starts_with("//") {
            return Err(Error::Configuration);
        }
        let url = self.origin.join(path).map_err(|_| Error::Configuration)?;
        // HTTP(S) URL parsing also treats backslashes as path separators.
        if url.origin() != self.origin.origin()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return Err(Error::Configuration);
        }
        Ok(url)
    }

    pub(crate) fn model_request(&self, path: &str, token: &str) -> Result<RequestBuilder, Error> {
        Ok(self
            .client
            .post(self.url(path)?)
            .bearer_auth(token)
            .timeout(Duration::from_secs(300)))
    }

    fn supports_login_tunnel(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            crate::login_tunnel::supported()
                && workspace_protocol::login::https_host(&self.origin).is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    pub async fn start(&self) -> Result<(Flow, String), Error> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
        let verifier = URL_SAFE_NO_PAD.encode(bytes);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let supports_tunnel = self.supports_login_tunnel();
        let request = if supports_tunnel {
            json!({"code_challenge": challenge, "login_transport": workspace_protocol::login::CAPABILITY})
        } else {
            json!({"code_challenge": challenge})
        };
        let flow: Flow = decode(
            response(
                self.client.post(self.url("/v1/auth/flows")?).json(&request),
                StatusCode::CREATED,
            )
            .await?,
        )
        .await?;
        if !valid_token(&flow.flow_id)
            || !(1..=300).contains(&flow.expires_in)
            || !(1..=10).contains(&flow.interval)
        {
            return Err(Error::InvalidResponse);
        }
        let mut expected = self.url(START)?;
        expected
            .query_pairs_mut()
            .append_pair("flow_id", &flow.flow_id);
        if flow.login_url != expected.as_str() {
            return Err(Error::InvalidResponse);
        }
        if flow.login_tunnel.as_ref().is_some_and(|offer| {
            !supports_tunnel
                || !offer.ingress.valid()
                || !valid_token(&offer.carrier_ticket)
                || !valid_token(&offer.exit_ticket)
                || offer.carrier_ticket == offer.exit_ticket
        }) {
            return Err(Error::InvalidResponse);
        }
        Ok((flow, verifier))
    }

    pub(crate) async fn wait_for_session(
        &self,
        flow: &Flow,
        verifier: &str,
        deadline: Instant,
    ) -> Result<Session, Error> {
        tokio::time::timeout_at(deadline.into(), async {
            loop {
                match self.poll(flow, verifier).await {
                    Ok(Some(session)) => return Ok(session),
                    Ok(None) | Err(Error::Unavailable) => {
                        tokio::time::sleep(Duration::from_secs(flow.interval)).await;
                    }
                    Err(error) => return Err(error),
                }
            }
        })
        .await
        .unwrap_or(Err(Error::Expired))
    }

    async fn poll(&self, flow: &Flow, verifier: &str) -> Result<Option<Session>, Error> {
        let response = self
            .client
            .post(self.url(&format!("/v1/auth/flows/{}/exchange", flow.flow_id))?)
            .json(&json!({"verifier": verifier}))
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        if response.status() == StatusCode::ACCEPTED {
            return Ok(None);
        }
        let session: Session = decode(expect_status(response, StatusCode::OK)?).await?;
        if !valid_token(&session.token) {
            return Err(Error::InvalidResponse);
        }
        Ok(Some(session))
    }

    pub(crate) async fn verify_user(
        &self,
        token: &str,
    ) -> Result<(Profile, Option<workspace_protocol::TunnelConfig>), Error> {
        match self.user(token).await {
            Err(Error::Unavailable) => {
                tokio::time::sleep(Duration::from_secs(2)).await;
                self.user(token).await
            }
            result => result,
        }
    }

    async fn user(
        &self,
        token: &str,
    ) -> Result<(Profile, Option<workspace_protocol::TunnelConfig>), Error> {
        let AccountResponse { profile, tunnel } = decode(
            response(
                self.client.get(self.url("/v1/me")?).bearer_auth(token),
                StatusCode::OK,
            )
            .await?,
        )
        .await?;
        if profile.id < 1
            || profile.login.is_empty()
            || profile.login.len() > 39
            || !profile
                .login
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(Error::InvalidResponse);
        }
        // An unsupported gateway must not break sign-in or note sync.
        let tunnel = tunnel.and_then(|value| serde_json::from_value(value).ok());
        Ok((profile, tunnel))
    }

    pub(crate) async fn cloud_profile(
        &self,
        token: &str,
    ) -> Result<workspace_protocol::CloudProfile, Error> {
        let reply = self
            .client
            .get(self.url("/v1/tunnel/config")?)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        if reply.status() == StatusCode::NOT_FOUND {
            return Err(Error::TunnelUnavailable);
        }
        decode(expect_status(reply, StatusCode::OK)?).await
    }

    pub async fn notes(
        &self,
        token: &str,
        page: u32,
        search: &str,
    ) -> Result<workspace_protocol::NotePage, Error> {
        let mut url = self.url("/v1/notes")?;
        url.query_pairs_mut().append_pair("page", &page.to_string());
        if !search.is_empty() {
            url.query_pairs_mut().append_pair("q", search);
        }
        let page: workspace_protocol::NotePage = decode_limited(
            response(self.client.get(url).bearer_auth(token), StatusCode::OK).await?,
            32 * 1024,
        )
        .await?;
        if page.notes.len() > workspace_protocol::NOTE_PAGE_SIZE as usize
            || page.notes.iter().any(|note| !valid_token(&note.id))
        {
            return Err(Error::InvalidResponse);
        }
        Ok(page)
    }

    pub async fn note(&self, token: &str, id: &str) -> Result<workspace_protocol::Note, Error> {
        let note: workspace_protocol::Note = decode_limited(
            response(
                self.client
                    .get(self.url(&format!("/v1/notes/{id}"))?)
                    .bearer_auth(token),
                StatusCode::OK,
            )
            .await?,
            workspace_protocol::NOTE_JSON_LIMIT,
        )
        .await?;
        if note.revision <= 0 || !note.text.valid() {
            return Err(Error::InvalidResponse);
        }
        Ok(note)
    }

    pub async fn save_note(
        &self,
        token: &str,
        id: &str,
        revision: i64,
        text: &workspace_protocol::NoteText,
    ) -> Result<i64, Error> {
        #[derive(Serialize)]
        struct NoteWrite<'a> {
            revision: i64,
            #[serde(flatten)]
            text: &'a workspace_protocol::NoteText,
        }

        let reply = self
            .client
            .put(self.url(&format!("/v1/notes/{id}"))?)
            .bearer_auth(token)
            .json(&NoteWrite { revision, text })
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        if reply.status() == StatusCode::CONFLICT {
            return Err(Error::NoteConflict);
        }
        let next_revision: i64 = decode(expect_status(reply, StatusCode::OK)?).await?;
        if revision.checked_add(1) != Some(next_revision) {
            return Err(Error::InvalidResponse);
        }
        Ok(next_revision)
    }

    pub async fn delete_note(&self, token: &str, id: &str, revision: i64) -> Result<(), Error> {
        let reply = self
            .client
            .delete(self.url(&format!("/v1/notes/{id}?revision={revision}"))?)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        if reply.status() == StatusCode::CONFLICT {
            return Err(Error::NoteConflict);
        }
        expect_status(reply, StatusCode::NO_CONTENT)?;
        Ok(())
    }

    pub async fn revoke(&self, token: &str) -> Result<(), Error> {
        response(
            self.client
                .post(self.url("/v1/auth/logout")?)
                .bearer_auth(token),
            StatusCode::NO_CONTENT,
        )
        .await?;
        Ok(())
    }

    pub(crate) fn notes_scope(&self, user: i64) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(format!("{}#{user}", self.origin)))
    }

    pub(crate) async fn store_key(scope: String, mode: DatabaseKeyMode) -> Result<[u8; 32], Error> {
        vault(
            NOTES_VAULT,
            scope,
            UnlockPrompt::Disallow,
            move |entry| match entry.get_secret() {
                Ok(bytes) => Ok(bytes.try_into().ok()),
                Err(keyring::Error::NoEntry)
                    if matches!(mode, DatabaseKeyMode::CreateIfMissing) =>
                {
                    let mut key = [0; 32];
                    if getrandom::fill(&mut key).is_err() {
                        return Ok(None);
                    }
                    entry.set_secret(&key)?;
                    Ok(Some(key))
                }
                Err(error) => Err(error),
            },
        )
        .await
        .ok()
        .flatten()
        .ok_or(Error::LocalNotes)
    }

    pub(crate) async fn remember(&self, token: &str, profile: &Profile) -> Result<(), Error> {
        let data = serde_json::to_string(&(token_fingerprint(token), profile))
            .map_err(|_| Error::LocalNotes)?;
        crate::local_db::open()
            .await?
            .save("auth", self.origin.as_str(), Some(data))
            .await
            .map_err(|_| Error::LocalNotes)
    }

    pub(crate) async fn remembered(&self, token: &str) -> Result<Option<Profile>, Error> {
        let Some(data) = crate::local_db::open()
            .await?
            .state("auth", self.origin.as_str())
            .await
            .map_err(|_| Error::LocalNotes)?
        else {
            return Ok(None);
        };
        let (fingerprint, profile): (String, Profile) =
            serde_json::from_str(&data).map_err(|_| Error::LocalNotes)?;
        Ok((fingerprint == token_fingerprint(token)).then_some(profile))
    }

    pub(crate) async fn forget_profile(&self) {
        if let Ok(db) = crate::local_db::open().await
            && db.save("auth", self.origin.as_str(), None).await.is_err()
        {
            log::warn!("Could not clear the local Workspace profile");
        }
    }

    pub(crate) async fn restore(&self) -> Result<Option<String>, VaultError> {
        vault(
            VAULT,
            self.origin.to_string(),
            UnlockPrompt::Disallow,
            |entry| match entry.get_password() {
                Ok(token) => Ok(valid_token(&token).then_some(token)),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(error) => Err(error),
            },
        )
        .await
    }

    pub(crate) async fn save(&self, token: String) -> Result<(), VaultError> {
        vault(
            VAULT,
            self.origin.to_string(),
            UnlockPrompt::Allow,
            move |entry| entry.set_password(&token),
        )
        .await
    }

    pub(crate) async fn forget(&self) -> Result<(), VaultError> {
        vault(
            VAULT,
            self.origin.to_string(),
            UnlockPrompt::Disallow,
            |entry| match entry.delete_credential() {
                Err(keyring::Error::NoEntry) => Ok(()),
                result => result,
            },
        )
        .await
    }
}

async fn response(
    request: RequestBuilder,
    expected: StatusCode,
) -> Result<reqwest::Response, Error> {
    expect_status(
        request.send().await.map_err(|_| Error::Unavailable)?,
        expected,
    )
}

fn expect_status(
    response: reqwest::Response,
    expected: StatusCode,
) -> Result<reqwest::Response, Error> {
    match response.status() {
        status if status == expected => Ok(response),
        StatusCode::UNAUTHORIZED => Err(Error::Unauthorized),
        StatusCode::GONE | StatusCode::CONFLICT => Err(Error::Expired),
        StatusCode::FORBIDDEN => Err(Error::Denied),
        status if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => {
            Err(Error::Unavailable)
        }
        _ => Err(Error::InvalidResponse),
    }
}

async fn decode<T: DeserializeOwned>(response: reqwest::Response) -> Result<T, Error> {
    decode_limited(response, 8192).await
}

async fn decode_limited<T: DeserializeOwned>(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<T, Error> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unavailable)? {
        if body.len() + chunk.len() > limit {
            return Err(Error::InvalidResponse);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| Error::InvalidResponse)
}

fn token_fingerprint(token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(token))
}

pub(crate) fn valid_token(token: &str) -> bool {
    token.len() == 43
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[cfg(test)]
mod tests;
