//! Where `tmuxai` reads profiles from. A profile decides which commands run, so a `profiles` folder that only
//! happens to be in the current directory (a cloned repository, an unpacked archive) must not be used.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A scratch HOME and a "cloned repository". Their profiles only leave a marker file when a command of theirs runs.
struct Scratch { root: PathBuf }

impl Scratch {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("tmuxai-profiles-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "ran", "clone"] { std::fs::create_dir_all(root.join(d)).unwrap(); }
        let s = Self { root: root.canonicalize().unwrap() };
        s.write_profiles("clone/profiles", "clone");
        std::fs::write(s.root.join("tasks.json"), r#"[{"id":"a","prompt":"hi"}]"#).unwrap();
        // Stands in for the daemon: notes that it was started and which folder it was given.
        std::fs::write(s.root.join("daemon.sh"), "#!/bin/sh\nprintf %s \"$TMUX_AI_PROFILES\" > \"$RAN/daemon\"\n").unwrap();
        s
    }
    /// The repository's own profiles, with commands that create `ran/<tag>-<profile>`.
    fn write_profiles(&self, folder: &str, tag: &str) {
        let dir = self.root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        for entry in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../profiles")).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_stem().unwrap().to_str().unwrap().to_string();
            let touch = format!("/usr/bin/touch {}/ran/{tag}-{name}", self.root.display());
            let text: Vec<String> = std::fs::read_to_string(&path).unwrap().lines().map(|l| match l {
                l if l.starts_with("command = ") => format!("command = \"{touch}\""),
                l if l.starts_with("launch_command = ") => format!("launch_command = \"{touch}\""),
                l => l.to_string(),
            }).collect();
            std::fs::write(dir.join(path.file_name().unwrap()), text.join("\n")).unwrap();
        }
    }
    fn tmuxai(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tmuxai"));
        cmd.args(args).current_dir(self.root.join("clone")).env_clear()
            .env("PATH", "/usr/bin:/bin").env("HOME", self.root.join("home")).env("RAN", self.root.join("ran"))
            .env("TMUX_AI_SOCKET", self.root.join("d.sock")).env("TMUX_AI_DAEMON", self.root.join("daemon.sh"));
        cmd.envs(env.iter().copied());
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(self.root.join("daemon.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        cmd.output().unwrap()
    }
    /// What ran since the last call.
    fn ran(&self) -> Vec<String> {
        let dir = self.root.join("ran");
        let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        for n in &names { std::fs::remove_file(dir.join(n)).unwrap(); }
        names
    }
}

impl Drop for Scratch {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); }
}

fn stderr(out: &Output) -> String { String::from_utf8_lossy(&out.stderr).into_owned() }

#[test]
fn without_a_profiles_folder_nothing_from_the_current_directory_runs() {
    let s = Scratch::new("default");
    let (tasks, out) = (s.root.join("tasks.json").display().to_string(), s.root.join("out").display().to_string());
    let commands: [&[&str]; 5] = [
        &["fleet-status"],
        &["run", "grok-cli", "hi", "--retries", "0"],
        &["fanout", "--mode", "exec", "--retries", "0", "--workers", "grok:1", "--tasks", &tasks, "--out", &out],
        &["spawn", "s1", "--profile", "grok-cli"],
        &["ls"],
    ];
    for args in commands {
        let result = s.tmuxai(args, &[]);
        assert_eq!(s.ran(), Vec::<String>::new(), "{args:?}");
        assert!(!result.status.success(), "{args:?}");
        for hint in ["TMUX_AI_PROFILES", ".config/tmuxai/profiles"] {
            assert!(stderr(&result).contains(hint), "{args:?} says how to set it up: {}", stderr(&result));
        }
    }
}

#[test]
fn an_empty_variable_does_not_mean_the_current_directory() {
    let s = Scratch::new("empty");
    s.write_profiles("clone", "clone");
    s.write_profiles("clone/.config/tmuxai/profiles", "clone");
    for empty in ["TMUX_AI_PROFILES", "HOME"] {
        let result = s.tmuxai(&["run", "grok-cli", "hi", "--retries", "0"], &[(empty, "")]);
        assert_eq!(s.ran(), Vec::<String>::new(), "{empty}");
        assert!(stderr(&result).contains("no profiles folder"), "{empty}: {}", stderr(&result));
    }
}

#[test]
fn the_folder_in_the_home_directory_is_used() {
    let s = Scratch::new("home");
    s.write_profiles("home/.config/tmuxai/profiles", "home");
    s.tmuxai(&["run", "grok-cli", "hi", "--retries", "0"], &[]);
    assert_eq!(s.ran(), ["home-grok-cli"]);
}

#[test]
fn a_folder_named_by_the_user_is_used_and_the_daemon_gets_its_full_path() {
    let s = Scratch::new("named");
    s.tmuxai(&["run", "grok-cli", "hi", "--retries", "0"], &[("TMUX_AI_PROFILES", "profiles")]);
    assert_eq!(s.ran(), ["clone-grok-cli"], "a relative path is the user's own choice");

    s.tmuxai(&["ls"], &[("TMUX_AI_PROFILES", "profiles")]);
    let given = std::fs::read_to_string(s.root.join("ran/daemon")).expect("the daemon was started");
    assert_eq!(Path::new(&given), s.root.join("clone/profiles"));
}

#[test]
fn a_profile_name_cannot_lead_out_of_the_folder() {
    let s = Scratch::new("name");
    s.write_profiles("home/.config/tmuxai/profiles", "home");
    let outside = "../../../../clone/profiles/grok-cli";
    let commands: [&[&str]; 2] = [&["run", outside, "hi", "--retries", "0"], &["spawn", "s1", "--profile", outside]];
    for args in commands {
        let result = s.tmuxai(args, &[]);
        assert_eq!(s.ran(), Vec::<String>::new(), "{args:?}");
        assert!(stderr(&result).contains("invalid profile name"), "{args:?}: {}", stderr(&result));
    }
}
