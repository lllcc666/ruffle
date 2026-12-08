use chrono::Utc;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::str::FromStr;

const DEFAULT_MAX_LOG_BYTES: u64 = 16 * 1024 * 1024;

fn max_log_bytes(value: Option<&OsStr>) -> u64 {
    value
        .and_then(OsStr::to_str)
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_MAX_LOG_BYTES)
}

fn rotate_log_with_limit(path: &Path, max_bytes: u64) {
    if max_bytes == 0 || !std::fs::metadata(path).is_ok_and(|metadata| metadata.len() > max_bytes) {
        return;
    }

    let mut backup = path.as_os_str().to_os_string();
    backup.push(".1");
    let _ = std::fs::rename(path, backup);
}

pub fn rotate_log(path: &Path) {
    let value = std::env::var_os("MOLEHERO_MAX_LOG_BYTES");
    rotate_log_with_limit(path, max_log_bytes(value.as_deref()));
}

#[cfg(test)]
mod rotation_tests {
    use super::*;
    use std::fs;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "molehero-log-rotation-{}-{name}",
                std::process::id()
            ));
            fs::create_dir(&path).expect("create log rotation fixture");
            Self(path)
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn oversized_log_replaces_previous_backup() {
        let dir = TestDirectory::new("oversized");
        let path = dir.0.join("ruffle.log");
        let backup = dir.0.join("ruffle.log.1");
        fs::write(&path, b"12345").unwrap();
        fs::write(&backup, b"old").unwrap();

        rotate_log_with_limit(&path, 4);

        assert!(!path.exists());
        assert_eq!(fs::read(backup).unwrap(), b"12345");
    }

    #[test]
    fn log_at_limit_is_preserved() {
        let dir = TestDirectory::new("at-limit");
        let path = dir.0.join("ruffle.log");
        fs::write(&path, b"1234").unwrap();

        rotate_log_with_limit(&path, 4);

        assert_eq!(fs::read(path).unwrap(), b"1234");
        assert!(!dir.0.join("ruffle.log.1").exists());
    }

    #[test]
    fn zero_environment_limit_disables_rotation() {
        let dir = TestDirectory::new("disabled");
        let path = dir.0.join("ruffle.log");
        fs::write(&path, b"12345").unwrap();

        rotate_log_with_limit(&path, max_log_bytes(Some(OsStr::new("0"))));

        assert_eq!(fs::read(path).unwrap(), b"12345");
        assert!(!dir.0.join("ruffle.log.1").exists());
    }
}

#[derive(Copy, Clone, Hash, Eq, PartialEq, Debug, Default)]
pub enum FilenamePattern {
    #[default]
    SingleFile,
    WithTimestamp,
}

impl FromStr for FilenamePattern {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "single_file" => Ok(FilenamePattern::SingleFile),
            "with_timestamp" => Ok(FilenamePattern::WithTimestamp),
            _ => Err(()),
        }
    }
}

impl FilenamePattern {
    pub fn create_path(self, directory: &Path) -> PathBuf {
        match self {
            FilenamePattern::SingleFile => directory.join("ruffle.log"),
            FilenamePattern::WithTimestamp => {
                directory.join(Utc::now().format("ruffle_%F_%H-%M-%S.log").to_string())
            }
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            FilenamePattern::SingleFile => "single_file",
            FilenamePattern::WithTimestamp => "with_timestamp",
        }
    }
}
