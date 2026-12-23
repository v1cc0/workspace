use std::{
    borrow::Cow,
    time::{Duration, Instant},
};

use nsh_core::prelude::*;
use workspace_protocol::TunnelConfig;

use crate::{
    config,
    session::{Api, Error, Profile, VaultError, network},
    tunnel, ui,
};

#[derive(PartialEq)]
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
    owner: Owner,
}

pub(crate) fn account_control(
    zoom: ui::Zoom,
) -> (impl IntoElement, impl Fn() -> ui::Feedback + Copy, Account) {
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
        owner: Owner::current(),
    };
    if let Ok(api) = account.api.get() {
        let restore_api = api.clone();
        spawn(async move {
            match restore_api.restore().await {
                Ok(Some(token)) => {
                    account.credential.replace(Some(Credential {
                        token: token.clone(),
                        saved: true,
                    }));
                    account.verify(restore_api.clone(), &token).await;
                    if status.with_untracked(|status| matches!(status, Status::Unverified(None)))
                        && let Ok(Some((token, profile))) = network(async move {
                            let profile = restore_api.remembered(&token).await?;
                            Ok(profile.map(|profile| (token, profile)))
                        })
                        .await
                        && status
                            .with_untracked(|status| matches!(status, Status::Unverified(None)))
                        && account.credential.with(|credential| {
                            credential
                                .as_ref()
                                .is_some_and(|entry| entry.token == token)
                        })
                    {
                        status.set(Status::Unverified(Some(profile)));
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
                || !status.with_untracked(|status| {
                    matches!(status, Status::SignedIn(..) | Status::Unverified(_))
                })
            {
                return;
            }
            if let Some(token) = account.session_token() {
                verifying.replace(true);
                let api = api.clone();
                spawn(async move {
                    account.verify(api, &token).await;
                    verifying.replace(false);
                });
            }
        });
    }

    cleanup(|| tunnel::install(None));
    effect(move || announce_for_accessibility(status.with(Status::text)));

    let control = ui::account_menu(
        zoom,
        move || {
            status.with(|status| match status {
                Status::SignedIn(profile, _) | Status::Unverified(Some(profile)) => {
                    format!("GitHub · @{}", profile.login)
                }
                _ => "GitHub 账户".into(),
            })
        },
        move || status.with(Status::action),
        move || {
            status.with(|status| matches!(status, Status::Busy(_)))
                || account.api.with(|api| api.is_err())
                || account.saving.get()
        },
        move || account.press(),
        move || status.with(Status::has_session),
        move || status.with(|status| matches!(status, Status::SignedIn(_, false))),
        move || account.saving.get(),
        move || account.retry_save(),
    );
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
    #[cfg(test)]
    pub(crate) fn signed_out_for_test() -> Self {
        Self {
            api: stored(Err(Error::Unavailable)),
            status: signal(Status::SignedOut("未登录")),
            vault_error: signal(None),
            saving: signal(false),
            credential: stored(None),
            login_task: stored(None),
            tunnel_task: stored(None),
            owner: Owner::current(),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_user_for_test(self, id: i64) {
        self.status.set(Status::SignedIn(
            Profile {
                id,
                login: format!("fixture-{id}"),
            },
            false,
        ));
    }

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
        self.api
            .with(|api| Some(api.as_ref().ok()?.notes_scope(self.local_user()?)))
    }

    pub fn verified_conversation_scope(self) -> Option<String> {
        self.api
            .with(|api| Some(api.as_ref().ok()?.notes_scope(self.notes_user()?)))
    }

    pub fn local_api(self, user: i64) -> Option<Api> {
        (self.local_user() == Some(user))
            .then(|| self.api.get().ok())
            .flatten()
    }

    pub fn assistant_session(self) -> Option<(Api, String)> {
        self.local_user()?;
        Some((self.api.get().ok()?, self.session_token()?))
    }

    pub fn notes_session(self) -> Option<(i64, Api, String)> {
        Some((
            self.notes_user()?,
            self.api.get().ok()?,
            self.session_token()?,
        ))
    }

    pub fn has_session_token(self, token: &str) -> bool {
        self.credential.with(|credential| {
            credential
                .as_ref()
                .is_some_and(|entry| entry.token == token)
        })
    }

    fn session_token(self) -> Option<String> {
        self.credential
            .with(|credential| credential.as_ref().map(|entry| entry.token.clone()))
    }

    fn press(self) {
        if self.saving.get_untracked() {
            return;
        }
        let Ok(api) = self.api.get() else { return };
        self.status.with_untracked(|status| match status {
            Status::Waiting => {
                if let Some(task) = self.login_task.replace(None) {
                    task.cancel();
                }
                self.status.set(Status::SignedOut("已取消登录。"));
            }
            Status::SignedOut(_) | Status::Failed(_) => {
                self.vault_error.set(None);
                self.status.set(Status::Waiting);
                let task = self.owner.run(move || {
                    spawn(async move {
                        if let Err(error) = self.login(api).await {
                            self.status.set(Status::Failed(error.message()));
                        }
                    })
                });
                self.login_task.replace(Some(task));
            }
            Status::SignedIn(..) | Status::Unverified(_) | Status::RetryLogout => {
                if let Some(credential) = self.credential.replace(None) {
                    self.close_tunnel();
                    self.status.set(Status::Busy("正在退出登录…"));
                    // The account menu closes and disposes its owner when logout starts.
                    self.owner.run(move || spawn(self.logout(api, credential)));
                }
            }
            Status::Busy(_) => {}
        });
    }

    async fn login(self, api: Api) -> Result<(), Error> {
        let (api, (flow, verifier)) = network(async move {
            let flow = api.start().await?;
            Ok((api, flow))
        })
        .await?;
        let deadline = Instant::now() + Duration::from_secs(flow.expires_in);
        let (api, token) = if flow.login_tunnel.is_some() {
            #[cfg(target_os = "linux")]
            {
                network(async move {
                    let session =
                        crate::login_tunnel::login(&api, &flow, &verifier, deadline).await?;
                    Ok((api, session.token))
                })
                .await?
            }
            #[cfg(not(target_os = "linux"))]
            return Err(Error::InvalidResponse);
        } else {
            if !open_url(flow.login_url.as_str()).await {
                return Err(Error::Browser);
            }
            network(async move {
                let session = api.wait_for_session(&flow, &verifier, deadline).await?;
                Ok((api, session.token))
            })
            .await?
        };
        self.status.set(Status::Busy("正在确认 GitHub 账号…"));
        let (api, token, (profile, transport)) = network(async move {
            let verified = api.verify_user(&token).await?;
            Ok((api, token, verified))
        })
        .await?;
        self.status
            .set(Status::Busy("正在保存登录。如系统要求，请解锁钥匙串。"));
        let save_result = api.save(token.clone()).await;
        let saved = save_result.is_ok();
        self.vault_error.set(save_result.err());
        self.open_tunnel(api, &profile, Cow::Borrowed(&token), transport);
        self.credential.replace(Some(Credential { token, saved }));
        self.status.set(Status::SignedIn(profile, saved));
        Ok(())
    }

    fn retry_save(self) {
        if self.saving.get_untracked() {
            return;
        }
        let Some(login) = self.status.with_untracked(|status| match status {
            Status::SignedIn(login, false) => Some(login.clone()),
            _ => None,
        }) else {
            return;
        };
        let (Ok(api), Some(token)) = (self.api.get(), self.session_token()) else {
            return;
        };
        self.saving.set(true);
        self.owner.run(move || {
            spawn(async move {
                let result = api.save(token).await;
                let saved = result.is_ok();
                // The saving flag blocks logout and verification from changing the credential.
                self.credential.with(|credential| {
                    if let Some(credential) = credential {
                        credential.saved = saved;
                    }
                });
                self.vault_error.set(result.err());
                self.status.set(Status::SignedIn(login, saved));
                self.saving.set(false);
            });
        });
    }

    async fn verify(self, api: Api, token: &str) {
        let candidate = token.to_owned();
        let result = network(async move {
            let verified = api.verify_user(&candidate).await;
            Ok((api, candidate, verified))
        })
        .await;
        let Some(saved) = self.credential.with(|credential| {
            credential
                .as_ref()
                .filter(|entry| entry.token == token)
                .map(|entry| entry.saved)
        }) else {
            return;
        };
        if self.saving.get_untracked()
            || self
                .status
                .with_untracked(|status| matches!(status, Status::RetryLogout))
        {
            return;
        }
        match result {
            Ok((api, candidate, Ok((profile, transport)))) => {
                self.open_tunnel(api, &profile, Cow::Owned(candidate), transport);
                self.status.set(Status::SignedIn(profile, saved));
            }
            Ok((api, _, Err(Error::Unauthorized))) => {
                self.credential.replace(None);
                self.close_tunnel();
                self.status.set(Status::Busy("正在清理过期会话…"));
                let worker = api.clone();
                let _ = network(async move {
                    worker.forget_profile().await;
                    Ok(())
                })
                .await;
                let result = if saved { api.forget().await } else { Ok(()) };
                self.vault_error.set(result.err());
                self.status.set(Status::Failed(if result.is_ok() {
                    Error::Expired.message()
                } else {
                    "登录已过期。系统凭据未能删除。"
                }));
            }
            Ok((_, _, Err(error))) | Err(error) => {
                // The gateway checks expiry and revocation without the HTTPS API.
                if error != Error::Unavailable {
                    self.close_tunnel();
                }
                self.status.with_untracked(|status| match status {
                    Status::SignedIn(profile, _) => {
                        self.status.set(Status::Unverified(Some(profile.clone())));
                    }
                    Status::Unverified(_) => {}
                    _ => self.status.set(Status::Unverified(None)),
                });
            }
        }
    }

    fn open_tunnel(
        self,
        api: Api,
        profile: &Profile,
        token: Cow<'_, str>,
        transport: Option<TunnelConfig>,
    ) {
        if !tunnel::matches_session(&token, transport.as_ref()) {
            self.close_tunnel();
        }
        if self.tunnel_task.with(|task| task.is_some()) {
            return;
        }
        let profile = profile.clone();
        let token = token.into_owned();
        let task = spawn(async move {
            match network(async move {
                api.remember(&token, &profile).await?;
                let transport = transport.ok_or(Error::TunnelUnavailable)?;
                let carriers = api.cloud_profile(&token).await?;
                tunnel::connect(api.notes_scope(profile.id), token, transport, carriers).await
            })
            .await
            {
                Ok(Some(connection)) => tunnel::install(Some(connection)),
                Ok(None) | Err(Error::Unavailable) => {}
                Err(_) => tunnel::install(None),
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

#[cfg(test)]
#[component]
fn ConversationScopeFixture() -> impl IntoElement {
    let account = Account::signed_out_for_test();
    let api = Api::new("http://127.0.0.1:1").unwrap();
    assert!(account.api.replace(Ok(api.clone())).is_err());
    account.credential.replace(Some(Credential {
        token: "fixture".into(),
        saved: true,
    }));
    assert_eq!(account.verified_conversation_scope(), None);
    account.status.set(Status::Unverified(Some(Profile {
        id: 1,
        login: "cached".into(),
    })));
    assert_eq!(account.conversation_scope(), Some(api.notes_scope(1)));
    assert!(account.assistant_session().is_some());
    assert_eq!(account.verified_conversation_scope(), None);
    account.set_user_for_test(1);
    assert_eq!(
        account.verified_conversation_scope(),
        Some(api.notes_scope(1))
    );
    account.set_user_for_test(2);
    assert_eq!(
        account.verified_conversation_scope(),
        Some(api.notes_scope(2))
    );
    account.status.set(Status::SignedOut("signed out"));
    assert_eq!(account.verified_conversation_scope(), None);
    view()
}

#[test]
fn verified_conversation_scope_excludes_cached_users_and_tracks_identity_changes() {
    use nsh_core::{ApproxTextEngine, Core, element::Root};
    let mut core = Core::new(ApproxTextEngine, size(px(800.0), px(600.0)));
    core.mount_root(&Root::of::<ConversationScopeFixture>());
    core.commit();
}
