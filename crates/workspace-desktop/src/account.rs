use std::time::{Duration, Instant};

use nsh_core::prelude::*;
use workspace_protocol::TunnelConfig;

use crate::{
    config,
    session::{Api, Error, Profile, VaultError, network},
    tunnel::{self, TunnelStatus},
    ui,
};

#[derive(Clone, PartialEq)]
enum Status {
    Busy(&'static str),
    Waiting,
    SignedOut(&'static str),
    Failed(&'static str),
    SignedIn(Profile, bool),
    Unverified(Option<Profile>),
    RetryLogout,
}

impl Status {
    fn text(&self) -> String {
        match self {
            Self::Busy(message) | Self::SignedOut(message) | Self::Failed(message) => {
                (*message).into()
            }
            Self::Waiting => "请在系统浏览器完成 GitHub 授权。".into(),
            Self::SignedIn(profile, true) => format!("GitHub · @{}", profile.login),
            Self::SignedIn(profile, false) => format!("GitHub · @{} · 仅本次运行", profile.login),
            Self::Unverified(_) => "暂时无法刷新登录状态，将自动重试。".into(),
            Self::RetryLogout => "服务器未撤销会话，系统凭据也未删除。请重试。".into(),
        }
    }

    fn has_session(&self) -> bool {
        matches!(
            self,
            Self::SignedIn(..) | Self::Unverified(_) | Self::RetryLogout
        )
    }

    fn feedback(&self, vault_error: Option<VaultError>) -> ui::Feedback {
        let (message, error) = match self {
            Self::Busy(message) | Self::SignedOut(message) => (*message, ""),
            Self::Waiting => ("请在系统浏览器完成 GitHub 授权。", ""),
            Self::SignedIn(_, true) => ("", ""),
            Self::SignedIn(_, false) => ("仅本次运行", "系统凭据未能保存。"),
            Self::Failed(error) => ("", *error),
            Self::Unverified(_) => ("", "暂时无法连接登录服务，将自动重试。"),
            Self::RetryLogout => ("", "服务器未撤销会话，系统凭据也未删除。请重试。"),
        };
        let error = if let Some(cause) = vault_error {
            let summary = if error.is_empty() {
                "系统凭据未能读取"
            } else {
                error
            };
            let suggestion = if matches!(self, Self::SignedIn(_, false)) {
                match cause {
                    #[cfg(target_os = "linux")]
                    VaultError::Locked | VaultError::UnlockCancelled => {
                        "在账户菜单选择「重试保存登录」，并在系统窗口中解锁钥匙串。"
                    }
                    _ => "确认系统密码管理器可用，再在账户菜单选择「重试保存登录」。",
                }
            } else if matches!(self, Self::SignedOut(_)) {
                "确认系统密码管理器可用并解锁钥匙串，再重新打开 Workspace。"
            } else {
                cause.suggestion()
            };
            Some(ui::Diagnostic::new(summary, cause.detail(), suggestion))
        } else if error.is_empty() {
            None
        } else if matches!(self, Self::Unverified(_)) {
            Some(ui::Diagnostic::new(
                "登录状态待确认",
                error,
                "不需要重新授权。应用会自动检查登录状态。",
            ))
        } else {
            Some(ui::Diagnostic::new(
                "账户操作未完成",
                error,
                "检查登录服务是否可用，再重试相应操作。",
            ))
        };
        ui::Feedback {
            message: message.into(),
            error,
        }
    }

    fn action(&self) -> &'static str {
        match self {
            Self::Busy(_) | Self::SignedOut(_) | Self::Failed(_) => "使用 GitHub 登录",
            Self::Waiting => "取消登录",
            Self::SignedIn(..) | Self::Unverified(_) => "退出登录",
            Self::RetryLogout => "重试退出",
        }
    }
}

#[derive(Clone)]
struct Credential {
    token: String,
    saved: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Account {
    api: Stored<Result<Api, Error>>,
    status: Signal<Status>,
    vault_error: Signal<Option<VaultError>>,
    saving: Signal<bool>,
    credential: Stored<Option<Credential>>,
    login_task: Stored<Option<Spawned<()>>>,
    tunnel_task: Stored<Option<Spawned<()>>>,
}

pub(crate) fn account_control() -> (impl IntoElement, impl Fn() -> ui::Feedback + Copy, Account) {
    let api = config::public_origin().and_then(|origin| Api::new(&origin));
    let status = signal(match &api {
        Ok(_) => Status::Busy("正在恢复登录…"),
        Err(error) => Status::Failed(error.message()),
    });
    let account = Account {
        api: stored(api),
        status,
        vault_error: signal(None),
        saving: signal(false),
        credential: stored(None),
        login_task: stored(None),
        tunnel_task: stored(None),
    };
    if let Ok(api) = account.api.get() {
        let restore_api = api.clone();
        spawn(async move {
            match restore_api.restore().await {
                Ok(Some(token)) => {
                    let credential = Credential {
                        token: token.clone(),
                        saved: true,
                    };
                    account.credential.replace(Some(credential.clone()));
                    account.verify(restore_api.clone(), credential).await;
                    if matches!(status.get_untracked(), Status::Unverified(None)) {
                        let lookup = token.clone();
                        let profile = network(async move { restore_api.remembered(&lookup).await })
                            .await
                            .ok()
                            .flatten();
                        if matches!(status.get_untracked(), Status::Unverified(None))
                            && account.credential.with(|credential| {
                                credential
                                    .as_ref()
                                    .is_some_and(|entry| entry.token == token)
                            })
                        {
                            status.set(Status::Unverified(profile));
                        }
                    }
                }
                result => {
                    account.vault_error.set(result.err());
                    status.set(Status::SignedOut("未登录"));
                }
            }
        });
        let verifying = stored(false);
        set_interval(Duration::from_secs(60), move || {
            if verifying.get()
                || !matches!(
                    status.get_untracked(),
                    Status::SignedIn(..) | Status::Unverified(_)
                )
            {
                return;
            }
            if let Some(credential) = account.credential.get() {
                verifying.replace(true);
                let api = api.clone();
                spawn(async move {
                    account.verify(api, credential).await;
                    verifying.replace(false);
                });
            }
        });
    }

    cleanup(|| {
        tunnel::install(None);
        tunnel::set_status(TunnelStatus::SignedOut);
    });
    effect(move || announce_for_accessibility(status.get().text()));

    let control = view()
        .flex_shrink_0()
        .child(
            ui::action_button(
                "account-action",
                move || status.get().action(),
                false,
                move || {
                    matches!(status.get(), Status::Busy(_)) || account.api.with(|api| api.is_err())
                },
                move || account.press(),
            )
            .style_when(
                move || status.with(Status::has_session),
                |s| s.hidden().pointer_events(PointerEvents::None),
            ),
        )
        .child(when(
            move || status.with(Status::has_session),
            move || {
                ui::account_menu(
                    move || match status.get() {
                        Status::SignedIn(profile, _) | Status::Unverified(Some(profile)) => {
                            format!("GitHub · @{}", profile.login)
                        }
                        _ => "GitHub 账户".into(),
                    },
                    move || status.get().action(),
                    move || account.press(),
                    move || matches!(status.get(), Status::SignedIn(_, false)),
                    move || account.saving.get(),
                    move || account.retry_save(),
                )
            },
        ));
    (
        control,
        move || {
            if account.saving.get() {
                ui::Feedback {
                    message: "正在保存登录。如系统要求，请解锁钥匙串。".into(),
                    error: None,
                }
            } else {
                status.with(|status| status.feedback(account.vault_error.get()))
            }
        },
        account,
    )
}

impl Account {
    pub fn notes_user(self) -> Option<i64> {
        self.status.with(|status| match status {
            Status::SignedIn(profile, _) => Some(profile.id),
            _ => None,
        })
    }

    pub fn local_user(self) -> Option<i64> {
        self.status.with(|status| match status {
            Status::SignedIn(profile, _) | Status::Unverified(Some(profile)) => Some(profile.id),
            _ => None,
        })
    }

    pub fn conversation_scope(self) -> Option<String> {
        Some(self.api.get().ok()?.notes_scope(self.local_user()?))
    }

    pub fn local_api(self, user: i64) -> Option<Api> {
        (self.local_user() == Some(user))
            .then(|| self.api.get().ok())
            .flatten()
    }

    pub fn assistant_session(self) -> Option<(Api, String)> {
        self.local_user()?;
        Some((self.api.get().ok()?, self.credential.get()?.token))
    }

    pub fn notes_session(self) -> Option<(i64, Api, String)> {
        Some((
            self.notes_user()?,
            self.api.get().ok()?,
            self.credential.get()?.token,
        ))
    }

    fn press(self) {
        if self.saving.get_untracked() {
            return;
        }
        let Ok(api) = self.api.get() else { return };
        match self.status.get_untracked() {
            Status::Waiting => {
                if let Some(task) = self.login_task.replace(None) {
                    task.cancel();
                }
                self.status.set(Status::SignedOut("已取消登录。"));
            }
            Status::SignedOut(_) | Status::Failed(_) => {
                self.vault_error.set(None);
                self.status.set(Status::Waiting);
                let task = spawn(async move {
                    if let Err(error) = self.login(api).await {
                        self.status.set(Status::Failed(error.message()));
                    }
                });
                self.login_task.replace(Some(task));
            }
            Status::SignedIn(..) | Status::Unverified(_) | Status::RetryLogout => {
                if let Some(credential) = self.credential.replace(None) {
                    self.close_tunnel();
                    self.status.set(Status::Busy("正在退出登录…"));
                    spawn(self.logout(api, credential));
                }
            }
            Status::Busy(_) => {}
        }
    }

    async fn login(self, api: Api) -> Result<(), Error> {
        let worker = api.clone();
        let (flow, verifier) = network(async move { worker.start().await }).await?;
        let deadline = Instant::now() + Duration::from_secs(flow.expires_in);
        if !open_url(flow.login_url.as_str()).await {
            return Err(Error::Browser);
        }
        let worker = api.clone();
        let session =
            network(async move { worker.wait_for_session(&flow, &verifier, deadline).await })
                .await?;
        let token = session.token;
        self.status.set(Status::Busy("正在确认 GitHub 账号…"));
        let worker = api.clone();
        let candidate = token.clone();
        let (profile, transport) =
            network(async move { worker.verify_user(&candidate).await }).await?;
        self.status
            .set(Status::Busy("正在保存登录。如系统要求，请解锁钥匙串。"));
        let save_result = api.save(token.clone()).await;
        let saved = save_result.is_ok();
        self.vault_error.set(save_result.err());
        self.open_tunnel(api.clone(), profile.clone(), token.clone(), transport);
        self.credential.replace(Some(Credential { token, saved }));
        self.status.set(Status::SignedIn(profile, saved));
        Ok(())
    }

    fn retry_save(self) {
        if self.saving.get_untracked() {
            return;
        }
        let (Ok(api), Some(mut credential), Status::SignedIn(login, false)) = (
            self.api.get(),
            self.credential.get(),
            self.status.get_untracked(),
        ) else {
            return;
        };
        self.saving.set(true);
        spawn(async move {
            let result = api.save(credential.token.clone()).await;
            credential.saved = result.is_ok();
            let saved = credential.saved;
            self.credential.replace(Some(credential));
            self.vault_error.set(result.err());
            self.status.set(Status::SignedIn(login, saved));
            self.saving.set(false);
        });
    }

    async fn verify(self, api: Api, credential: Credential) {
        let worker = api.clone();
        let token = credential.token.clone();
        let result = network(async move { worker.verify_user(&token).await }).await;
        let Some(credential) = self
            .credential
            .get()
            .filter(|current| current.token == credential.token)
        else {
            return;
        };
        if self.saving.get_untracked() || matches!(self.status.get_untracked(), Status::RetryLogout)
        {
            return;
        }
        match result {
            Ok((profile, transport)) => {
                self.open_tunnel(api, profile.clone(), credential.token, transport);
                self.status.set(Status::SignedIn(profile, credential.saved));
            }
            Err(Error::Unauthorized) => {
                self.credential.replace(None);
                self.close_tunnel();
                self.status.set(Status::Busy("正在清理过期会话…"));
                let worker = api.clone();
                let _ = network(async move {
                    worker.forget_profile().await;
                    Ok(())
                })
                .await;
                let result = if credential.saved {
                    api.forget().await
                } else {
                    Ok(())
                };
                self.vault_error.set(result.err());
                self.status.set(Status::Failed(if result.is_ok() {
                    Error::Expired.message()
                } else {
                    "登录已过期。系统凭据未能删除。"
                }));
            }
            Err(error) => {
                // The QUIC server checks expiry and revocation without the HTTPS API.
                if error != Error::Unavailable {
                    self.close_tunnel();
                }
                let profile = match self.status.get_untracked() {
                    Status::SignedIn(profile, _) => Some(profile),
                    Status::Unverified(profile) => profile,
                    _ => None,
                };
                self.status.set(Status::Unverified(profile));
            }
        }
    }

    fn open_tunnel(
        self,
        api: Api,
        profile: Profile,
        token: String,
        transport: Option<TunnelConfig>,
    ) {
        if tunnel::connected() || self.tunnel_task.with(|task| task.is_some()) {
            return;
        }
        tunnel::set_status(TunnelStatus::Connecting);
        let task = spawn(async move {
            match network(async move {
                api.remember(&token, &profile).await?;
                let transport = transport.ok_or(Error::TunnelUnavailable)?;
                tunnel::connect(api.notes_scope(profile.id), token, transport).await
            })
            .await
            {
                Ok(connection) => {
                    tunnel::install(Some(connection));
                    tunnel::set_status(TunnelStatus::Connected);
                }
                Err(error) => tunnel::set_status(TunnelStatus::Failed(match error {
                    Error::TunnelUnavailable
                    | Error::TunnelStorage
                    | Error::InvalidResponse
                    | Error::LocalNotes => error.message(),
                    Error::Unauthorized => "服务器拒绝了会话，请重新登录。",
                    _ => "无法连接服务器。",
                })),
            }
            self.tunnel_task.replace(None);
        });
        self.tunnel_task.replace(Some(task));
    }

    fn close_tunnel(self) {
        if let Some(task) = self.tunnel_task.replace(None) {
            task.cancel();
        }
        tunnel::install(None);
        tunnel::set_status(TunnelStatus::SignedOut);
    }

    async fn logout(self, api: Api, credential: Credential) {
        let worker = api.clone();
        let token = credential.token.clone();
        let revoked = network(async move { worker.revoke(&token).await })
            .await
            .is_ok();
        let result = if credential.saved {
            api.forget().await
        } else {
            Ok(())
        };
        let cleared = result.is_ok();
        self.vault_error.set(result.err());
        if !revoked && !cleared {
            self.credential.replace(Some(credential));
            self.status.set(Status::RetryLogout);
            return;
        }
        let _ = network(async move {
            api.forget_profile().await;
            Ok(())
        })
        .await;
        self.status.set(match (revoked, cleared) {
            (true, true) => Status::SignedOut("已退出登录。"),
            (true, false) => Status::Failed("已撤销会话。系统凭据未能删除。"),
            (false, _) => Status::Failed("已在本机退出。服务器尚未撤销会话。"),
        });
    }
}
