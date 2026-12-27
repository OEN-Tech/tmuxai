//! Behaviour of the two helper scripts in bin/. Everything runs in a scratch folder with fake data.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bin").join(name).canonicalize().unwrap()
}

/// A scratch CODEX_HOME plus a working folder with the given name.
struct Fleet { root: PathBuf, cwd: PathBuf }

impl Fleet {
    fn new(tag: &str, folder: &str) -> Self {
        let root = std::env::temp_dir().join(format!("codex-fleet-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cwd = root.join("work").join(folder);
        std::fs::create_dir_all(&cwd).unwrap();
        Self { root: root.canonicalize().unwrap(), cwd: cwd.canonicalize().unwrap() }
    }
    fn config(&self) -> PathBuf { self.root.join("home/config.toml") }
    fn lock(&self) -> PathBuf { self.root.join("home/config.toml.fleet-trust.lock.d") }
    /// Launch with `echo started` standing in for codex.
    fn run(&self) -> Output {
        Command::new("sh").arg(script("codex-fleet")).arg("started")
            .current_dir(&self.cwd)
            .env("CODEX_HOME", self.root.join("home"))
            .env("CODEX_REAL_BIN", "/bin/echo")
            .output().unwrap()
    }
    /// Folders that the config file trusts.
    fn trusted(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.config()).unwrap();
        let doc: toml::Table = text.parse().unwrap_or_else(|e| panic!("config.toml must stay valid: {e}\n{text}"));
        doc["projects"].as_table().unwrap().keys().cloned().collect()
    }
}

impl Drop for Fleet {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); }
}

fn started(out: &Output) -> bool { String::from_utf8_lossy(&out.stdout).contains("started") }

#[test]
fn codex_fleet_trusts_the_folder_once() {
    let f = Fleet::new("plain", "project"); // CODEX_HOME does not exist yet
    for _ in 0..2 {
        let out = f.run();
        assert!(out.status.success() && started(&out), "{out:?}");
    }
    assert_eq!(f.trusted(), vec![f.cwd.display().to_string()]);
    assert!(!f.lock().exists());
}

#[test]
fn codex_fleet_escapes_quotes_and_backslashes() {
    let f = Fleet::new("quote", r#"a"b\c"#);
    for _ in 0..2 {
        let out = f.run();
        assert!(out.status.success() && started(&out), "{out:?}");
    }
    assert_eq!(f.trusted(), vec![f.cwd.display().to_string()]);
}

#[test]
fn codex_fleet_refuses_a_newline_in_the_folder_name() {
    for (tag, folder) in [("inside", "a\"]\ntrust_level = \"trusted\"\n[projects.\"b"), ("end", "project\n")] {
        let f = Fleet::new(tag, folder);
        let out = f.run();
        assert!(!out.status.success() && !started(&out), "{out:?}");
        assert!(!f.config().exists(), "nothing may be written");
    }
}

#[test]
fn codex_fleet_leaves_a_lock_that_someone_else_holds() {
    let f = Fleet::new("held", "project");
    std::fs::create_dir_all(f.lock()).unwrap();
    let out = f.run();
    assert!(!out.status.success() && !started(&out), "{out:?}");
    assert!(!f.config().exists(), "nothing may be written without the lock");
    assert!(f.lock().exists(), "only the owner removes a lock");
}

#[test]
fn codex_fleet_clears_a_lock_left_by_a_killed_launch() {
    let f = Fleet::new("stale", "project");
    std::fs::create_dir_all(f.lock()).unwrap();
    assert!(Command::new("touch").args(["-t", "202001010000"]).arg(f.lock()).status().unwrap().success());
    let out = f.run();
    assert!(out.status.success() && started(&out), "{out:?}");
    assert_eq!(f.trusted(), vec![f.cwd.display().to_string()]);
    assert!(!f.lock().exists());
}

#[test]
fn deepinfra_chat_does_not_follow_a_redirect() {
    let api = TcpListener::bind("127.0.0.1:0").unwrap();
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let (api_url, other_url) = (format!("http://{}/chat", api.local_addr().unwrap()), format!("http://{}/", other.local_addr().unwrap()));
    let server = std::thread::spawn(move || {
        let (mut s, _) = api.accept().unwrap();
        let mut request = Vec::new();
        let mut buf = [0u8; 1024];
        while !request.ends_with(b"{}") {
            let n = s.read(&mut buf).unwrap();
            if n == 0 { break; }
            request.extend_from_slice(&buf[..n]);
        }
        write!(s, "HTTP/1.1 302 Found\r\nLocation: {other_url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        String::from_utf8_lossy(&request).to_string()
    });
    // Load the script as a module and send one request through the opener that it uses.
    let code = r#"
import importlib.machinery, importlib.util, sys, urllib.error, urllib.request
loader = importlib.machinery.SourceFileLoader("deepinfra_chat", sys.argv[1])
mod = importlib.util.module_from_spec(importlib.util.spec_from_loader("deepinfra_chat", loader)); loader.exec_module(mod)
send = getattr(mod, "opener", urllib.request).open if hasattr(mod, "opener") else urllib.request.urlopen
req = urllib.request.Request(sys.argv[2], data=b"{}", headers={"Authorization": "Bearer not-a-real-key"})
try: send(req, timeout=3); print("followed")
except urllib.error.HTTPError as e: print("refused", e.code)
except OSError as e: print("followed, then", type(e).__name__)
"#;
    other.set_nonblocking(true).unwrap();
    let out = Command::new("python3").args(["-B", "-c", code]).arg(script("deepinfra-chat")).arg(&api_url).output().unwrap();
    assert!(server.join().unwrap().contains("Bearer not-a-real-key"), "the first host gets the key");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "refused 302", "{out:?}");
    assert!(other.accept().is_err(), "the second host must not be contacted");
}
