use std::{
    env, fs,
    io::{self, ErrorKind, Write},
    net::SocketAddr,
    ops::RangeInclusive,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::{atomic_file, session::Error};

const EXAMPLE_NAME: &str = "config.toml.example";
const CONFIG_NAME: &str = "config.toml";
const EXAMPLE: &str = include_str!("../config.toml.example");
const DEFAULT_ORIGIN: &str = "http://127.0.0.1:8789";
pub(crate) const DEFAULT_WINDOW_SCALE: i32 = 100;
pub(crate) const WINDOW_SCALE_RANGE: RangeInclusive<i32> = 80..=200;

pub(crate) fn config_dir() -> Option<PathBuf> {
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

pub(crate) fn window_scale() -> i32 {
    config_dir().map_or(DEFAULT_WINDOW_SCALE, |dir| read_window_scale(&dir))
}

fn read_window_scale(dir: &Path) -> i32 {
    read_config::<toml::Table>(&dir.join(CONFIG_NAME))
        .ok()
        .and_then(|config| config.get("window_scale")?.as_integer()?.try_into().ok())
        .filter(|scale| WINDOW_SCALE_RANGE.contains(scale))
        .unwrap_or(DEFAULT_WINDOW_SCALE)
}

pub(crate) fn save_window_scale(scale: i32) -> io::Result<()> {
    let dir = config_dir()
        .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "no user configuration directory"))?;
    save_window_scale_in(&dir, scale)
}

fn save_window_scale_in(dir: &Path, scale: i32) -> io::Result<()> {
    let path = dir.join(CONFIG_NAME);
    let (path, previous) = match path.symlink_metadata() {
        Ok(_) => {
            let path = path.canonicalize()?;
            let text = atomic_file::read(&path)?;
            (path, Some(text))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            fs::create_dir_all(dir)?;
            (path, None)
        }
        Err(error) => return Err(error),
    };
    let mut document = previous
        .as_deref()
        .unwrap_or_default()
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| io::Error::new(ErrorKind::InvalidData, "invalid config.toml"))?;
    let mut value = toml_edit::Value::from(i64::from(scale));
    if let Some(item) = document.get("window_scale") {
        let existing = item.as_value().filter(|value| !value.is_inline_table());
        let Some(existing) = existing else {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "window_scale is a table",
            ));
        };
        *value.decor_mut() = existing.decor().clone();
    }
    document["window_scale"] = toml_edit::Item::Value(value);
    atomic_file::save(&path, &document.to_string(), previous.as_deref())
}

#[derive(Default, Deserialize)]
struct Config {
    public_origin: Option<String>,
    tunnel_certificate: Option<PathBuf>,
}

pub(crate) fn tunnel_certificate() -> Result<Option<PathBuf>, Error> {
    let Some(dir) = config_dir() else {
        return Ok(None);
    };
    let desktop: Config = read_config(&dir.join(CONFIG_NAME))?;
    Ok(desktop.tunnel_certificate.map(|path| dir.join(path)))
}

pub(crate) fn public_origin() -> Result<String, Error> {
    match env::var("WORKSPACE_PUBLIC_ORIGIN") {
        Ok(origin) => Ok(origin),
        Err(env::VarError::NotPresent) => match config_dir() {
            Some(dir) => read_origin(&dir, env::home_dir().as_deref()),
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

fn read_origin(dir: &Path, home: Option<&Path>) -> Result<String, Error> {
    let desktop: Config = read_config(&dir.join(CONFIG_NAME))?;
    if let Some(origin) = desktop.public_origin {
        return Ok(origin);
    }
    let current = home.map(|home| home.join(".workspace-server/config.toml"));
    let path = match current {
        Some(path) if path.try_exists().map_err(|_| Error::Configuration)? => path,
        _ => dir.join("server/config.toml"),
    };
    let server: ServerConfig = read_config(&path)?;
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
    fn window_scale_creates_config_and_preserves_existing_toml() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("workspace");
        let path = dir.join(CONFIG_NAME);
        assert_eq!(read_window_scale(&dir), 100);
        save_window_scale_in(&dir, 130)?;
        assert_eq!(read_window_scale(&dir), 130);

        let config = "# My settings\npublic_origin = \"http://127.0.0.1:8790\" # login\nwindow_scale  = 130 # zoom\n\n[other]\nlegacy = true\n";
        let without_scale = config.replace("window_scale  = 130 # zoom\n", "");
        fs::write(&path, &without_scale)?;
        save_window_scale_in(&dir, 200)?;
        assert_eq!(read_window_scale(&dir), 200);
        assert_eq!(
            fs::read_to_string(&path)?.replace("window_scale = 200\n", ""),
            without_scale
        );

        fs::write(&path, config)?;
        save_window_scale_in(&dir, 100)?;
        assert_eq!(read_window_scale(&dir), 100);
        assert_eq!(fs::read_to_string(&path)?, config.replace("130", "100"));
        assert_eq!(read_origin(&dir, None).unwrap(), "http://127.0.0.1:8790");
        Ok(())
    }

    #[test]
    fn window_scale_falls_back_and_keeps_malformed_config() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let path = dir.join(CONFIG_NAME);
        for value in ["\"130\"", "130.0", "79", "201", "9223372036854775807"] {
            fs::write(&path, format!("window_scale = {value}\n"))?;
            assert_eq!(read_window_scale(dir), 100);
            assert_eq!(read_origin(dir, None).unwrap(), DEFAULT_ORIGIN);
        }
        for config in ["[incomplete\n", "[window_scale]\ncustom = 1\n"] {
            fs::write(&path, config)?;
            assert_eq!(read_window_scale(dir), 100);
            assert_eq!(
                save_window_scale_in(dir, 140).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
            assert_eq!(fs::read_to_string(&path)?, config);
        }
        Ok(())
    }

    #[test]
    fn reads_current_setting_and_accepts_legacy_keys() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let config = dir.join("config.toml");
        assert_eq!(read_origin(dir, Some(dir)).unwrap(), DEFAULT_ORIGIN);
        fs::write(&config, "legacy = true\n")?;
        let server_dir = dir.join("server");
        fs::create_dir(&server_dir)?;
        let server_config = server_dir.join("config.toml");
        fs::write(&server_config, "listen = \"127.0.0.1:8790\"\n")?;
        assert_eq!(
            read_origin(dir, Some(dir)).unwrap(),
            "http://127.0.0.1:8790"
        );
        let current_server_dir = dir.join(".workspace-server");
        fs::create_dir(&current_server_dir)?;
        fs::write(
            current_server_dir.join("config.toml"),
            "public_origin = \"https://server.example.org\"\n",
        )?;
        assert_eq!(
            read_origin(dir, Some(dir)).unwrap(),
            "https://server.example.org"
        );
        fs::write(
            &config,
            "public_origin = \"https://workspace.example.org\"\n",
        )?;
        assert_eq!(
            read_origin(dir, Some(dir)).unwrap(),
            "https://workspace.example.org"
        );
        fs::write(&config, "public_origin = 123\n")?;
        assert_eq!(read_origin(dir, Some(dir)), Err(Error::Configuration));
        Ok(())
    }
}
