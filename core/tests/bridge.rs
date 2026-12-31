//! The extension's door, end to end: a fake extension talks to the real bridge, and the download
//! goes out through a real tunnel (rig/fakevpn serves the files).
use std::sync::{Arc, Mutex};
use std::time::Duration;
use ttcore::bridge::{Bridge, Open, PORTS};
use ttcore::download::{Downloads, Status};
use ttcore::engine::Engine;
use ttcore::link::LinkState;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ring::{aead, hmac};
use serde_json::{Value, json};

const ID: &str = "0123456789abcdef0123456789abcdef";
const KEY: [u8; 32] = [7; 32];

async fn raw(port: u16, req: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    let code = out.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = out.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (code, body)
}

fn post(port: u16, path: &str, origin: &str, body: &str) -> String {
    format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())
}

async fn authenticated_post(port: u16, path: &str, origin: &str, body: &str) -> (u16, String) {
    let mac = |text: &str| hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &KEY), text.as_bytes());
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let challenge = json!({ "id": ID, "nonce": nonce, "proof": hex::encode(mac(&format!("client:{nonce}")).as_ref()) });
    let (code, response) = raw(port, &post(port, "/probe", origin, &challenge.to_string())).await;
    assert_eq!(code, 200);
    let response: Value = serde_json::from_str(&response).unwrap();
    let ticket = response["ticket"].as_str().unwrap();
    assert_eq!(response["proof"], hex::encode(mac(&format!("server:{nonce}:{ticket}")).as_ref()));
    let mut iv = [0; 12];
    hex::decode_to_slice(ticket, &mut iv).unwrap();
    let key = |label| aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, mac(label).as_ref()).unwrap());
    let mut data = body.as_bytes().to_vec();
    key("request").seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(iv), aead::Aad::from(path.as_bytes()), &mut data).unwrap();
    let wire = json!({ "id": ID, "ticket": ticket, "box": STANDARD.encode(data) });
    let (code, response) = raw(port, &post(port, path, origin, &wire.to_string())).await;
    assert_eq!(code, 200);
    let response: Value = serde_json::from_str(&response).unwrap();
    let mut bytes = STANDARD.decode(response["box"].as_str().unwrap()).unwrap();
    let plain = key("response").open_in_place(aead::Nonce::assume_unique_for_key(iv), aead::Aad::from(path.as_bytes()), &mut bytes).unwrap();
    let response: Value = serde_json::from_slice(plain).unwrap();
    (response["code"].as_u64().unwrap() as u16, response["out"].to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn extension_hands_over_a_download() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-br-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("browser-pair-{ID}")), KEY).unwrap();
    let out = dir.join("out");
    std::fs::write(dir.join("settings.json"), format!(r#"{{"listen":"127.0.0.1:18083","download_dir":{:?}}}"#, out.to_str().unwrap())).unwrap();
    let e = Engine::start(&dir).await.unwrap();
    e.add_link("College", "eth0", Some(&std::fs::read_to_string(&c0).unwrap())).await.unwrap();
    e.add_link("Phone", "eth0", Some(&std::fs::read_to_string(&c1).unwrap())).await.unwrap();
    for _ in 0..100 {
        if e.links().iter().all(|l| matches!(l.state(), LinkState::Up | LinkState::NoInternet)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let d = Downloads::start(e.clone()).await.unwrap();
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let o = opened.clone();
    let b = Bridge::start(d.clone(), Arc::new(move |item| {
        if let Open::Magnet(m) = item { o.lock().unwrap().push(m); }
    })).await;
    let port = b.status()["port"].as_u64().unwrap() as u16;
    assert!(PORTS.contains(&port), "bridge listens on one of its ports");
    let ext = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";

    // ping, from an extension
    let (code, body) = raw(port, &format!("GET /ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {ext}\r\n\r\n")).await;
    assert_eq!(code, 200);
    assert!(body.contains("\"twintunnel\""));
    assert_eq!(b.status()["connected"], false);

    // a web page, a rebinding host, and a plain-text POST are all refused
    let (code, _) = raw(port, &format!("GET /ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\n\r\n")).await;
    assert_eq!(code, 403);
    let (code, _) = raw(port, &format!("GET /ping HTTP/1.1\r\nHost: evil.example:{port}\r\n\r\n")).await;
    assert_eq!(code, 403);
    let (code, _) = raw(port, &format!("POST /add HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\n{{}}")).await;
    assert_eq!(code, 415);

    // too small for the extension's "skip small files" limit: the browser keeps it
    let small = r#"{"url":"http://10.9.9.9/file.bin","minBytes":999999999999}"#;
    let (code, _) = raw(port, &post(port, "/add", ext, small)).await;
    assert_eq!(code, 426);
    let (code, _) = authenticated_post(port, "/add", ext, small).await;
    assert_eq!(code, 422);
    assert_eq!(b.status()["connected"], true);
    assert!(d.list().is_empty(), "a refused offer adds nothing");

    // accepted: nothing shows up until the extension confirms
    let req = r#"{"url":"http://10.9.9.9/file.bin","browser":{"cookies":[{"name":"s","value":"1","domain":"10.9.9.9","hostOnly":true,"path":"/","secure":false}],"referer":"http://10.9.9.9/page","userAgent":"TestBrowser/1"}}"#;
    let (code, body) = authenticated_post(port, "/add", ext, req).await;
    assert_eq!(code, 200);
    assert!(d.list().is_empty(), "offered, not yet taken");
    let token = serde_json::from_str::<serde_json::Value>(&body).unwrap()["token"].as_str().unwrap().to_string();
    let (code, _) = authenticated_post(port, "/confirm", ext, &format!(r#"{{"token":"{token}"}}"#)).await;
    assert_eq!(code, 200);
    let id = d.list()[0].id.clone();
    for _ in 0..1200 {
        if d.list().iter().find(|v| v.id == id).unwrap().status == Status::Done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(d.list()[0].status, Status::Done);
    // asking again (its answer got lost) hears the same, and adds nothing
    let (code, _) = authenticated_post(port, "/confirm", ext, &format!(r#"{{"token":"{token}"}}"#)).await;
    assert_eq!(code, 200);
    assert_eq!(d.list().len(), 1);

    // magnets go to the app's file picker, not straight into the list
    let (code, body) = authenticated_post(port, "/add", ext, r#"{"url":"magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567"}"#).await;
    assert_eq!(code, 200);
    let token = serde_json::from_str::<serde_json::Value>(&body).unwrap()["token"].as_str().unwrap().to_string();
    let (code, _) = authenticated_post(port, "/confirm", ext, &format!(r#"{{"token":"{token}"}}"#)).await;
    assert_eq!(code, 200);
    assert_eq!(opened.lock().unwrap().len(), 1);
}
