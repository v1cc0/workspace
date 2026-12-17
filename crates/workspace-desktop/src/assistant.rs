use std::{
    fs::File,
    io::{ErrorKind, Read, Write},
    path::Path,
    sync::Arc,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use eventsource_stream2::Eventsource;
use futures_util::{Stream, StreamExt};
use reqwest::{RequestBuilder, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
pub(crate) use wire::{ImageRatio, PROMPT_LIMIT, Role};
use workspace_protocol::model as wire;

use crate::session::Api;

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
pub(crate) enum Tab {
    Notes,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    Browser,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(
    tag = "name",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(crate) enum Action {
    WriteNote {
        markdown: String,
        replace: bool,
        preview: bool,
    },
    RenderNote {},
}

impl Tab {
    fn action(self, name: &str, arguments: &str) -> Result<Action, Error> {
        let arguments: Value =
            serde_json::from_str(arguments).map_err(|_| Error::InvalidResponse)?;
        let action = serde_json::from_value(json!({"name": name, "arguments": arguments}))
            .map_err(|_| Error::InvalidResponse)?;
        match (&action, self) {
            (Action::WriteNote { markdown, .. }, Self::Notes)
                if !markdown.trim().is_empty()
                    && markdown.len() <= workspace_protocol::NOTE_MARKDOWN_LIMIT
                    && !markdown.contains('\0') =>
            {
                Ok(action)
            }
            (Action::RenderNote {}, Self::Notes) => Ok(action),
            _ => Err(Error::InvalidResponse),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Message<'a> {
    pub role: Role,
    pub content: &'a str,
    pub image: Option<&'a GeneratedImage>,
}

impl From<&Message<'_>> for wire::Message {
    fn from(message: &Message<'_>) -> Self {
        Self {
            role: message.role,
            text: message.content.to_owned(),
            png: message.image.map(|image| STANDARD.encode(&image.bytes)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Error {
    SignIn,
    Disabled,
    ImageResponse,
    ProviderUnauthorized,
    RateLimit,
    Network,
    InvalidResponse,
    Incomplete,
    Rejected,
}

impl Error {
    fn upstream(code: &str) -> Self {
        match code {
            "provider_unauthorized" => Self::ProviderUnauthorized,
            "model_rate_limit" => Self::RateLimit,
            "model_unavailable" => Self::Network,
            "model_invalid_response" => Self::InvalidResponse,
            "model_incomplete" => Self::Incomplete,
            _ => Self::Rejected,
        }
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::SignIn => "请先通过 GitHub 登录 Workspace，再使用助手。",
            Self::Disabled => "Workspace 服务器尚未启用此模型。",
            Self::ImageResponse => "图片 API 未返回有效的 PNG。请检查服务器的图片模型设置。",
            Self::ProviderUnauthorized => "模型服务拒绝了授权。请检查服务器上的模型密钥和权限。",
            Self::RateLimit => "模型请求繁忙或达到用量限制，请稍后重试。",
            Self::Network => "Workspace 或模型服务无法连接，请稍后重试。",
            Self::InvalidResponse => "Workspace 返回了无效的模型响应。",
            Self::Incomplete => "回复未完成，已保留收到的内容。",
            Self::Rejected => "模型服务未能完成请求，请检查服务器模型设置或稍后重试。",
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct Pdf {
    pub name: String,
    bytes: Arc<[u8]>,
}

impl Pdf {
    pub(crate) fn read(path: &Path) -> std::io::Result<Self> {
        const LIMIT: u64 = wire::PDF_BYTES as u64;
        let invalid = || std::io::Error::from(ErrorKind::InvalidData);
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(invalid)?;
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            || !path.metadata()?.is_file()
        {
            return Err(invalid());
        }
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() > LIMIT {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT || !bytes.starts_with(b"%PDF-") {
            return Err(invalid());
        }
        Ok(Self {
            name: name.chars().filter(|ch| !ch.is_control()).collect(),
            bytes: bytes.into(),
        })
    }

    fn input(&self) -> wire::Pdf {
        wire::Pdf {
            name: self.name.clone(),
            base64: STANDARD.encode(&self.bytes),
        }
    }
}

#[derive(Clone)]
pub(crate) struct GeneratedImage {
    pub bytes: Arc<[u8]>,
    pub width: i32,
    pub height: i32,
    external_path: Arc<std::sync::Mutex<Option<tempfile::TempPath>>>,
}

impl PartialEq for GeneratedImage {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes && self.width == other.width && self.height == other.height
    }
}

impl GeneratedImage {
    pub(crate) fn from_png(bytes: Vec<u8>) -> Result<Self, Error> {
        let size = nsh_core::picker::image_size(&bytes).ok_or(Error::ImageResponse)?;
        let (width, height) = (size.width.0, size.height.0);
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || !(1..=4096).contains(&width)
            || !(1..=4096).contains(&height)
        {
            return Err(Error::ImageResponse);
        }
        Ok(Self {
            bytes: bytes.into(),
            width,
            height,
            external_path: Arc::new(std::sync::Mutex::new(None)),
        })
    }

    pub(crate) fn materialize(&self) -> std::io::Result<std::path::PathBuf> {
        let mut stored = self
            .external_path
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(path) = stored.as_ref() {
            return Ok(path.to_path_buf());
        }
        let mut file = tempfile::Builder::new()
            .prefix("workspace-image-")
            .suffix(".png")
            .tempfile()?;
        file.write_all(&self.bytes)?;
        file.as_file().sync_all()?;
        let path = file.into_temp_path();
        let result = path.to_path_buf();
        *stored = Some(path);
        Ok(result)
    }

    pub(crate) fn data_uri(&self) -> String {
        const PREFIX: &str = "data:image/png;base64,";
        let encoded_len = self.bytes.len().div_ceil(3) * 4;
        let mut uri = String::with_capacity(PREFIX.len() + encoded_len);
        uri.push_str(PREFIX);
        STANDARD.encode_string(&self.bytes, &mut uri);
        uri
    }

    pub(crate) fn note_markdown(&self, budget: usize) -> Option<String> {
        const PREFIX: &str = "![助手生成的图片](data:image/png;base64,";
        let max_bytes = budget.checked_sub(PREFIX.len() + 1)? / 4 * 3;
        let mut bytes = self.bytes.as_ref();
        let mut resized = Vec::new();
        if bytes.len() > max_bytes {
            // Keep the original in chat. Fit a smaller PNG into the note's Markdown limit.
            let pixels =
                image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?;
            let mut edge = ((max_bytes / 5) as f64).sqrt() as u32;
            edge = edge.min(768);
            if edge == 0 {
                return None;
            }
            let mut scaled = pixels.thumbnail(edge, edge);
            loop {
                scaled
                    .write_to(
                        &mut std::io::Cursor::new(&mut resized),
                        image::ImageFormat::Png,
                    )
                    .ok()?;
                if resized.len() <= max_bytes {
                    break;
                }
                if edge == 1 {
                    return None;
                }
                resized.clear();
                edge = (edge / 2).max(1);
                scaled = scaled.thumbnail(edge, edge);
            }
            bytes = &resized;
        }
        (bytes.len() <= max_bytes).then(|| format!("{PREFIX}{})", STANDARD.encode(bytes)))
    }
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Event {
    #[serde(rename = "response.output_text.delta")]
    Text { delta: String },
    #[serde(rename = "response.refusal.delta")]
    Refusal { delta: String },
    #[serde(rename = "response.completed")]
    Completed {
        #[serde(default)]
        response: CompletedResponse,
    },
    #[serde(rename = "response.incomplete")]
    Incomplete,
    #[serde(rename = "response.failed", alias = "error")]
    Failed,
    #[serde(rename = "workspace.error")]
    WorkspaceError { error: String },
    #[serde(other)]
    Other,
}

#[derive(Default, Deserialize)]
struct CompletedResponse {
    #[serde(default)]
    output: Vec<OutputItem>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum OutputItem {
    #[serde(rename = "function_call")]
    Call { name: String, arguments: String },
    #[serde(other)]
    Other,
}

pub(crate) async fn stream(
    session: (&Api, &str),
    tab: Tab,
    history: &[Message<'_>],
    pdf: Option<&Pdf>,
    output: mpsc::Sender<String>,
) -> Result<Option<Action>, Error> {
    let (api, token) = session;
    let history = if pdf.is_some() {
        history
            .last()
            .map(std::slice::from_ref)
            .ok_or(Error::InvalidResponse)?
    } else {
        history
    };
    let request = wire::Chat {
        tab: match tab {
            Tab::Notes => wire::Tab::Notes,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            Tab::Browser => wire::Tab::Browser,
        },
        messages: history.iter().map(Into::into).collect(),
        page_text: None,
        pdf: pdf.map(Pdf::input),
    };
    let events = events(
        api.model_request(wire::RESPOND_PATH, token)
            .map_err(|_| Error::InvalidResponse)?
            .json(&request),
        4 * 1024 * 1024,
    )
    .await?;
    futures_util::pin_mut!(events);
    let mut has_text = false;
    while let Some(event) = events.next().await {
        let event = event.map_err(|_| Error::Incomplete)?;
        if event.data == "[DONE]" {
            break;
        }
        match serde_json::from_str(&event.data).map_err(|_| Error::InvalidResponse)? {
            Event::Refusal { delta } if pdf.is_some() => {
                output.send(delta).await.map_err(|_| Error::Incomplete)?;
                return Err(Error::Rejected);
            }
            Event::Text { delta } | Event::Refusal { delta } if !delta.is_empty() => {
                has_text = true;
                output.send(delta).await.map_err(|_| Error::Incomplete)?;
            }
            Event::Completed { response } => {
                let mut action = None;
                for item in response.output {
                    if let OutputItem::Call { name, arguments } = item {
                        if pdf.is_some() || action.is_some() {
                            return Err(Error::InvalidResponse);
                        }
                        action = Some(tab.action(&name, &arguments)?);
                    }
                }
                return if has_text || action.is_some() {
                    Ok(action)
                } else {
                    Err(Error::InvalidResponse)
                };
            }
            Event::Incomplete => return Err(Error::Incomplete),
            Event::Failed => return Err(Error::Rejected),
            Event::WorkspaceError { error } => return Err(Error::upstream(&error)),
            _ => {}
        }
    }
    Err(Error::Incomplete)
}

pub(crate) async fn generate(
    (api, token): (&Api, &str),
    prompt: &str,
    ratio: ImageRatio,
    source: Option<&GeneratedImage>,
) -> Result<GeneratedImage, Error> {
    let input = wire::Image {
        prompt: prompt.to_owned(),
        ratio,
        png: source.map(|image| STANDARD.encode(&image.bytes)),
    };
    let events = events(
        api.model_request(wire::IMAGE_PATH, token)
            .map_err(|_| Error::InvalidResponse)?
            .json(&input),
        wire::IMAGE_JSON_BYTES + 64 * 1024,
    )
    .await?;
    futures_util::pin_mut!(events);
    #[derive(Deserialize)]
    #[serde(tag = "type")]
    enum ImageEvent {
        #[serde(rename = "workspace.image")]
        Png { png: String },
        #[serde(rename = "workspace.error")]
        Failure { error: String },
    }
    let event = events
        .next()
        .await
        .ok_or(Error::Incomplete)?
        .map_err(|_| Error::Incomplete)?;
    match serde_json::from_str(&event.data).map_err(|_| Error::InvalidResponse)? {
        ImageEvent::Png { png } => {
            GeneratedImage::from_png(STANDARD.decode(png).map_err(|_| Error::ImageResponse)?)
        }
        ImageEvent::Failure { error } => Err(Error::upstream(&error)),
    }
}

async fn events(
    request: RequestBuilder,
    limit: usize,
) -> Result<
    impl Stream<Item = Result<eventsource_stream2::Event, eventsource_stream2::EventStreamError<Error>>>,
    Error,
> {
    let response = request
        .header("accept", "text/event-stream")
        .send()
        .await
        .map_err(|_| Error::Network)?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED => return Err(Error::SignIn),
        StatusCode::SERVICE_UNAVAILABLE | StatusCode::NOT_FOUND => return Err(Error::Disabled),
        StatusCode::TOO_MANY_REQUESTS => return Err(Error::RateLimit),
        StatusCode::BAD_REQUEST
        | StatusCode::PAYLOAD_TOO_LARGE
        | StatusCode::UNPROCESSABLE_ENTITY => return Err(Error::Rejected),
        _ => return Err(Error::Network),
    }
    if response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        != Some("text/event-stream")
    {
        return Err(Error::InvalidResponse);
    }
    let mut bytes = 0;
    Ok(response
        .bytes_stream()
        .map(move |chunk| {
            let chunk = chunk.map_err(|_| Error::Incomplete)?;
            bytes += chunk.len();
            if bytes > limit {
                return Err(Error::InvalidResponse);
            }
            Ok(chunk)
        })
        .eventsource())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_ratios_match_the_requested_dimensions() {
        let dimensions = |value: &str, separator| {
            let (width, height) = value.split_once(separator).unwrap();
            (
                width.parse::<u32>().unwrap(),
                height.parse::<u32>().unwrap(),
            )
        };
        for ratio in ImageRatio::ALL {
            let (w, h) = dimensions(ratio.size(), 'x');
            let (rw, rh) = dimensions(ratio.label(), ':');
            assert_eq!(w * rh, h * rw);
            assert_eq!((w % 16, h % 16), (0, 0));
            assert!((655_360..=8_294_400).contains(&(w * h)));
        }
    }

    #[test]
    fn oversized_chat_png_is_resized_to_fit_the_note_budget() {
        let mut pixels = image::RgbaImage::new(256, 256);
        let mut seed = 1_u32;
        for pixel in pixels.pixels_mut() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *pixel = image::Rgba(seed.to_be_bytes());
        }
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(pixels)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        assert!(bytes.len() > 12_000);
        let image = GeneratedImage {
            bytes: bytes.into(),
            width: 256,
            height: 256,
            external_path: Arc::new(std::sync::Mutex::new(None)),
        };
        let markdown = image.note_markdown(12_000).unwrap();
        assert!(markdown.len() <= 12_000);
        let encoded = markdown
            .strip_prefix("![助手生成的图片](data:image/png;base64,")
            .unwrap();
        let encoded = encoded.strip_suffix(')').unwrap();
        let resized = STANDARD.decode(encoded).unwrap();
        let size = nsh_core::picker::image_size(&resized).unwrap();
        assert!(size.width.0 < 256 && size.height.0 < 256);
        let preview = image.data_uri();
        let preview_png = preview.strip_prefix("data:image/png;base64,").unwrap();
        assert_eq!(
            STANDARD.decode(preview_png).unwrap().as_slice(),
            &*image.bytes
        );
    }

    #[tokio::test]
    async fn streams_from_workspace_and_rejects_truncation() -> anyhow::Result<()> {
        use axum::{Json, Router, http::HeaderMap, response::IntoResponse, routing::post};
        let fixture = Router::new().route(wire::RESPOND_PATH, post(|headers: HeaderMap, Json(body): Json<Value>| async move {
            assert_eq!(headers["authorization"], "Bearer session-fixture");
            assert_eq!(body["tab"], "notes");
            assert!(body.get("page_text").is_none());
            assert!(body.get("model").is_none());
            let messages = body["messages"].as_array().unwrap();
            assert_eq!(messages.len(), 1);
            let prompt = messages[0]["text"].as_str().unwrap();
            let reply = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"你好\"}\n\n";
            let end = "data: {\"type\":\"response.completed\"}\n\n";
            let text = match prompt {
                "reply" => format!("{reply}{end}"),
                "truncated" => reply.to_owned(),
                "action" => format!("data: {}\n\n", json!({"type":"response.completed", "response":{"output":[{"type":"function_call", "name":"render_note", "arguments":"{}"}]}})),
                "expired" => return StatusCode::UNAUTHORIZED.into_response(),
                _ => panic!("unexpected prompt"),
            };
            ([("content-type", "text/event-stream")], text).into_response()
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Api::new(&format!("http://{}", listener.local_addr()?)).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, fixture).await.unwrap() });
        for (content, expected, delta) in [
            ("reply", Ok(None), Some("你好")),
            ("truncated", Err(Error::Incomplete), Some("你好")),
            ("action", Ok(Some(Action::RenderNote {})), None),
            ("expired", Err(Error::SignIn), None),
        ] {
            let (tx, mut rx) = mpsc::channel(1);
            assert_eq!(
                stream(
                    (&api, "session-fixture"),
                    Tab::Notes,
                    &[Message {
                        role: Role::User,
                        content,
                        image: None
                    }],
                    None,
                    tx
                )
                .await,
                expected
            );
            assert_eq!(rx.recv().await.as_deref(), delta);
        }
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn sends_only_the_selected_pdf_and_handles_image_events() -> anyhow::Result<()> {
        use axum::{Json, Router, http::HeaderMap, routing::post};
        const PDF: &[u8] = b"%PDF-1.7\nfixture";
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+flfoAAAAASUVORK5CYII=";
        let fixture = Router::new()
            .route(wire::RESPOND_PATH, post(|Json(body): Json<Value>| async move {
                let messages = body["messages"].as_array().unwrap();
                assert_eq!(messages.len(), 1);
                assert_eq!(messages[0]["role"], "user");
                assert_eq!(body["pdf"], json!({"name":"fixture.PDF","base64":STANDARD.encode(PDF)}));
                let events = match messages[0]["text"].as_str() {
                    Some("总结 PDF") => concat!(
                        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"## 摘要\"}\n\n",
                        "data: {\"type\":\"response.completed\"}\n\n"
                    ),
                    Some("拒绝 PDF") => "data: {\"type\":\"response.refusal.delta\",\"delta\":\"不能总结\"}\n\n",
                    _ => panic!("unexpected prompt"),
                };
                ([("content-type", "text/event-stream")], events)
            }))
            .route(wire::IMAGE_PATH, post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(headers["authorization"], "Bearer session-fixture");
                let expected = match body["prompt"].as_str().unwrap() {
                    "一只猫" => json!({"prompt":"一只猫", "ratio":"landscape_sixteen_nine"}),
                    "换成星空背景" => json!({"prompt":"换成星空背景", "ratio":"portrait_nine_sixteen", "png":PNG}),
                    _ => panic!("unexpected prompt"),
                };
                assert_eq!(body, expected);
                ([("content-type", "text/event-stream")], format!("data: {}\n\n", json!({"type":"workspace.image","png":PNG})))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Api::new(&format!("http://{}", listener.local_addr()?)).unwrap();
        let session = (&api, "session-fixture");
        let server = tokio::spawn(async move { axum::serve(listener, fixture).await.unwrap() });
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("fixture.PDF");
        std::fs::write(&path, b"not a PDF")?;
        assert!(Pdf::read(&path).is_err());
        std::fs::write(&path, PDF)?;
        let pdf = Pdf::read(&path)?;
        let history = [
            Message {
                role: Role::User,
                content: "unrelated past conversation",
                image: None,
            },
            Message {
                role: Role::User,
                content: "总结 PDF",
                image: None,
            },
        ];
        let (tx, mut rx) = mpsc::channel(1);
        assert_eq!(
            stream(session, Tab::Notes, &history, Some(&pdf), tx).await,
            Ok(None)
        );
        assert_eq!(rx.recv().await.as_deref(), Some("## 摘要"));
        let refusal = [Message {
            role: Role::User,
            content: "拒绝 PDF",
            image: None,
        }];
        for (closed, expected, delta) in [
            (false, Error::Rejected, Some("不能总结")),
            (true, Error::Incomplete, None),
        ] {
            let (tx, mut rx) = mpsc::channel(1);
            if closed {
                rx.close();
            }
            assert_eq!(
                stream(session, Tab::Notes, &refusal, Some(&pdf), tx).await,
                Err(expected)
            );
            assert_eq!(rx.recv().await.as_deref(), delta);
        }
        let image = generate(session, "一只猫", ImageRatio::LandscapeSixteenNine, None)
            .await
            .unwrap();
        let edited = generate(
            session,
            "换成星空背景",
            ImageRatio::PortraitNineSixteen,
            Some(&image),
        )
        .await
        .unwrap();
        assert_eq!(edited.bytes, image.bytes);
        assert_eq!((image.width, image.height), (1, 1));
        assert_eq!(&*image.bytes, STANDARD.decode(PNG)?);
        assert!(image.note_markdown(1024).is_some());
        assert!(image.note_markdown(16).is_none());
        let image_path = image.materialize()?;
        assert_eq!(std::fs::read(&image_path)?, image.bytes.as_ref());
        drop(image);
        assert!(!image_path.exists());
        server.abort();
        Ok(())
    }

    #[test]
    fn rejects_invalid_and_cross_tab_actions() {
        assert!(
            Tab::Notes
                .action(
                    "write_note",
                    r#"{"markdown":" ","replace":false,"preview":false}"#
                )
                .is_err()
        );
        assert!(
            Tab::Notes
                .action("render_note", r#"{"path":"other.md"}"#)
                .is_err()
        );
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            assert!(
                Tab::Browser
                    .action("scroll_page", r#"{"down":true}"#)
                    .is_err()
            );
            assert!(Tab::Browser.action("render_note", "{}").is_err());
        }
    }
}
