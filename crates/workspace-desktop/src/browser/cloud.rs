use super::isolation::{Child, Sandbox};
use crate::proxy::{TunnelState, USER, handle_proxy_conn};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{io, path::Path};

pub(super) struct Browser {
    child: Option<Child>,
    _sandbox: Sandbox,
    task: tokio::task::AbortHandle,
}

impl Browser {
    pub(super) fn start(
        executable: &Path,
        state: TunnelState,
        session: u64,
        input: io::PipeReader,
        output: io::PipeWriter,
    ) -> io::Result<(Self, String)> {
        let (sandbox, endpoint) = Sandbox::new()?;
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let password: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let auth = format!("Basic {}", STANDARD.encode(format!("{USER}:{password}")));
        let child = sandbox.launch(executable, input, output)?;
        let task = crate::session::start_proxy(async move {
            let listener = endpoint.bind()?;
            #[cfg(windows)]
            let mut listener = listener;
            let mut streams = tokio::task::JoinSet::new();
            loop {
                let (socket, _) = listener.accept().await?;
                let (current, connection) = state.browser_snapshot();
                if current != session {
                    return Ok(());
                }
                while streams.try_join_next().is_some() {}
                if streams.len() < 128 {
                    let auth = auth.clone();
                    streams
                        .spawn(async move { handle_proxy_conn(socket, connection, &auth).await });
                }
            }
        })?;
        Ok((
            Self {
                child: Some(child),
                _sandbox: sandbox,
                task,
            },
            password,
        ))
    }

    pub(super) fn stop(&mut self) {
        self.task.abort();
        self.child.take();
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.stop();
    }
}
