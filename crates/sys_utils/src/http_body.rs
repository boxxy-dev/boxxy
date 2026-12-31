//! Reads HTTP responses into memory without trusting their size.

use std::fmt;

#[derive(Debug)]
pub enum ReadBodyError {
    /// The body is larger than this many bytes.
    TooLarge(usize),
    Network(reqwest::Error),
}

impl fmt::Display for ReadBodyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(max) => write!(f, "response body exceeds {max}-byte limit"),
            Self::Network(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for ReadBodyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::TooLarge(_) => None,
            Self::Network(err) => err.source(),
        }
    }
}

/// Reads the body of `response`, and stops as soon as it is larger than `max_bytes`.
///
/// # Errors
/// Returns [`ReadBodyError`] if the body is too large or the connection fails.
pub async fn read_body(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, ReadBodyError> {
    let announced = response.content_length().unwrap_or(0);
    if announced > max_bytes as u64 {
        return Err(ReadBodyError::TooLarge(max_bytes));
    }
    let mut body = Vec::new();
    // Servers may leave the length out, or get it wrong.
    while let Some(chunk) = response.chunk().await.map_err(ReadBodyError::Network)? {
        if chunk.len() > max_bytes - body.len() {
            return Err(ReadBodyError::TooLarge(max_bytes));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn read(headers: &str, body: &str, max: usize) -> Result<Vec<u8>, ReadBodyError> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let answer = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n{headers}\r\n{body}");
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let _ = stream.read(&mut [0; 1024]).await;
            let _ = stream.write_all(answer.as_bytes()).await;
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client");
        read_body(client.get(url).send().await.expect("response"), max).await
    }

    #[tokio::test]
    async fn bodies_up_to_the_limit_are_read() {
        for headers in ["Content-Length: 5\r\n", ""] {
            assert_eq!(read(headers, "hello", 5).await.expect("body"), b"hello");
        }
    }

    #[tokio::test]
    async fn larger_bodies_are_refused_with_and_without_a_length() {
        for headers in ["Content-Length: 5\r\n", ""] {
            let result = read(headers, "hello", 4).await;
            assert!(matches!(result, Err(ReadBodyError::TooLarge(4))));
        }
    }

    #[tokio::test]
    async fn a_body_that_is_cut_off_is_an_error() {
        let result = read("Content-Length: 9\r\n", "hello", 10).await;
        assert!(matches!(result, Err(ReadBodyError::Network(_))));
    }
}
