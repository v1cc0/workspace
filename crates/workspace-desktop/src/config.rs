use std::{
    env, fs,
    io::{self, ErrorKind, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::session::Error;

const EXAMPLE_NAME: &str = "config.toml.example";
const EXAMPLE: &str = include_str!("../config.toml.example");
const DEFAULT_ORIGIN: &str = "http://127.0.0.1:8789";

fn config_dir() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::home_dir().map(|home| home.join(".config")))
        .map(|root| root.join("workspace"))
}

/// Creates the desktop configuration example if its path is unused.
pub fn write_example() -> io::Result<()> {
    let dir = config_dir()
        .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "no user configuration directory"))?;
    write_example_in(&dir)
}

fn write_example_in(dir: &Path) -> io::Result<()> {
    let path = dir.join(EXAMPLE_NAME);
    match path.symlink_metadata() {
        Ok(_) => return Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }

    fs::create_dir_all(dir)?;
    let mut example = tempfile::NamedTempFile::new_in(dir)?;
    example.write_all(EXAMPLE.as_bytes())?;
    match example.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(err) if err.error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(err.error),
    }
}

#[derive(Default, Deserialize)]
struct Config {
    public_origin: Option<String>,
    #[cfg(target_os = "linux")]
    tunnel_certificate: Option<PathBuf>,
}

#[cfg(target_os = "linux")]
pub(crate) fn tunnel_certificate() -> Result<Option<PathBuf>, Error> {
    let Some(dir) = config_dir() else {
        return Ok(None);
    };
    let desktop: Config = read_config(&dir.join("config.toml"))?;
    Ok(desktop.tunnel_certificate.map(|path| dir.join(path)))
}

pub(crate) fn public_origin() -> Result<String, Error> {
    match env::var("WORKSPACE_PUBLIC_ORIGIN") {
        Ok(origin) => Ok(origin),
        Err(env::VarError::NotPresent) => match config_dir() {
            Some(dir) => read_origin(&dir),
            None => Ok(DEFAULT_ORIGIN.into()),
        },
        Err(_) => Err(Error::Configuration),
    }
}

#[derive(Default, Deserialize)]
struct ServerConfig {
    public_origin: Option<String>,
    listen: Option<SocketAddr>,
}

fn read_origin(dir: &Path) -> Result<String, Error> {
    let desktop: Config = read_config(&dir.join("config.toml"))?;
    if let Some(origin) = desktop.public_origin {
        return Ok(origin);
    }
    let server: ServerConfig = read_config(&dir.join("server/config.toml"))?;
    Ok(server.public_origin.unwrap_or_else(|| {
        server.listen.map_or_else(
            || DEFAULT_ORIGIN.into(),
            |listen| format!("http://{listen}"),
        )
    }))
}

fn read_config<T: Default + serde::de::DeserializeOwned>(path: &Path) -> Result<T, Error> {
    match fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|_| Error::Configuration),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(T::default()),
        Err(_) => Err(Error::Configuration),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_example_once_and_preserves_config() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("workspace");
        let example = dir.join(EXAMPLE_NAME);
        let config = dir.join("config.toml");

        write_example_in(&dir)?;
        assert_eq!(fs::read_to_string(&example)?, EXAMPLE);
        assert!(!config.exists());
        assert_eq!(
            toml::from_str::<Config>(EXAMPLE)
                .unwrap()
                .public_origin
                .as_deref(),
            Some(DEFAULT_ORIGIN)
        );

        fs::write(&example, "# edited example\n")?;
        fs::write(&config, "# personal settings\n")?;
        write_example_in(&dir)?;
        assert_eq!(fs::read_to_string(&example)?, "# edited example\n");
        assert_eq!(fs::read_to_string(&config)?, "# personal settings\n");
        Ok(())
    }

    #[test]
    fn reads_current_setting_and_accepts_legacy_keys() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let config = temp.path().join("config.toml");
        assert_eq!(read_origin(temp.path()).unwrap(), DEFAULT_ORIGIN);
        fs::write(&config, "legacy = true\n")?;
        let server_dir = temp.path().join("server");
        fs::create_dir(&server_dir)?;
        let server_config = server_dir.join("config.toml");
        fs::write(&server_config, "listen = \"127.0.0.1:8790\"\n")?;
        assert_eq!(read_origin(temp.path()).unwrap(), "http://127.0.0.1:8790");
        fs::write(
            &server_config,
            "public_origin = \"https://server.example.org\"\n",
        )?;
        assert_eq!(
            read_origin(temp.path()).unwrap(),
            "https://server.example.org"
        );
        fs::write(
            &config,
            "public_origin = \"https://workspace.example.org\"\n",
        )?;
        assert_eq!(
            read_origin(temp.path()).unwrap(),
            "https://workspace.example.org"
        );
        fs::write(&config, "public_origin = 123\n")?;
        assert_eq!(read_origin(temp.path()), Err(Error::Configuration));
        Ok(())
    }
}
