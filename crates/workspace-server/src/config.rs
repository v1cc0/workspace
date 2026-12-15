use std::{
    env,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, ErrorKind, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::StartupResult;

const DEFAULT_LISTEN: &str = "127.0.0.1:8789";
const DEFAULT_CONFIG: &str = r#"# Workspace server. Restart the server after editing this file.
# WORKSPACE_LISTEN and WORKSPACE_PUBLIC_ORIGIN override these settings.
listen = "127.0.0.1:8789"

# Set this for an HTTPS reverse proxy. The default uses the listen address.
# public_origin = "https://workspace.example.org"

# Enable remote browsing by configuring the QUIC listener and its TLS certificate.
# [tunnel]
# listen = "0.0.0.0:4433"
# xray_listen = "127.0.0.1:4434" # Optional TLS stream listener; must be loopback.
# endpoint = "workspace.example.org:4433"
# server_name = "workspace.example.org"
# certificate = "fullchain.pem"
# private_key = "privkey.pem"
# trust_certificate = "origin-ca.pem"
# he_router_config = "/data/he-router/config.toml"

# See the server README for [model.assistant] and [model.image].
"#;

#[derive(Deserialize)]
pub(crate) struct Config {
    listen: Option<String>,
    public_origin: Option<String>,
    pub(crate) tunnel: Option<crate::tunnel::Settings>,
    pub(crate) model: Option<crate::model::Settings>,
}

#[derive(Default)]
pub(crate) struct Storage {
    pub io: turso::IoBackend,
    pub multiprocess_wal: bool,
    pub encryption: Option<turso::EncryptionOpts>,
}

impl Storage {
    pub fn load() -> StartupResult<Self> {
        let io = match setting("WORKSPACE_DB_IO")?.as_deref() {
            None | Some("syscall") => turso::IoBackend::Syscall,
            Some("io_uring") if cfg!(target_os = "linux") => turso::IoBackend::IoUring,
            Some("iocp") if cfg!(target_os = "windows") => turso::IoBackend::IOCP,
            _ => {
                return Err(
                    "WORKSPACE_DB_IO must be syscall, io_uring (Linux), or iocp (Windows)".into(),
                );
            }
        };
        let encryption = env::var_os("WORKSPACE_DB_KEY_FILE")
            .map(|file| -> StartupResult<_> {
                let text = fs::read_to_string(file)?;
                let key = text.trim();
                if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return Err(
                        "WORKSPACE_DB_KEY_FILE must contain a 64-digit hexadecimal key".into(),
                    );
                }
                Ok(turso::EncryptionOpts {
                    cipher: "aegis256".into(),
                    hexkey: key.into(),
                })
            })
            .transpose()?;
        let multiprocess_wal = match setting("WORKSPACE_DB_MULTIPROCESS_WAL")?.as_deref() {
            None | Some("0") => false,
            Some("1") if cfg!(target_os = "windows") && !matches!(io, turso::IoBackend::IOCP) => {
                return Err("Multiprocess WAL on Windows requires WORKSPACE_DB_IO=iocp".into());
            }
            Some("1") if cfg!(all(any(unix, windows), target_pointer_width = "64")) => true,
            Some("1") => return Err("Multiprocess WAL requires 64-bit Unix or Windows".into()),
            _ => return Err("WORKSPACE_DB_MULTIPROCESS_WAL must be 0 or 1".into()),
        };
        Ok(Self {
            io,
            multiprocess_wal,
            encryption,
        })
    }
}

pub(crate) fn server_dir() -> StartupResult<PathBuf> {
    let home = env::home_dir().ok_or("Cannot locate the Workspace server home directory")?;
    let dir = home.join(".workspace-server");
    let legacy = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
        .join("workspace/server");
    if !dir.join("config.toml").try_exists()? && legacy.try_exists()? {
        return Err(format!(
            "Stop the old Workspace server and move {} to {} before starting",
            legacy.display(),
            dir.display()
        )
        .into());
    }
    Ok(dir)
}

impl Config {
    pub(crate) fn load(dir: &Path) -> StartupResult<Self> {
        let path = dir.join("config.toml");
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let mut builder = DirBuilder::new();
                builder.recursive(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                builder.create(dir)?;
                let mut file = tempfile::NamedTempFile::new_in(dir)?;
                file.write_all(DEFAULT_CONFIG.as_bytes())?;
                match file.persist_noclobber(&path) {
                    Ok(_) => DEFAULT_CONFIG.into(),
                    Err(err) if err.error.kind() == ErrorKind::AlreadyExists => {
                        fs::read_to_string(&path)?
                    }
                    Err(err) => return Err(err.error.into()),
                }
            }
            Err(err) => return Err(err.into()),
        };
        toml::from_str(&contents).map_err(|_| format!("Invalid TOML in {}", path.display()).into())
    }

    pub(crate) fn listen(&self) -> StartupResult<SocketAddr> {
        let address: SocketAddr = setting("WORKSPACE_LISTEN")?
            .or_else(|| self.listen.clone())
            .unwrap_or_else(|| DEFAULT_LISTEN.into())
            .parse()
            .map_err(|_| "Invalid listen address in config.toml or WORKSPACE_LISTEN")?;
        if !address.ip().is_loopback() {
            return Err("The Workspace login server must listen on a loopback address".into());
        }
        Ok(address)
    }

    pub(crate) fn public_origin(&self, listen: SocketAddr) -> StartupResult<String> {
        Ok(setting("WORKSPACE_PUBLIC_ORIGIN")?
            .or_else(|| self.public_origin.clone())
            .unwrap_or_else(|| format!("http://{listen}")))
    }
}

pub(crate) fn setting(name: &str) -> StartupResult<Option<String>> {
    match env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(_) => Err(format!("{name} must be valid UTF-8").into()),
    }
}

pub(crate) fn create_default_db(path: &Path) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => Ok(()),
        Err(err)
            if err.kind() == ErrorKind::AlreadyExists && path.symlink_metadata()?.is_file() =>
        {
            Ok(())
        }
        Err(err) => Err(err),
    }
}
