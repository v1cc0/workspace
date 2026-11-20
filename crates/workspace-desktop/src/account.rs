use std::time::{Duration, Instant};

use nsh_core::prelude::*;

#[cfg(target_os = "linux")]
use crate::browser;
use crate::{
    config,
    session::{Api, Error, network},
    ui,
};

#[derive(Clone, PartialEq)]
enum Status {
    Busy(&'static str),
    Waiting,
    SignedOut(&'static str),
    SignedIn(String, bool),
    Unverified,
    RetryLogout,
}

impl Status {
    fn text(&self) -> String {
        match self {
            Self::Busy(message) | Self::SignedOut(message) => (*message).into(),
            Self::Waiting => "请在系统浏览器完成 GitHub 授权。".into(),
            Self::SignedIn(login, true) => format!("GitHub · @{login}"),
            Self::SignedIn(login, false) => format!("GitHub · @{login} · 仅本次运行"),
            Self::Unverified => "暂时无法验证会话。服务恢复后会自动重试。".into(),
            Self::RetryLogout => "服务器未撤销会话，系统凭据也未删除。请重试。".into(),
        }
    }

    fn action(&self) -> &'static str {
        match self {
            Self::Busy(_) | Self::SignedOut(_) => "使用 GitHub 登录",
            Self::Waiting => "取消登录",
            Self::SignedIn(..) | Self::Unverified => "退出登录",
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
struct Account {
    api: Stored<Result<Api, Error>>,
    status: Signal<Status>,
    credential: Stored<Option<Credential>>,
    login_task: Stored<Option<Spawned<()>>>,
    #[cfg(target_os = "linux")]
    tunnel_task: Stored<Option<Spawned<()>>>,
}

#[component]
pub fn AccountControl() -> impl IntoElement {
    let api = config::public_origin().and_then(|origin| Api::new(&origin));
    let status = signal(match &api {
        Ok(_) => Status::Busy("正在恢复登录…"),
        Err(error) => Status::SignedOut(error.message()),
    });
    let account = Account {
        api: stored(api),
        status,
        credential: stored(None),
        login_task: stored(None),
        #[cfg(target_os = "linux")]
        tunnel_task: stored(None),
    };
    if let Ok(api) = account.api.get() {
        let restore_api = api.clone();
        spawn(async move {
            if let Some(token) = restore_api.restore().await {
                let credential = Credential { token, saved: true };
                account.credential.replace(Some(credential.clone()));
                account.verify(restore_api, credential).await;
            } else {
                status.set(Status::SignedOut("未登录"));
            }
        });
        let verifying = stored(false);
        set_interval(Duration::from_secs(60), move || {
            if verifying.get()
                || !matches!(
                    status.get_untracked(),
                    Status::SignedIn(..) | Status::Unverified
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

    #[cfg(target_os = "linux")]
    cleanup(|| browser::install(None));
    effect(move || announce_for_accessibility(status.get().text()));

    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(ui::Zoom::current().size(12.0))
        .child(ui::status_text("account-status", move || {
            status.get().text()
        }))
        .child(ui::action_button(
            "account-action",
            move || status.get().action(),
            false,
            move || matches!(status.get(), Status::Busy(_)) || account.api.with(|api| api.is_err()),
            move || account.press(),
        ))
}

impl Account {
    fn press(self) {
        let Ok(api) = self.api.get() else { return };
        match self.status.get_untracked() {
            Status::Waiting => {
                if let Some(task) = self.login_task.replace(None) {
                    task.cancel();
                }
                self.status.set(Status::SignedOut("已取消登录。"));
            }
            Status::SignedOut(_) => {
                self.status.set(Status::Waiting);
                let task = spawn(async move {
                    if let Err(error) = self.login(api).await {
                        self.status.set(Status::SignedOut(error.message()));
                    }
                });
                self.login_task.replace(Some(task));
            }
            Status::SignedIn(..) | Status::Unverified | Status::RetryLogout => {
                if let Some(credential) = self.credential.replace(None) {
                    #[cfg(target_os = "linux")]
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
        let interval = Duration::from_secs(flow.interval);
        let token = loop {
            if Instant::now() >= deadline {
                return Err(Error::Expired);
            }
            let (worker, flow, verifier) = (api.clone(), flow.clone(), verifier.clone());
            if let Some(session) =
                network(async move { worker.poll(&flow, &verifier).await }).await?
            {
                break session.token;
            }
            timer(interval).await;
        };
        self.status.set(Status::Busy("正在确认 GitHub 账号…"));
        let worker = api.clone();
        let candidate = token.clone();
        let login = network(async move { worker.user(&candidate).await }).await?;
        let saved = api.save(token.clone()).await;
        #[cfg(target_os = "linux")]
        self.open_tunnel(api, token.clone());
        self.credential.replace(Some(Credential { token, saved }));
        self.status.set(Status::SignedIn(login, saved));
        Ok(())
    }

    async fn verify(self, api: Api, credential: Credential) {
        let worker = api.clone();
        let token = credential.token.clone();
        let result = network(async move { worker.user(&token).await }).await;
        if !self.credential.with(|current| {
            current
                .as_ref()
                .is_some_and(|current| current.token == credential.token)
        }) || matches!(self.status.get_untracked(), Status::RetryLogout)
        {
            return;
        }
        match result {
            Ok(login) => {
                self.status.set(Status::SignedIn(login, credential.saved));
                #[cfg(target_os = "linux")]
                self.open_tunnel(api, credential.token);
            }
            Err(Error::Unauthorized) => {
                self.credential.replace(None);
                #[cfg(target_os = "linux")]
                self.close_tunnel();
                self.status.set(Status::Busy("正在清理过期会话…"));
                let cleared = !credential.saved || api.forget().await;
                self.status.set(Status::SignedOut(if cleared {
                    Error::Expired.message()
                } else {
                    "登录已过期。系统凭据未能删除。"
                }));
            }
            Err(_) => {
                #[cfg(target_os = "linux")]
                self.close_tunnel();
                self.status.set(Status::Unverified);
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn open_tunnel(self, api: Api, token: String) {
        if !browser::initialized()
            || browser::connected()
            || self.tunnel_task.with(|task| task.is_some())
        {
            return;
        }
        browser::set_status("正在连接 QUIC…");
        let task = spawn(async move {
            match network(async move { browser::connect(api, token).await }).await {
                Ok(connection) => {
                    browser::install(Some(connection));
                    browser::set_status("QUIC 已连接");
                }
                Err(Error::TunnelUnavailable) => browser::set_status("服务器尚未启用远程浏览。"),
                Err(Error::Unauthorized) => browser::set_status("服务器拒绝了会话，请重新登录。"),
                Err(_) => browser::set_status("无法连接 QUIC。请检查服务器和证书。"),
            }
            self.tunnel_task.replace(None);
        });
        self.tunnel_task.replace(Some(task));
    }

    #[cfg(target_os = "linux")]
    fn close_tunnel(self) {
        if let Some(task) = self.tunnel_task.replace(None) {
            task.cancel();
        }
        browser::install(None);
        browser::set_status("请先确认 GitHub 登录。");
    }

    async fn logout(self, api: Api, credential: Credential) {
        let worker = api.clone();
        let token = credential.token.clone();
        let revoked = network(async move { worker.revoke(&token).await })
            .await
            .is_ok();
        let cleared = !credential.saved || api.forget().await;
        if !revoked && !cleared {
            self.credential.replace(Some(credential));
            self.status.set(Status::RetryLogout);
            return;
        }
        self.status.set(Status::SignedOut(match (revoked, cleared) {
            (true, true) => "已退出登录。",
            (true, false) => "已撤销会话。系统凭据未能删除。",
            (false, _) => "已在本机退出。服务器尚未撤销会话。",
        }));
    }
}
