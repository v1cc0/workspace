use std::time::Duration;

use serde::{Deserialize, Serialize};
use url::{Host, Url};

pub mod login;
pub mod model;
pub mod servo;

// Tunnel configuration and authentication frame version.
pub const VERSION: u8 = 2;
pub const TOKEN_LEN: usize = 43;
pub const TARGET_LIMIT: usize = 1024;
pub const TIMEOUT: Duration = Duration::from_secs(10);
pub const OK: u8 = 0;
pub const REJECTED: u8 = 1;
pub const UNAVAILABLE: u8 = 2;
pub const TUNNEL_CERT_LIMIT: usize = 4096;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct TunnelConfig {
    pub version: u8,
    pub endpoint: String,
    pub server_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_pem: Option<String>,
    pub gateway_port: u16,
}

/// Private carrier credentials. Never include these in TunnelConfig or /v1/me.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CloudProfile {
    pub hysteria_address: std::net::Ipv6Addr,
    pub hysteria_port: u16,
    pub hysteria_auth: String,
    pub xhttp_port: u16,
    pub xhttp_path: String,
    pub vless_id: String,
}

impl CloudProfile {
    pub fn valid(&self) -> bool {
        self.hysteria_port != 0
            && self.xhttp_port != 0
            && !self.hysteria_address.is_unspecified()
            && !self.hysteria_address.is_multicast()
            && self.hysteria_address.to_ipv4_mapped().is_none()
            && (1..=1024).contains(&self.hysteria_auth.len())
            && !self.hysteria_auth.chars().any(char::is_control)
            && self.xhttp_path.starts_with('/')
            && self.xhttp_path.len() <= TARGET_LIMIT
            && !self.xhttp_path.chars().any(char::is_control)
            && self.vless_id.len() == 36
            && self.vless_id.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            })
    }
}

pub const NOTE_PAGE_SIZE: u32 = 20;
pub const NOTE_TITLE_LIMIT: u32 = 120;
pub const NOTE_SEARCH_LIMIT: u32 = 80;
pub const NOTE_MARKDOWN_LIMIT: usize = 1024 * 1024;
pub const NOTE_JSON_LIMIT: usize = 6 * NOTE_MARKDOWN_LIMIT + 8192;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteFormat {
    #[default]
    Markdown,
    Mdx,
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct NoteText {
    pub title: String,
    pub markdown: String,
    #[serde(default)]
    pub format: NoteFormat,
}

impl NoteText {
    pub fn valid(&self) -> bool {
        self.title.chars().count() <= NOTE_TITLE_LIMIT as usize
            && !self.title.chars().any(char::is_control)
            && self.markdown.len() <= NOTE_MARKDOWN_LIMIT
    }
}

#[derive(Deserialize, Serialize)]
pub struct Note {
    pub revision: i64,
    #[serde(flatten)]
    pub text: NoteText,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct NoteHead {
    pub id: String,
    pub title: String,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct NotePage {
    pub notes: Vec<NoteHead>,
    pub more: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

pub fn authority(value: &str) -> Option<(Host<String>, u16)> {
    let (host, port) = value.rsplit_once(':')?;
    if host.is_empty()
        || host.bytes().any(|b| {
            matches!(b, b'/' | b'\\' | b'@' | b'%' | b'?' | b'#')
                || b.is_ascii_whitespace()
                || b.is_ascii_control()
        })
        || (host.contains(':') && !(host.starts_with('[') && host.ends_with(']')))
    {
        return None;
    }
    let port = port.parse::<u16>().ok().filter(|port| *port > 0)?;
    let url = Url::parse(&format!("http://{host}")).ok()?;
    Some((url.host()?.to_owned(), port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunnel_config_requires_a_gateway_port_and_omits_absent_trust() {
        let mut json = serde_json::json!({
            "version": 2,
            "endpoint": "cloud.ws.studiov.top",
            "server_name": "cloud.ws.studiov.top",
            "gateway_port": 9443,
        });
        let config: TunnelConfig = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(config.version, VERSION);
        assert_eq!(config.gateway_port, 9443);
        assert_eq!(config.trust_pem, None);
        assert_eq!(serde_json::to_value(config).unwrap(), json);
        json.as_object_mut().unwrap().remove("gateway_port");
        assert!(serde_json::from_value::<TunnelConfig>(json).is_err());
    }

    #[test]
    fn authority_requires_a_host_and_port_without_url_parts() {
        assert_eq!(
            authority("example.com:443"),
            Some((Host::Domain("example.com".into()), 443))
        );
        assert!(matches!(authority("[::1]:80"), Some((Host::Ipv6(_), 80))));
        for invalid in [
            "example.com",
            "example.com:0",
            "a@b:80",
            "a/b:80",
            "a%2fb:80",
            "::1:80",
            "a?#b:80",
        ] {
            assert!(authority(invalid).is_none(), "{invalid}");
        }
    }
}

#[cfg(test)]
#[test]
fn note_formats_default_for_legacy_json_and_round_trip_mdx() {
    let old: Note =
        serde_json::from_str(r##"{"revision":1,"title":"工作","markdown":"# 你好🙂"}"##).unwrap();
    assert_eq!(old.text.format, NoteFormat::Markdown);
    let mdx = NoteText {
        format: NoteFormat::Mdx,
        markdown: "<Card>你好🙂</Card>".into(),
        ..old.text
    };
    let json = serde_json::to_value(&mdx).unwrap();
    assert_eq!(json["format"], "mdx");
    assert!(serde_json::from_value::<NoteText>(json).unwrap() == mdx);
}
