//! The dev server's bearer token must not stay readable from its
//! environment block once it has started.

#[cfg(target_os = "linux")]
#[test]
fn token_is_not_readable_from_proc_environ() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let dir = tempfile::tempdir().unwrap();
    let token = "f00dfeedcafe0123456789abcdef0123456789abcdef0123456789abcdef0000";
    let mut child = Command::new(env!("CARGO_BIN_EXE_desktop-dev-server"))
        .args(["--addr", "127.0.0.1:0", "--project"])
        .arg(dir.path())
        .env(model_router::adapters::DESKTOP_TOKEN_VAR, token)
        .env("MODEL_ROUTER_CONFIG_DIR", dir.path().join("config"))
        // A shell that exits at once keeps the login-shell probe short.
        .env("SHELL", "/bin/true")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    while !line.contains("listening on") {
        line.clear();
        if stderr.read_line(&mut line).unwrap() == 0 {
            let _ = child.kill();
            panic!("dev server exited before listening");
        }
    }
    let environ = std::fs::read(format!("/proc/{}/environ", child.id())).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        !environ.windows(token.len()).any(|w| w == token.as_bytes()),
        "token still in /proc/<pid>/environ"
    );
}
