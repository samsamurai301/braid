//! The Braid desktop app: starts `braidd` if it isn't running, then shows
//! the same web UI the browser gets. No IPC: the webview only ever talks to
//! the daemon on 127.0.0.1, with the same token exchange as `braid open`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tauri::{WebviewUrl, WebviewWindowBuilder};

const PORT: u16 = 7471;

fn main() {
    let result = tauri::Builder::default()
        .setup(|app| {
            let window =
                WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                    .title("Braid")
                    .inner_size(1440.0, 900.0)
                    .min_inner_size(720.0, 480.0)
                    .build()?;
            std::thread::spawn(move || match connect() {
                Ok(url) => match url.parse() {
                    Ok(url) => {
                        if let Err(e) = window.navigate(url) {
                            show(&window, &format!("Braid can't open the map: {e}"));
                        }
                    }
                    Err(e) => show(&window, &format!("Braid can't open the map: {e}")),
                },
                Err(message) => show(&window, &message),
            });
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Err(e) = result {
        eprintln!("braid: {e}");
        std::process::exit(1);
    }
}

/// Puts a message on the loading page.
fn show(window: &tauri::WebviewWindow, message: &str) {
    let text = message.replace('\\', "\\\\").replace('\'', "\\'");
    let _ = window.eval(format!(
        "document.getElementById('status').textContent = '{text}';"
    ));
}

/// Makes sure the daemon is up and returns a one-time sign-in URL.
fn connect() -> Result<String, String> {
    let home = braid_ws::braid_home().map_err(|e| e.to_string())?;
    if !healthy() {
        start_daemon(&home)?;
        let started = Instant::now();
        while !healthy() {
            if started.elapsed() > Duration::from_secs(120) {
                return Err(format!(
                    "Braid can't reach the daemon. See {}",
                    home.join("braidd.log").display()
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let token = std::fs::read_to_string(home.join("token"))
        .map_err(|e| format!("Braid can't read its token: {e}"))?;
    let token = token.trim();
    post(token, "/v1/reload")?;
    let body = post(token, "/v1/code")?;
    let code = body
        .split("\"code\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .filter(|c| c.chars().all(|ch| ch.is_ascii_hexdigit()))
        .ok_or("Braid's daemon sent no sign-in code.")?;
    Ok(format!("http://127.0.0.1:{PORT}/app/#code={code}"))
}

fn healthy() -> bool {
    request("GET", "/v1/health", None).is_ok_and(|(status, _)| status == 200)
}

fn post(token: &str, path: &str) -> Result<String, String> {
    match request("POST", path, Some(token)) {
        Ok((200, body)) => Ok(body),
        Ok((status, body)) => Err(format!("braidd answered {status}: {body}")),
        Err(e) => Err(format!("Braid can't reach the daemon: {e}")),
    }
}

fn request(method: &str, path: &str, token: Option<&str>) -> std::io::Result<(u16, String)> {
    let mut stream = TcpStream::connect(("127.0.0.1", PORT))?;
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nConnection: close\r\nContent-Length: 0\r\n"
    );
    if let Some(t) = token {
        req.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Ok((status, body.to_string()))
}

fn start_daemon(home: &Path) -> Result<(), String> {
    let exe = braidd_path().ok_or("Braid can't find braidd next to the app or on PATH.")?;
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join("braidd.log"))
        .map_err(|e| e.to_string())?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(&exe);
    cmd.arg("--port")
        .arg(PORT.to_string())
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err);
    #[cfg(unix)]
    {
        // Its own process group: the daemon outlives the window.
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Braid can't start {}: {e}", exe.display()))
}

/// The bundled sidecar sits next to the app's executable.
fn braidd_path() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "braidd.exe"
    } else {
        "braidd"
    };
    if let Ok(me) = std::env::current_exe() {
        let sibling = me.with_file_name(name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}
