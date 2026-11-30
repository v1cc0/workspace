use std::{fs::File, io::ErrorKind, path::Path, time::Duration};

use eventsource_stream2::Eventsource;
use futures_util::StreamExt;
use reqwest::{Client, StatusCode, Url, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::mpsc;

pub(crate) const MODEL: &str = "gpt-6.2-sol";
pub(crate) const PROMPT_LIMIT: u32 = 12_000;

#[derive(Clone, Serialize)]
pub(crate) struct Message<'a> {
    pub role: &'static str,
    pub content: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Error {
    Configuration,
    Unauthorized,
    RateLimit,
    Network,
    InvalidResponse,
    Incomplete,
    Rejected,
}

impl Error {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Configuration => "请在项目的 .env.local 中配置 OpenAI 地址和密钥。",
            Self::Unauthorized => "密钥未获授权，请检查密钥和模型权限。",
            Self::RateLimit => "请求达到用量或频率限制，请稍后重试。",
            Self::Network => "无法连接 OpenAI，请检查网络后重试。",
            Self::InvalidResponse => "API 返回了无效数据，请确认地址支持 Responses API。",
            Self::Incomplete => "回复未完成，已保留收到的内容。",
            Self::Rejected => "API 未能完成请求，请检查模型权限或稍后重试。",
        }
    }
}

struct Credentials {
    url: Url,
    key: String,
}

impl Credentials {
    fn load(root: &Path) -> Result<Self, Error> {
        for dir in root.ancestors() {
            match File::open(dir.join(".env.local")) {
                Ok(file) => return Self::read(file),
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Err(Error::Configuration),
            }
        }
        Err(Error::Configuration)
    }

    fn read(file: impl std::io::Read) -> Result<Self, Error> {
        let mut url = None;
        let mut key = None;
        for pair in dotenvy::from_read_iter(file) {
            let (name, value) = pair.map_err(|_| Error::Configuration)?;
            match name.as_str() {
                "OPENAI_API_URL" => url = Some(value),
                "OPENAI_API_KEY" => key = Some(value),
                _ => {}
            }
        }
        Ok(Self {
            url: endpoint(&url.ok_or(Error::Configuration)?)?,
            key: key
                .filter(|key| !key.trim().is_empty())
                .ok_or(Error::Configuration)?,
        })
    }
}

fn endpoint(raw: &str) -> Result<Url, Error> {
    let mut url = Url::parse(raw.trim()).map_err(|_| Error::Configuration)?;
    let loopback = match url.host() {
        Some(url::Host::Ipv4(host)) => host.is_loopback(),
        Some(url::Host::Ipv6(host)) => host.is_loopback(),
        Some(url::Host::Domain(host)) => host == "localhost",
        None => false,
    };
    if !(url.scheme() == "https" || url.scheme() == "http" && loopback)
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::Configuration);
    }
    let path = url.path().trim_end_matches('/');
    if path.ends_with("/responses") {
        if path.len() != url.path().len() {
            url.path_segments_mut()
                .map_err(|_| Error::Configuration)?
                .pop_if_empty();
        }
    } else {
        let is_origin = path.is_empty();
        let mut segments = url.path_segments_mut().map_err(|_| Error::Configuration)?;
        segments.pop_if_empty();
        if is_origin {
            segments.push("v1");
        }
        segments.push("responses");
    }
    Ok(url)
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Event {
    #[serde(
        rename = "response.output_text.delta",
        alias = "response.refusal.delta"
    )]
    Text { delta: String },
    #[serde(rename = "response.completed")]
    Completed,
    #[serde(rename = "response.incomplete")]
    Incomplete,
    #[serde(rename = "response.failed", alias = "error")]
    Failed,
    #[serde(other)]
    Other,
}

