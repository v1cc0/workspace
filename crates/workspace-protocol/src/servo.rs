use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Read, Write};

pub const MAX_COMMAND_BYTES: u64 = 64 * 1024;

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
    Forward,
    Reload,
    Zoom {
        factor: f32,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Frame(Viewport),
    Location {
        url: String,
        back: bool,
        forward: bool,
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
