use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read, Write};

use crate::{NOTE_MARKDOWN_LIMIT, NoteFormat};

pub const MAX_DOCUMENT_HISTORY: usize = 16;

pub const MAX_COMMAND_BYTES: u64 = 64 * 1024;
pub const MAX_CONTEXT_PNG_BASE64: usize = 60 * 1024;
pub const MAX_CONTEXT_PNG_EDGE: u32 = 320;

pub fn is_web_url(url: &url::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

pub fn normalize_url(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    let url = if value.contains("://") {
        url::Url::parse(value)
    } else {
        url::Url::parse(&format!("https://{value}"))
    }
    .ok()?;
    is_web_url(&url).then(|| url.into())
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Cloud {
        password: String,
    },
    Resize(Viewport),
    DocumentEpoch {
        epoch: u64,
    },
    DocumentLinkEpoch {
        epoch: u64,
        opener: NavigationId,
    },
    Navigate {
        url: String,
    },
    MouseMove {
        x: f32,
        y: f32,
    },
    MouseButton {
        x: f32,
        y: f32,
        down: bool,
    },
    ContextMenu {
        request: u64,
        x: f32,
        y: f32,
    },
    ReadContextImage {
        request: u64,
    },
    Focus {
        focused: bool,
    },
    Key {
        key: String,
        down: bool,
        repeat: bool,
        shift: bool,
        control: bool,
        alt: bool,
        meta: bool,
    },
    Wheel {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    Back,
    DocumentBack {
        navigation: NavigationId,
    },
    Forward,
    Reload,
    Zoom {
        factor: f32,
    },
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct ContextMenu {
    pub link: Option<String>,
    pub image: Option<String>,
    pub selection: Option<String>,
}

pub const MAX_DOCUMENT_BYTES: usize = NOTE_MARKDOWN_LIMIT;
pub const MAX_DOCUMENT_URL_BYTES: usize = 8192;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NavigationId {
    pub view: u64,
    pub pipeline: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HistoryPosition {
    pub view: u64,
    pub index: usize,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DocumentHeader {
    pub navigation: NavigationId,
    #[serde(default)]
    pub in_shown_view: bool,
    pub url: String,
    pub format: NoteFormat,
    pub bytes: usize,
}

impl DocumentHeader {
    fn validate(&self) -> io::Result<()> {
        if self.navigation.view == 0
            || self.navigation.pipeline == 0
            || self.bytes > MAX_DOCUMENT_BYTES
            || self.url.len() > MAX_DOCUMENT_URL_BYTES
            || self.url.contains('\\')
            || self.url.chars().any(char::is_control)
            || !url::Url::parse(&self.url).is_ok_and(|url| is_web_url(&url))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Servo document header",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentRejection {
    Oversized,
    InvalidUtf8,
    UnsupportedType,
    Failed,
    HttpStatus(u16),
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Frame(Viewport),
    DocumentEpoch {
        epoch: u64,
    },
    DocumentLinkEpoch {
        epoch: u64,
        position: Option<HistoryPosition>,
    },
    NavigationStarted {
        navigation: NavigationId,
    },
    WebPage {
        navigation: NavigationId,
        url: String,
    },
    Document(DocumentHeader),
    DocumentRejected {
        navigation: NavigationId,
        url: String,
        reason: DocumentRejection,
    },
    NavigationClosed {
        view: u64,
    },
    Location {
        url: String,
        back: bool,
        forward: bool,
        position: HistoryPosition,
        replaced: bool,
    },
    ContextMenu {
        request: u64,
        menu: ContextMenu,
    },
    ContextImage {
        request: u64,
        png: Option<String>,
    },
    Loading,
    Loaded,
    Failed,
}

pub fn read_line(input: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<bool> {
    line.clear();
    input.take(MAX_COMMAND_BYTES).read_until(b'\n', line)?;
    if line.is_empty() {
        return Ok(false);
    }
    if line.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "incomplete Servo message",
        ));
    }
    Ok(true)
}

pub fn write_line(output: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *output, value)?;
    output.write_all(b"\n")
}

pub fn frame_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return None;
    }
    Some(width as usize * height as usize * 4)
}

pub fn write_frame(output: &mut impl Write, viewport: Viewport, rgba: &[u8]) -> io::Result<()> {
    let expected = frame_len(viewport.width, viewport.height)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame size overflow"))?;
    if rgba.len() != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame size mismatch",
        ));
    }
    write_line(output, &Event::Frame(viewport))?;
    output.write_all(rgba)
}

pub fn write_document(
    output: &mut impl Write,
    header: DocumentHeader,
    source: &str,
) -> io::Result<()> {
    header.validate()?;
    if header.bytes != source.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Servo document size mismatch",
        ));
    }
    write_line(output, &Event::Document(header))?;
    output.write_all(source.as_bytes())
}

