use std::{
    io::{self, BufRead, Write},
    net::Ipv4Addr,
    process::ExitCode,
};
use xray_config::{CoreConfig, InboundProtocol, OutboundSettings, parse_xray_json};
use xray_core_rs::Core;

const MAX_CONFIG_BYTES: usize = 64 * 1024;
const INBOUND_TAG: &str = "workspace";
const LISTEN: Ipv4Addr = Ipv4Addr::LOCALHOST;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    const BIN_NAME: &str = env!("CARGO_BIN_NAME");
    std::panic::set_hook(Box::new(|_| {
        let _ = writeln!(io::stderr().lock(), "{BIN_NAME}: internal error");
    }));
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            let _ = writeln!(io::stderr().lock(), "{BIN_NAME}: {message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), &'static str> {
    let config = parse_config(&read_config_line(io::stdin().lock())?)?;
    let mut core = Core::new(config).map_err(|_| "could not initialize core")?;
    core.start().await.map_err(|_| "could not start core")?;
    let result = wait_for_eof(&core).await;
    let stopped = core.stop().await.map_err(|_| "could not stop core");
    result.and(stopped)
}

fn read_config_line(stdin: impl BufRead) -> Result<String, &'static str> {
    let mut line = Vec::new();
    stdin
        .take((MAX_CONFIG_BYTES + 1) as u64)
        .read_until(b'\n', &mut line)
        .map_err(|_| "could not read configuration")?;
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    if line.len() > MAX_CONFIG_BYTES {
        return Err("configuration exceeds 64 KiB");
    }
    String::from_utf8(line).map_err(|_| "configuration must be UTF-8")
}

fn parse_config(line: &str) -> Result<CoreConfig, &'static str> {
    const INVALID_INBOUND: &str =
        "expected one authenticated HTTP inbound tagged workspace on 127.0.0.1:0";
    let raw: serde_json::Value =
        serde_json::from_str(line).map_err(|_| "invalid configuration JSON")?;
    let config = parse_xray_json(line)
        .map_err(|_| "invalid Xray configuration")?
        .config;
    let [inbound] = config.inbounds.as_slice() else {
        return Err(INVALID_INBOUND);
    };
    // The Xray parser defaults missing or non-string listen fields to loopback.
    if raw["inbounds"][0]["listen"]
        .as_str()
        .and_then(|ip| ip.parse().ok())
        != Some(LISTEN)
        || inbound.tag.as_deref() != Some(INBOUND_TAG)
        || inbound.port != 0
        || !matches!(&inbound.protocol, InboundProtocol::Http(http) if !http.accounts.is_empty())
    {
        return Err(INVALID_INBOUND);
    }
    const INVALID_OUTBOUND: &str =
        "expected one Hysteria or VLESS outbound without a reverse proxy";
    let [outbound] = config.outbounds.as_slice() else {
        return Err(INVALID_OUTBOUND);
    };
    if !matches!(&outbound.settings, OutboundSettings::Hysteria(_))
        && !matches!(&outbound.settings, OutboundSettings::Vless(vless) if vless.reverse.is_none())
    {
        return Err(INVALID_OUTBOUND);
    }
    if config.observatory.is_some() || config.burst_observatory.is_some() {
        return Err("observatories are unsupported");
    }
    Ok(config)
}

async fn wait_for_eof(core: &Core) -> Result<(), &'static str> {
    let addr = core
        .inbound_addr(Some(INBOUND_TAG))
        .filter(|addr| addr.ip() == LISTEN && addr.port() != 0)
        .ok_or("core did not bind the expected loopback address")?;
    {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{addr}")
            .and_then(|()| stdout.flush())
            .map_err(|_| "could not report readiness")?;
    }
    tokio::io::copy(&mut tokio::io::stdin(), &mut tokio::io::sink())
        .await
        .map_err(|_| "could not wait for stdin EOF")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vless_config() -> serde_json::Value {
        json!({
            "inbounds": [{
                "tag": "workspace", "protocol": "http", "listen": "127.0.0.1", "port": 0,
                "settings": { "accounts": [{ "user": "example-user", "pass": "example-pass" }] }
            }],
            "outbounds": [{
                "protocol": "vless",
                "settings": {
                    "address": "127.0.0.1", "port": 1,
                    "id": "27848739-7e62-4138-9fd3-098a63964b6b", "encryption": "none"
                }
            }]
        })
    }

    #[test]
    fn read_config_line_limits_bytes_and_reads_only_the_first_line() {
        let input = format!("{}\nignored\n", " ".repeat(MAX_CONFIG_BYTES));
        let mut stdin = input.as_bytes();
        assert_eq!(
            read_config_line(&mut stdin).unwrap().len(),
            MAX_CONFIG_BYTES
        );
        assert_eq!(stdin, b"ignored\n");
        assert_eq!(
            read_config_line(" ".repeat(MAX_CONFIG_BYTES + 1).as_bytes()),
            Err("configuration exceeds 64 KiB")
        );
        assert_eq!(
            read_config_line(&[0xff][..]),
            Err("configuration must be UTF-8")
        );
    }

    #[test]
    fn parse_config_requires_a_single_loopback_authenticated_proxy() {
        let mut config = vless_config();
        assert!(parse_config(&config.to_string()).is_ok());
        config["inbounds"][0]["settings"]["allowUnauthenticatedLan"] = json!(true);
        for (path, replacement) in [
            ("/inbounds/0/listen", json!("0.0.0.0")),
            ("/inbounds/0/listen", json!("localhost")),
            ("/inbounds/0/listen", json!(false)),
            ("/inbounds/0/port", json!(1)),
            ("/inbounds/0/tag", json!("other")),
            ("/inbounds/0/settings/accounts", json!([])),
            (
                "/inbounds",
                json!([config["inbounds"][0], config["inbounds"][0]]),
            ),
            ("/outbounds", json!([{ "protocol": "freedom" }])),
        ] {
            let mut config = config.clone();
            *config.pointer_mut(path).unwrap() = replacement;
            assert!(parse_config(&config.to_string()).is_err(), "{path}");
        }
    }
}
