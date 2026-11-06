//! A small blocking HTTP client for the local daemon (ADR-011: the CLI
//! talks HTTP with the token).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, bail};

pub const DEFAULT_PORT: u16 = 7471;

#[derive(Debug)]
pub enum HookError {
    /// braidd isn't listening: nothing was sent.
    Unreachable,
    /// Sent, but no good reply.
    Failed(String),
}

pub struct Daemon {
    pub port: u16,
    token: Option<String>,
}

impl Daemon {
    pub fn new(home: &Path) -> Self {
        let port = std::env::var("BRAID_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(DEFAULT_PORT);
        let token = std::fs::read_to_string(home.join("token"))
            .ok()
            .map(|t| t.trim().to_string());
        Self { port, token }
    }

    pub fn reload_token(&mut self, home: &Path) {
        self.token = std::fs::read_to_string(home.join("token"))
            .ok()
            .map(|t| t.trim().to_string());
    }

    pub fn is_up(&self) -> bool {
        self.request("GET", "/v1/health", None, false)
            .is_ok_and(|(s, _)| s == 200)
    }

    pub fn get(&self, path: &str) -> anyhow::Result<serde_json::Value> {
        self.json("GET", path, None)
    }

    pub fn post(&self, path: &str) -> anyhow::Result<serde_json::Value> {
        self.json("POST", path, Some("{}"))
    }

    fn json(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> anyhow::Result<serde_json::Value> {
        let (status, text) = self.request(method, path, body, true)?;
        let value: serde_json::Value = serde_json::from_str(&text)
            .with_context(|| format!("unexpected reply from braidd: {text}"))?;
        if !(200..300).contains(&status) {
            let msg = value["error"].as_str().unwrap_or("request failed");
            bail!("braidd: {msg}");
        }
        Ok(value)
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        auth: bool,
    ) -> anyhow::Result<(u16, String)> {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], self.port));
        let stream = TcpStream::connect(addr)?;
        self.exchange(
            stream,
            method,
            path,
            body,
            auth,
            &[],
            Duration::from_secs(120),
        )
    }

    /// A POST for hooks: gives up quickly when braidd isn't there, so an
    /// agent or git is never held up. `Err(Unreachable)` means nothing was
    /// sent.
    pub fn post_hook(
        &self,
        path: &str,
        body: &str,
        headers: &[(&str, String)],
        wait: Duration,
    ) -> Result<(u16, String), HookError> {
        if self.token.is_none() {
            // braidd has never run here: nothing to send to.
            return Err(HookError::Unreachable);
        }
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], self.port));
        let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(300))
            .map_err(|_| HookError::Unreachable)?;
        self.exchange(stream, "POST", path, Some(body), true, headers, wait)
            .map_err(|e| HookError::Failed(e.to_string()))
    }

    #[allow(clippy::too_many_arguments)]
    fn exchange(
        &self,
        mut stream: TcpStream,
        method: &str,
        path: &str,
        body: Option<&str>,
        auth: bool,
        headers: &[(&str, String)],
        wait: Duration,
    ) -> anyhow::Result<(u16, String)> {
        stream.set_read_timeout(Some(wait))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n",
            self.port
        );
        for (k, v) in headers {
            if !v.contains(['\r', '\n']) {
                req.push_str(&format!("{k}: {v}\r\n"));
            }
        }
        if auth {
            let token = self
                .token
                .as_deref()
                .context("no token in ~/.braid/token; start braidd once with `braid open`")?;
            req.push_str(&format!("Authorization: Bearer {token}\r\n"));
        }
        let body = body.unwrap_or("");
        if !body.is_empty() || method == "POST" {
            req.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            ));
        }
        req.push_str("\r\n");
        req.push_str(body);
        stream.write_all(req.as_bytes())?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw)?;
        parse_response(&raw)
    }
}

fn parse_response(raw: &[u8]) -> anyhow::Result<(u16, String)> {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .context("braidd sent a malformed reply")?;
    let status: u16 = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .context("braidd sent no status")?;
    let chunked = head
        .lines()
        .any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.contains("chunked"));
    let body = if chunked {
        dechunk(body)
    } else {
        body.to_string()
    };
    Ok((status, body))
}

fn dechunk(mut s: &str) -> String {
    let mut out = String::new();
    while let Some((size, rest)) = s.split_once("\r\n") {
        let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if n == 0 || rest.len() < n {
            break;
        }
        out.push_str(&rest[..n]);
        s = rest.get(n + 2..).unwrap_or("");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_and_chunked_replies() {
        let plain = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}";
        assert_eq!(parse_response(plain).unwrap(), (200, "{}".to_string()));
        let chunked = b"HTTP/1.1 401 Unauthorized\r\ntransfer-encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n";
        assert_eq!(
            parse_response(chunked).unwrap(),
            (401, "{\"a\":1}".to_string())
        );
    }
}