pub fn read_document(input: &mut impl Read, header: &DocumentHeader) -> io::Result<String> {
    header.validate()?;
    let mut body = vec![0; header.bytes];
    input.read_exact(&mut body)?;
    String::from_utf8(body).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_browser_address() {
        assert_eq!(
            normalize_url("example.com"),
            Some("https://example.com/".into())
        );
        assert_eq!(
            normalize_url("http://example.com/a?b=1"),
            Some("http://example.com/a?b=1".into())
        );
        for value in [
            "",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ftp://example.com",
            "user:secret@example.com",
            "https://",
            "https://example.com\\@evil.com",
        ] {
            assert!(normalize_url(value).is_none());
        }
    }

    #[test]
    fn context_menu_keeps_pointer_targets_and_selection_together() {
        let menu = ContextMenu {
            link: Some("https://example.com/target?a=1&b=2".into()),
            image: Some("https://example.com/image.png".into()),
            selection: Some("中文\n\"[笔记]\"".into()),
        };
        let mut output = Vec::new();
        write_line(
            &mut output,
            &Event::ContextMenu {
                request: 17,
                menu: menu.clone(),
            },
        )
        .unwrap();
        let mut line = Vec::new();
        assert!(read_line(&mut output.as_slice(), &mut line).unwrap());
        assert!(matches!(
            serde_json::from_slice(&line).unwrap(),
            Event::ContextMenu { request: 17, menu: received } if received == menu
        ));
    }

    #[test]
    fn context_image_fits_a_single_protocol_message() {
        let event = Event::ContextImage {
            request: u64::MAX,
            png: Some("A".repeat(MAX_CONTEXT_PNG_BASE64)),
        };
        let mut output = Vec::new();
        write_line(&mut output, &event).unwrap();
        let mut line = Vec::new();
        assert!(read_line(&mut output.as_slice(), &mut line).unwrap());
        assert!(matches!(
            serde_json::from_slice(&line).unwrap(),
            Event::ContextImage { request: u64::MAX, png: Some(png) }
                if png.len() == MAX_CONTEXT_PNG_BASE64
        ));
    }

    fn document_header(bytes: usize) -> DocumentHeader {
        DocumentHeader {
            navigation: NavigationId {
                view: 2,
                pipeline: 17,
            },
            in_shown_view: true,
            url: "https://example.com/read?q=1#title".into(),
            format: NoteFormat::Mdx,
            bytes,
        }
    }

    #[test]
    fn document_rejection_keeps_the_http_status() {
        let header = document_header(0);
        let mut output = Vec::new();
        write_line(
            &mut output,
            &Event::DocumentRejected {
                navigation: header.navigation,
                url: header.url.clone(),
                reason: DocumentRejection::HttpStatus(503),
            },
        )
        .unwrap();
        let mut line = Vec::new();
        assert!(read_line(&mut output.as_slice(), &mut line).unwrap());
        assert!(matches!(
            serde_json::from_slice(&line).unwrap(),
            Event::DocumentRejected { navigation, url, reason: DocumentRejection::HttpStatus(503) }
                if navigation == header.navigation && url == header.url
        ));
    }

    #[test]
    fn document_body_keeps_exact_bytes_between_status_and_frame() {
        let source = "# 文 🧪\r\n{value}\n".repeat(8000);
        assert!(source.len() > MAX_COMMAND_BYTES as usize);
        let mut output = Vec::new();
        write_line(
            &mut output,
            &Event::NavigationStarted {
                navigation: document_header(1).navigation,
            },
        )
        .unwrap();
        write_document(&mut output, document_header(source.len()), &source).unwrap();
        write_document(&mut output, document_header(0), "").unwrap();
        write_frame(
            &mut output,
            Viewport {
                width: 1,
                height: 1,
            },
            &[1, 2, 3, 4],
        )
        .unwrap();
        write_line(&mut output, &Event::Loaded).unwrap();
        let mut input = output.as_slice();
        let mut line = Vec::new();
        assert!(read_line(&mut input, &mut line).unwrap());
        assert!(
            matches!(serde_json::from_slice(&line).unwrap(), Event::NavigationStarted { navigation } if navigation == document_header(1).navigation)
        );
        assert!(read_line(&mut input, &mut line).unwrap());
        let Event::Document(header) = serde_json::from_slice(&line).unwrap() else {
            panic!("expected document")
        };
        assert_eq!(header, document_header(source.len()));
        assert_eq!(read_document(&mut input, &header).unwrap(), source);
        assert!(read_line(&mut input, &mut line).unwrap());
        let Event::Document(empty) = serde_json::from_slice(&line).unwrap() else {
            panic!("expected empty document")
        };
        assert_eq!(empty, document_header(0));
        assert_eq!(read_document(&mut input, &empty).unwrap(), "");
        assert!(read_line(&mut input, &mut line).unwrap());
        assert!(matches!(
            serde_json::from_slice(&line).unwrap(),
            Event::Frame(_)
        ));
        assert_eq!(&input[..4], &[1, 2, 3, 4]);
        input = &input[4..];
        assert!(read_line(&mut input, &mut line).unwrap());
        assert!(matches!(
            serde_json::from_slice(&line).unwrap(),
            Event::Loaded
        ));
    }

    #[test]
    fn document_reader_rejects_bad_header_and_body() {
        let mut input: &[u8] = b"untouched";
        assert_eq!(
            read_document(&mut input, &document_header(MAX_DOCUMENT_BYTES + 1))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(input, b"untouched");
        let mut header = document_header(1);
        header.url = "file:///example.md".into();
        assert!(write_document(&mut Vec::new(), header, "a").is_err());
        assert!(write_document(&mut Vec::new(), document_header(1), "文").is_err());
        assert_eq!(
            read_document(&mut &b"ab"[..], &document_header(3))
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(
            read_document(&mut &[0xff][..], &document_header(1))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn frame_checks_dimensions_and_message_length() {
        let viewport = Viewport {
            width: 2,
            height: 3,
        };
        assert_eq!(frame_len(2, 3), Some(24));
        assert_eq!(frame_len(0, 3), None);
        assert_eq!(frame_len(u32::MAX, u32::MAX), None);
        let mut output = Vec::new();
        assert!(write_frame(&mut output, viewport, &[0; 23]).is_err());
        write_frame(&mut output, viewport, &[0; 24]).unwrap();
        let mut input = output.as_slice();
        let mut line = Vec::new();
        assert!(read_line(&mut input, &mut line).unwrap());
        assert!(
            matches!(serde_json::from_slice(&line).unwrap(), Event::Frame(size) if size == viewport)
        );
        assert_eq!(input, &[0; 24]);
        assert!(read_line(&mut input, &mut line).is_err());
    }
}
