#![cfg(target_os = "linux")]

use std::{path::Path, process::Command};

const PROXY_SOCKET: &str = "/run/workspace-proxy.sock";
const WEB: &str = "/workspace-web";

pub(super) fn command(executable: &Path, socket: &Path) -> Command {
    let mut command = Command::new("/usr/bin/bwrap");
    command.args([
        "--unshare-user",
        "--disable-userns",
        "--unshare-net",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
        "--cap-drop",
        "ALL",
        "--new-session",
        "--die-with-parent",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--perms",
        "0700",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/run",
        "--chdir",
        "/",
        "--clearenv",
        "--setenv",
        "WORKSPACE_SERVO_CLOUD",
        "1",
        "--setenv",
        "XDG_RUNTIME_DIR",
        "/tmp",
        "--setenv",
        "XDG_CACHE_HOME",
        "/tmp/cache",
    ]);
    // Runtime paths vary by distribution. Mesa loads its software driver at runtime.
    for path in [
        "/lib",
        "/lib64",
        "/usr/lib",
        "/usr/lib64",
        "/etc/ld.so.cache",
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/ssl/cert.pem",
        "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
        "/etc/fonts",
        "/usr/share/fonts",
        "/usr/share/fontconfig",
        "/usr/share/glvnd/egl_vendor.d",
        "/usr/share/drirc.d",
    ] {
        command.args(["--ro-bind-try", path, path]);
    }
    command
        .arg("--ro-bind")
        .arg(executable)
        .arg(WEB)
        .arg("--ro-bind")
        .arg(socket)
        .arg(PROXY_SOCKET)
        .args(["--", WEB]);
    command
}

pub(super) struct Sandbox(tempfile::TempDir);

impl Sandbox {
    pub(super) fn new() -> std::io::Result<(Self, Listener)> {
        let dir = tempfile::tempdir()?;
        let socket = std::os::unix::net::UnixListener::bind(dir.path().join("proxy.sock"))?;
        socket.set_nonblocking(true)?;
        Ok((Self(dir), Listener(socket)))
    }

    pub(super) fn launch(
        &self,
        executable: &Path,
        input: std::io::PipeReader,
        output: std::io::PipeWriter,
    ) -> std::io::Result<Child> {
        command(executable, &self.0.path().join("proxy.sock"))
            .stdin(input)
            .stdout(output)
            .spawn()
            .map(Child)
    }
}

pub(super) struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) struct Listener(std::os::unix::net::UnixListener);

impl Listener {
    pub(super) fn bind(self) -> std::io::Result<tokio::net::UnixListener> {
        tokio::net::UnixListener::from_std(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env,
        ffi::OsStr,
        fs,
        io::{Read, Write},
        os::unix::net::{UnixListener, UnixStream},
    };

    #[test]
    fn command_requires_namespace_and_private_socket() {
        let executable = Path::new("/outside path/workspace-web");
        let socket = Path::new("/outside path/proxy.sock");
        let command = command(executable, socket);
        assert_eq!(command.get_program(), "/usr/bin/bwrap");
        let args: Vec<_> = command.get_args().collect();
        assert!(args.contains(&OsStr::new("--unshare-net")));
        assert!(args.contains(&OsStr::new("--unshare-pid")));
        assert!(args.contains(&OsStr::new("--die-with-parent")));
        assert!(args.contains(&OsStr::new("--clearenv")));
        assert!(args.ends_with(&[
            OsStr::new("--ro-bind"),
            executable.as_os_str(),
            OsStr::new("/workspace-web"),
            OsStr::new("--ro-bind"),
            socket.as_os_str(),
            OsStr::new(PROXY_SOCKET),
            OsStr::new("--"),
            OsStr::new("/workspace-web"),
        ]));
    }

    #[test]
    #[ignore = "requires bubblewrap and unprivileged user namespaces"]
    fn command_exposes_proxy_on_isolated_loopback() {
        let executable = env::current_exe().unwrap();
        if executable == Path::new(WEB) {
            assert_eq!(env::var("WORKSPACE_SERVO_CLOUD").as_deref(), Ok("1"));
            assert!(env::var_os("WORKSPACE_ISOLATION_TEST_HOST_ENV").is_none());
            assert!(!Path::new("/home").exists());
            assert_eq!(fs::read_dir("/run").unwrap().count(), 1);
            let devices = fs::read_to_string("/proc/net/dev").unwrap();
            let names: Vec<_> = devices
                .lines()
                .skip(2)
                .filter_map(|line| line.split_once(':'))
                .map(|(name, _)| name.trim())
                .collect();
            assert_eq!(names, ["lo"]);
            let namespace = fs::read_link("/proc/self/ns/net").unwrap();
            UnixStream::connect(PROXY_SOCKET)
                .unwrap()
                .write_all(namespace.as_os_str().as_encoded_bytes())
                .unwrap();
            return;
        }

        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("proxy.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let test_name = concat!(
            module_path!(),
            "::command_exposes_proxy_on_isolated_loopback"
        );
        let (_, test_name) = test_name.split_once("::").unwrap();
        let output = command(&executable, &socket)
            .env("WORKSPACE_ISOLATION_TEST_HOST_ENV", "host")
            .args(["--ignored", "--exact", test_name])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let mut namespace = Vec::new();
        listener
            .accept()
            .unwrap()
            .0
            .read_to_end(&mut namespace)
            .unwrap();
        assert!(namespace.starts_with(b"net:["));
        let host_namespace = fs::read_link("/proc/self/ns/net").unwrap();
        assert_ne!(namespace, host_namespace.as_os_str().as_encoded_bytes());
    }
}
