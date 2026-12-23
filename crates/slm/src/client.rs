//! A minimal HTTP client, enough to talk to the service on this computer.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use slm_api::DEFAULT_PORT;

/// A running service on this computer.
pub struct Client {
    token: Option<String>,
}

impl Client {
    pub fn address() -> SocketAddr {
        (Ipv4Addr::LOCALHOST, DEFAULT_PORT).into()
    }

    /// Returns `None` if no service is running.
    pub fn find(token: Option<String>) -> Option<Self> {
        let client = Self { token };
        let (_, body) = client.send("GET", "/v1/status", "", 2).ok()?;
        // 401 also proves that it is there
        (body.contains("\"service\":\"slm\"") || body.contains("token is missing"))
            .then_some(client)
    }

    /// The address for the live connection.
    #[cfg(feature = "gui")]
    pub fn stream_url(&self) -> String {
        let query = self.token.as_ref().map(|t| format!("?token={t}")).unwrap_or_default();
        format!("ws://{}/v1/stream{query}", Self::address())
    }

    pub fn get(&self, path: &str) -> Result<String, String> {
        self.call("GET", path, "", 10)
    }

    pub fn put(&self, path: &str, body: &str) -> Result<String, String> {
        self.call("PUT", path, body, 30)
    }

    pub fn post(&self, path: &str) -> Result<String, String> {
        self.call("POST", path, "", 660)
    }

    fn call(&self, method: &str, path: &str, body: &str, seconds: u64) -> Result<String, String> {
        let (status, body) = self
            .send(method, path, body, seconds)
            .map_err(|e| format!("the slm service does not answer: {e}"))?;
        if status == 200 {
            return Ok(body);
        }
        let error = serde_json::from_str::<serde_json::Value>(&body).ok();
        let message = error.as_ref().and_then(|v| v["error"].as_str());
        Err(message
            .map_or_else(|| format!("the slm service reports error {status}"), str::to_owned))
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        body: &str,
        seconds: u64,
    ) -> std::io::Result<(u16, String)> {
        let mut s = TcpStream::connect_timeout(&Self::address(), Duration::from_millis(500))?;
        s.set_read_timeout(Some(Duration::from_secs(seconds)))?;
        let token = self.token.as_ref().map(|t| format!("Authorization: Bearer {t}\r\n"));
        // HTTP/1.0 keeps the answer in one piece
        write!(
            s,
            "{method} {path} HTTP/1.0\r\nHost: localhost\r\n{}Content-Length: {}\r\n\r\n{body}",
            token.unwrap_or_default(),
            body.len()
        )?;
        let mut answer = String::new();
        s.read_to_string(&mut answer)?;
        parse(&answer).ok_or_else(|| std::io::ErrorKind::InvalidData.into())
    }
}

fn parse(answer: &str) -> Option<(u16, String)> {
    let (head, body) = answer.split_once("\r\n\r\n")?;
    let status = head.strip_prefix("HTTP/1.")?.split(' ').nth(1)?.parse().ok()?;
    Some((status, body.to_owned()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn answers_are_split_into_status_and_body() {
        let answer = "HTTP/1.0 200 OK\r\na: b\r\n\r\n{}";
        assert_eq!(super::parse(answer), Some((200, "{}".into())));
        assert_eq!(super::parse("garbage"), None);
    }
}