pub(crate) async fn stream(
    history: &[Message<'_>],
    output: mpsc::Sender<String>,
) -> Result<(), Error> {
    let cwd = std::env::current_dir().map_err(|_| Error::Configuration)?;
    request(Credentials::load(&cwd)?, history, output).await
}

async fn request(
    credentials: Credentials,
    history: &[Message<'_>],
    output: mpsc::Sender<String>,
) -> Result<(), Error> {
    let client = Client::builder()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(90))
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|_| Error::Network)?;
    let response = client
        .post(credentials.url)
        .bearer_auth(credentials.key)
        .header(reqwest::header::ACCEPT, "text/event-stream")
        .json(&json!({
            "model": MODEL,
            "input": history,
            "stream": true,
            "store": false,
            "max_output_tokens": 4096
        }))
        .send()
        .await
        .map_err(|_| Error::Network)?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Error::Unauthorized),
        StatusCode::TOO_MANY_REQUESTS => return Err(Error::RateLimit),
        _ => return Err(Error::Rejected),
    }
    if !response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.split(';').next() == Some("text/event-stream"))
    {
        return Err(Error::InvalidResponse);
    }
    let mut events = response.bytes_stream().eventsource();
    let mut has_text = false;
    while let Some(event) = events.next().await {
        let event = event.map_err(|_| Error::Incomplete)?;
        if event.data == "[DONE]" {
            break;
        }
        match serde_json::from_str(&event.data).map_err(|_| Error::InvalidResponse)? {
            Event::Text { delta } if !delta.is_empty() => {
                has_text = true;
                if output.send(delta).await.is_err() {
                    return Err(Error::Incomplete);
                }
            }
            Event::Completed if has_text => return Ok(()),
            Event::Completed => return Err(Error::InvalidResponse),
            Event::Incomplete => return Err(Error::Incomplete),
            Event::Failed => return Err(Error::Rejected),
            _ => {}
        }
    }
    Err(Error::Incomplete)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_local_credentials_and_normalizes_responses_url() {
        let credentials = Credentials::read(
            b"OPENAI_API_URL='https://api.example.test/custom/v1/'\nOPENAI_API_KEY=fixture-key\n"
                .as_slice(),
        )
        .unwrap();
        assert_eq!(
            credentials.url.as_str(),
            "https://api.example.test/custom/v1/responses"
        );
        assert_eq!(credentials.key, "fixture-key");
        assert_eq!(
            endpoint("https://example.test").unwrap().path(),
            "/v1/responses"
        );
        assert_eq!(
            endpoint("http://127.0.0.1:5000/v1/responses")
                .unwrap()
                .path(),
            "/v1/responses"
        );
        assert!(endpoint("http://api.example.test/v1").is_err());
        assert!(endpoint("https://user@example.test/v1").is_err());
    }

    #[tokio::test]
    async fn streams_text_and_does_not_accept_a_truncated_reply() {
        use axum::{Json, Router, http::HeaderMap, response::IntoResponse, routing::post};
        use serde_json::Value;

        let fixture = Router::new().route("/v1/responses", post(|headers: HeaderMap, Json(body): Json<Value>| async move {
            assert_eq!(headers["authorization"], "Bearer fixture-key");
            assert_eq!(body["model"], MODEL);
            assert_eq!(body["store"], false);
            assert_eq!(body["stream"], true);
            assert!(body.get("tools").is_none());
            let complete = match body["input"][0]["content"].as_str().unwrap() {
                "请回复" => "data: {\"type\":\"response.completed\"}\n\n",
                "截断" => "",
                _ => panic!("unexpected prompt"),
            };
            (
                [("content-type", "text/event-stream")],
                format!("event: response.output_text.delta\r\ndata: {{\"type\":\"response.output_text.delta\",\"delta\":\"你好\"}}\r\n\r\n{complete}"),
            ).into_response()
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = endpoint(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, fixture).await.unwrap() });
        for (content, expected) in [("请回复", Ok(())), ("截断", Err(Error::Incomplete))] {
            let (tx, mut rx) = mpsc::channel(1);
            let credentials = Credentials {
                url: url.clone(),
                key: "fixture-key".into(),
            };
            assert_eq!(
                request(
                    credentials,
                    &[Message {
                        role: "user",
                        content
                    }],
                    tx
                )
                .await,
                expected
            );
            assert_eq!(rx.recv().await.as_deref(), Some("你好"));
        }
        server.abort();
    }
}
