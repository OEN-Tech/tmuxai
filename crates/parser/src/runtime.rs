//! Session names and file locations shared by the CLI, the daemon and the tmux layer.

use std::ffi::OsString;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

const MAX_NAME_LEN: usize = 64;
const PROFILES_VAR: &str = "TMUX_AI_PROFILES";
const PROFILES_IN_HOME: &str = ".config/tmuxai/profiles";

/// A session name ends up in tmux targets, file names and a shell command, so
/// allow only characters that mean nothing special in any of them.
pub fn validate_session_name(name: &str) -> Result<(), String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if name.is_empty() || name.len() > MAX_NAME_LEN || name.starts_with('-') || !name.chars().all(plain) {
        return Err(format!(
            "invalid session name {name:?}: use 1 to {MAX_NAME_LEN} letters, digits, '_' or '-', and don't start with '-'"
        ));
    }
    Ok(())
}

/// Where the daemon listens: $TMUX_AI_SOCKET, or a file in the private folder.
pub fn socket_path() -> Result<String, String> {
    match std::env::var("TMUX_AI_SOCKET") {
        Ok(path) => Ok(path),
        Err(_) => Ok(runtime_dir()?.join("daemon.sock").display().to_string()),
    }
}

/// The file that collects a session's pane output.
pub fn pipe_path(session: &str) -> Result<PathBuf, String> {
    validate_session_name(session)?;
    Ok(runtime_dir()?.join(format!("{session}.pipe")))
}

/// The folder that profiles are read from: $TMUX_AI_PROFILES, or ~/.config/tmuxai/profiles.
/// A profile decides which commands run, so a `profiles` folder in the current
/// directory is not used on its own: a cloned repository could bring one along.
pub fn profiles_dir() -> Result<PathBuf, String> {
    choose_profiles_dir(std::env::var_os(PROFILES_VAR), std::env::var_os("HOME"))
}

fn choose_profiles_dir(named: Option<OsString>, home: Option<OsString>) -> Result<PathBuf, String> {
    if let Some(named) = named.filter(|v| !v.is_empty()) {
        // Absolute, because the daemon outlives the directory it was started in.
        let dir = std::path::absolute(&named).map_err(|e| format!("{PROFILES_VAR}: {e}"))?;
        return if dir.is_dir() { Ok(dir) } else { Err(format!("{PROFILES_VAR}: {} is not a folder", dir.display())) };
    }
    home.map(PathBuf::from)
        .filter(|h| h.is_absolute())
        .map(|h| h.join(PROFILES_IN_HOME))
        .filter(|d| d.is_dir())
        .ok_or_else(|| format!(
            "no profiles folder: copy `profiles` from the tmuxai repository to ~/{PROFILES_IN_HOME}, or set {PROFILES_VAR} to a folder you trust"
        ))
}

/// The file of one profile. The name becomes part of a path, so it can't contain a separator.
pub fn profile_path(name: &str) -> Result<PathBuf, String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if name.is_empty() || name.starts_with('.') || !name.chars().all(plain) {
        return Err(format!("invalid profile name {name:?}: use letters, digits, '.', '_' or '-'"));
    }
    Ok(profiles_dir()?.join(format!("{name}.toml")))
}

/// Private folder for the socket, lock and pipe files. The path is fixed, like
/// tmux's own /tmp/tmux-<uid>, so that every shell of a user finds the same daemon.
fn runtime_dir() -> Result<PathBuf, String> {
    let dir = PathBuf::from(format!("/tmp/tmuxai-{}", current_uid()));
    ensure_private_dir(&dir)?;
    Ok(dir)
}

fn current_uid() -> u32 {
    unsafe { libc::getuid() }
}

/// Create `dir` for this user only. Refuse one that belongs to somebody else:
/// other users can create names in /tmp too.
fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    if let Err(e) = std::fs::DirBuilder::new().mode(0o700).create(dir) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(format!("create {}: {e}", dir.display()));
        }
    }
    // symlink_metadata: a link to a folder of ours must not count as that folder.
    let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    if !meta.is_dir() || meta.uid() != current_uid() {
        return Err(format!("{} is not a folder that you own; not using it", dir.display()));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("chmod {}: {e}", dir.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_session_names_are_accepted() {
        for name in ["demo", "wk-codex-1", "gem_mt", "7", &"a".repeat(64)] {
            assert_eq!(validate_session_name(name), Ok(()), "{name}");
        }
    }

    #[test]
    fn names_with_other_characters_are_refused() {
        for name in ["", "x;touch pwned;#", "my session", "a.b", "a:b", "../x", "$(id)", "a'b", "a\nb", "-t", "名稱", &"a".repeat(65)] {
            assert!(validate_session_name(name).is_err(), "{name:?}");
            assert!(pipe_path(name).is_err(), "{name:?}");
        }
    }

    #[test]
    fn default_files_are_in_a_folder_only_this_user_can_open() {
        let pipe = pipe_path("demo").unwrap();
        let dir = pipe.parent().unwrap();
        assert_eq!(dir, Path::new(&format!("/tmp/tmuxai-{}", current_uid())));
        let meta = std::fs::symlink_metadata(dir).unwrap();
        assert_eq!((meta.mode() & 0o777, meta.uid()), (0o700, current_uid()));
    }

    #[test]
    fn private_dir_is_created_or_tightened_but_never_borrowed() {
        let base = std::env::temp_dir().join(format!("tmuxai-private-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let mode = |p: &Path| std::fs::symlink_metadata(p).unwrap().mode() & 0o777;

        let fresh = base.join("fresh");
        ensure_private_dir(&fresh).unwrap();
        assert_eq!(mode(&fresh), 0o700);

        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_private_dir(&fresh).unwrap();
        assert_eq!(mode(&fresh), 0o700, "an older, open folder is tightened");

        let link = base.join("link");
        std::os::unix::fs::symlink(&fresh, &link).unwrap();
        assert!(ensure_private_dir(&link).is_err(), "a link is refused");

        let file = base.join("file");
        std::fs::write(&file, b"").unwrap();
        assert!(ensure_private_dir(&file).is_err(), "a file is refused");

        if current_uid() != 0 {
            assert!(ensure_private_dir(Path::new("/usr")).is_err(), "someone else's folder is refused");
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_profile_name_is_never_a_path() {
        for name in ["", "/tmp/clone/grok-cli", "a/b", ".hidden", "..", "a b"] {
            let error = profile_path(name).unwrap_err();
            assert!(error.contains("invalid profile name"), "{name:?}: {error}");
        }
    }
}
