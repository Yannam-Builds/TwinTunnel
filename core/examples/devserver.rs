//! Serves App::call over HTTP (POST /api/<command>, JSON body) so the UI can be developed and
//! tested in a browser against the real engine. Not part of the shipped app.
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("TT_DIR").unwrap_or("/tmp/tt-dev".into()));
    std::fs::create_dir_all(&dir)?;
    let app = ttcore::api::App::start(&dir).await?;
    app.restore_system_wide().await;
    let l = TcpListener::bind("127.0.0.1:7979").await?;
    eprintln!("dev server on http://127.0.0.1:7979, data in {}", dir.display());
    loop {
        let (mut s, _) = l.accept().await?;
        let app = app.clone();
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 8192];
            let (head_end, len) = loop {
                let n = match s.read(&mut tmp).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&tmp[..n]);
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                    let len = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0usize);
                    break (i + 4, len);
                }
            };
            while buf.len() < head_end + len {
                let n = match s.read(&mut tmp).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&tmp[..n]);
            }
            let first = String::from_utf8_lossy(&buf[..head_end]).lines().next().unwrap_or("").to_string();
            let path = first.split_whitespace().nth(1).unwrap_or("/");
            let cmd = path.trim_start_matches("/api/").to_string();
            let args: serde_json::Value = serde_json::from_slice(&buf[head_end..head_end + len]).unwrap_or(serde_json::json!({}));
            let (status, body) = match app.call(&cmd, args).await {
                Ok(v) => ("200 OK", v),
                Err(e) => ("400 Bad Request", serde_json::json!({ "error": format!("{e:#}") })),
            };
            let body = serde_json::to_vec(&body).unwrap();
            let _ = s
                .write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes())
                .await;
            let _ = s.write_all(&body).await;
        });
    }
}
