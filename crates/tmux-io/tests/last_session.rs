// tmux answers "no current target", not "can't find session", when the server is
// still running but its last session has just gone. kill_session must accept that
// answer too: the session is gone, which is what the caller asked for.
// Skips cleanly if tmux is unavailable (e.g. a minimal CI image).
use std::process::Command;

fn tmux(args: &[&str]) -> bool {
    Command::new("tmux").args(args).output().map(|o| o.status.success()).unwrap_or(false)
}

#[tokio::test]
async fn killing_a_session_that_was_the_last_one_is_not_an_error() {
    if !tmux(&["-V"]) {
        eprintln!("skip: tmux unavailable");
        return;
    }
    // A tmux server of its own, so that no other session is open. The folder name is
    // short because a socket path has a length limit.
    let dir = std::path::PathBuf::from(format!("/tmp/tmuxai-last-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("TMUX_TMPDIR", &dir);
    std::env::remove_var("TMUX");
    // Keep the server running without a session: the moment that is otherwise a race.
    assert!(tmux(&["start-server", ";", "set", "-g", "exit-empty", "off"]));

    let killed = tmux_ai_io::session::kill_session("already-gone").await;
    let exists = tmux_ai_io::session::session_exists("already-gone").await;

    tmux(&["kill-server"]);
    std::fs::remove_dir_all(&dir).ok();
    assert_eq!(killed, Ok(()));
    assert_eq!(exists, Ok(false));
}
