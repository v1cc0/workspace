use super::*;
use std::{ffi::OsStr, os::unix::fs::PermissionsExt};

fn url() -> Url {
    Url::parse("https://workspace.fixture.invalid/v1/auth/github/start?flow_id=fixture").unwrap()
}

#[test]
fn login_browser_sets_only_disposable_profile_and_loopback_proxy() {
    let profile = tempfile::tempdir().unwrap();
    let address = "127.0.0.1:12345".parse().unwrap();
    let url = url();
    let chromium = Browser::Chromium("/fixture/chromium".into());
    let command = browser_command(&chromium, profile.path(), address, &url).unwrap();
    let args: Vec<_> = command.get_args().collect();
    for arg in [
        "--proxy-server=http://127.0.0.1:12345",
        "--proxy-bypass-list=<-loopback>",
        "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
        "--disable-quic",
        url.as_str(),
    ] {
        assert!(args.contains(&OsStr::new(arg)));
    }
    assert_eq!(
        args[0],
        OsStr::new(&format!("--user-data-dir={}", profile.path().display()))
    );
    let zen = Browser::Firefox("/fixture/zen".into());
    let command = browser_command(&zen, profile.path(), address, &url).unwrap();
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        [
            OsStr::new("--no-remote"),
            OsStr::new("--profile"),
            profile.path().as_os_str(),
            OsStr::new("--new-window"),
            OsStr::new(url.as_str())
        ]
    );
    let prefs = std::fs::read_to_string(profile.path().join("user.js")).unwrap();
    assert!(prefs.contains("\"network.proxy.ssl_port\", 12345"));
    assert!(prefs.contains("\"network.proxy.failover_direct\", false"));
}

#[tokio::test]
async fn login_proxy_accepts_only_exact_tls_connect_and_preserves_pending_hello() {
    let origin = "workspace.fixture.invalid";
    for (method, target, allowed) in [
        ("CONNECT", "github.com:443", true),
        ("CONNECT", "github.githubassets.com:443", true),
        ("CONNECT", "workspace.fixture.invalid:443", true),
        ("CONNECT", "dev-oauth.pages.dev:443", true),
        ("CONNECT", "github.com.evil.invalid:443", false),
        ("CONNECT", "github.com:0443", false),
        ("CONNECT", "github.com:80", false),
        ("CONNECT", "127.0.0.1:443", false),
        ("CONNECT", "[::1]:443", false),
        ("CONNECT", "github.com.:443", false),
        ("CONNECT", "other.invalid:443", false),
        ("GET", "https://github.com/", false),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let mut server = listener.accept().await.unwrap().0;
        client
            .write_all(format!("{method} {target} HTTP/1.1\r\n\r\nhello").as_bytes())
            .await
            .unwrap();
        let mut buffer = [0; PROXY_HEADER_LIMIT];
        let result = read_connect(&mut server, &mut buffer, origin, "dev-oauth.pages.dev").await;
        assert_eq!(result.is_ok(), allowed, "{target}");
        if let Ok((start, len, host)) = result {
            assert_eq!(host, target.strip_suffix(":443").unwrap());
            let mut hello = buffer[start..len].to_vec();
            let pending = hello.len();
            hello.resize(5, 0);
            server.read_exact(&mut hello[pending..]).await.unwrap();
            assert_eq!(hello, b"hello");
        }
    }
}

#[test]
fn login_browser_supervisor_removes_profile_when_fixture_exits() {
    let fixture = tempfile::tempdir().unwrap();
    let marker = fixture.path().join("profile-path");
    let script = fixture.path().join("fake-chromium");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s' \"${{1#--user-data-dir=}}\" > '{}'\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (parent_pipe, _keep_open) = io::pipe().unwrap();
    supervise(
        &Browser::Chromium(script),
        "127.0.0.1:12345".parse().unwrap(),
        &url(),
        &parent_pipe,
    )
    .unwrap();
    let profile = std::fs::read_to_string(marker).unwrap();
    assert!(!Path::new(&profile).exists());
}

#[test]
fn login_browser_supervisor_removes_profile_when_parent_pipe_closes() {
    let fixture = tempfile::tempdir().unwrap();
    let marker = fixture.path().join("profile-path");
    let script = fixture.path().join("fake-chromium");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s' \"${{1#--user-data-dir=}}\" > '{}'\nexec sleep 30\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (parent_pipe, keep_open) = io::pipe().unwrap();
    let thread = std::thread::spawn(move || {
        supervise(
            &Browser::Chromium(script),
            "127.0.0.1:12345".parse().unwrap(),
            &url(),
            &parent_pipe,
        )
        .unwrap();
    });
    let deadline = Instant::now() + std::time::Duration::from_secs(2);
    let profile = loop {
        if let Ok(profile) = std::fs::read_to_string(&marker)
            && !profile.is_empty()
        {
            break profile;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(Path::new(&profile).is_dir());
    drop(keep_open);
    thread.join().unwrap();
    assert!(!Path::new(&profile).exists());
}
