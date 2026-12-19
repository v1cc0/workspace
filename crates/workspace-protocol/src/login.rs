//! Independent, flow-scoped GitHub login transport. Never used for account traffic.
use std::net::Ipv6Addr;

use serde::{Deserialize, Serialize};
use url::{Host, Url};

pub const OAUTH_GATEWAY: &str = "https://dev-oauth.pages.dev/";
pub const CAPABILITY: &str = "github_hysteria2_v1";
pub const PROBE: u8 = 0;
pub const CONNECT: u8 = 1;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ingress {
    pub address: Ipv6Addr,
    pub port: u16,
    pub server_name: String,
    pub gateway_port: u16,
}

impl Ingress {
    pub fn valid(&self) -> bool {
        self.port != 0
            && self.gateway_port != 0
            && matches!(self.address.segments()[0], 0x2000..=0x3fff)
            && hostname(&self.server_name)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub ingress: Ingress,
    pub carrier_ticket: String,
    pub exit_ticket: String,
}

pub fn hostname(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|label| {
            let label = label.as_bytes();
            label.len() <= 63
                && label.first().is_some_and(u8::is_ascii_alphanumeric)
                && label.last().is_some_and(u8::is_ascii_alphanumeric)
                && label
                    .iter()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        })
        && matches!(Host::parse(host), Ok(Host::Domain(ref name)) if name == host)
}

pub fn https_host(url: &Url) -> Option<&str> {
    let host = url.domain()?;
    (url.scheme() == "https" && url.port_or_known_default() == Some(443) && hostname(host))
        .then_some(host)
}

pub fn allowed_host(host: &str, origin: &str, gateway: &str) -> bool {
    hostname(host)
        && (host == origin
            || host == gateway
            || matches!(host, "github.com" | "github.githubassets.com"))
}
