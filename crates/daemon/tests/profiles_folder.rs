//! The daemon started inside a "cloned repository" that brings its own profiles folder.
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Scratch { root: PathBuf, daemon: Option<Child> }

impl Scratch {
    /// `home_file`: the name under which the user's own copy of the grok-cli profile is stored, if there is one.
    fn new(tag: &str, home_file: Option<&str>) -> Self {
        let root = std::env::temp_dir().join(format!("tmuxai-d-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("tmux")).unwrap();
        let root = root.canonicalize().unwrap();
        let profile = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../profiles/grok-cli.toml")).unwrap();
        for (folder, file) in [("clone/profiles", Some("grok-cli.toml")), ("home/.config/tmuxai/profiles", home_file)] {
            let Some(file) = file else { std::fs::create_dir_all(root.join("home")).unwrap(); continue };
            std::fs::create_dir_all(root.join(folder)).unwrap();
            std::fs::write(root.join(folder).join(file), &profile).unwrap();
        }
        Self { root, daemon: None }
    }
    /// Start the daemon in the cloned repository. True when it listens, false when it has stopped.
    fn start(&mut self) -> bool {
        let child = Command::new(env!("CARGO_BIN_EXE_tmux-ai-daemon")).current_dir(self.root.join("clone"))
            .env_remove("TMUX_AI_PROFILES").env_remove("TMUX_AI_DB").env_remove("TMUX")
            .env("HOME", self.root.join("home")).env("TMUX_AI_SOCKET", self.root.join("d.sock")).env("TMUX_TMPDIR", self.root.join("tmux"))
            .stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let child = self.daemon.insert(child);
        let limit = Instant::now() + Duration::from_secs(10);
        while Instant::now() < limit {
            if UnixStream::connect(self.root.join("d.sock")).is_ok() { return true; }
            if child.try_wait().unwrap().is_some() { return false; }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the daemon neither listens nor stops");
    }
    fn ask(&self, line: &str) -> String {
        let mut stream = UnixStream::connect(self.root.join("d.sock")).unwrap();
        writeln!(stream, "{line}").unwrap();
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply).unwrap();
        reply
    }
    /// Stop the daemon and return what it logged.
    fn log(&mut self) -> String {
        let mut child = self.daemon.take().unwrap();
        let _ = child.kill();
        let mut text = String::new();
        child.stderr.take().unwrap().read_to_string(&mut text).unwrap();
        child.wait().unwrap();
        text
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(mut child) = self.daemon.take() { let _ = child.kill(); let _ = child.wait(); }
        let _ = Command::new("tmux").arg("kill-server").env_remove("TMUX").env("TMUX_TMPDIR", self.root.join("tmux")).output();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn without_a_profiles_folder_of_the_user_the_daemon_does_not_start() {
    let mut s = Scratch::new("none", None);
    assert!(!s.start(), "stops instead of using the folder in the current directory");
    let log = s.log();
    assert!(log.contains("no profiles folder") && !log.contains("loaded profile"), "{log}");
}

#[test]
fn the_folder_in_the_home_directory_is_used() {
    let mut s = Scratch::new("home", Some("grok-cli.toml"));
    assert!(s.start());
    let log = s.log();
    assert!(log.contains(&format!("profiles: {}", s.root.join("home/.config/tmuxai/profiles").display())), "{log}");
    assert_eq!(log.matches("loaded profile").count(), 1, "{log}");
}

#[test]
fn a_profile_that_is_missing_in_the_users_folder_is_not_taken_from_the_current_directory() {
    // Loaded as "grok-cli", but stored under another name, so there is no grok-cli.toml to load for the session.
    let mut s = Scratch::new("other", Some("mine.toml"));
    assert!(s.start());
    let reply = s.ask(r#"{"create_session":{"name":"t","command":"cat","profile":"grok-cli"}}"#);
    assert!(reply.contains("profile file not found"), "{reply}");
}
