//! Download recovery and link replacement through two real tunnels (rig/fakevpn):
//! networks dropping mid-download, an expired link, replacing it with a fresh one, a same-sized
//! different file, a server with no validator (and a SHA-256 instead), no range support, starting
//! over, and a fresh link from the browser continuing the old download.
use serde_json::json;
use sha2::Digest;
use std::time::Duration;
use ttcore::api::App;

const PROXY: &str = "127.0.0.1:18111";

async fn state(app: &App) -> serde_json::Value {
    app.call("state", json!({})).await.unwrap()
}

fn dl<'a>(s: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
    s["downloads"].as_array().unwrap().iter().find(|d| d["id"] == id).unwrap()
}

async fn wait_dl(app: &App, id: &str, what: &str, f: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    for _ in 0..1200 {
        let s = state(app).await;
        let d = dl(&s, id).clone();
        if f(&d) {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let s = state(app).await;
    panic!("timed out waiting for {what}: {}", dl(&s, id));
}

fn sha(path: &std::path::Path) -> String {
    hex::encode(sha2::Sha256::digest(std::fs::read(path).unwrap()))
}

async fn reference(path: &str) -> String {
    // the whole file in one request through the proxy, for comparison
    let c = reqwest::Client::builder().proxy(reqwest::Proxy::all(format!("socks5h://{PROXY}")).unwrap()).build().unwrap();
    let b = c.get(format!("http://10.9.9.9{path}")).send().await.unwrap().bytes().await.unwrap();
    hex::encode(sha2::Sha256::digest(&b))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_recover_and_links_can_be_replaced() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped: set WG_TEST_CONF0/1");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-recovery-{}", std::process::id()));
    let out = dir.join("out");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(dir.join("settings.json"), format!(r#"{{"listen":"{PROXY}","download_dir":{:?}}}"#, out.to_string_lossy())).unwrap();
    let app = App::start(&dir).await.unwrap();
    let a = app.call("add_network", json!({"name":"A","adapter":"eth0","conf":std::fs::read_to_string(&c0).unwrap()})).await.unwrap()["id"].as_str().unwrap().to_string();
    let b = app.call("add_network", json!({"name":"B","adapter":"eth0","conf":std::fs::read_to_string(&c1).unwrap()})).await.unwrap()["id"].as_str().unwrap().to_string();
    for _ in 0..900 {
        if state(&app).await["links"].as_array().unwrap().iter().all(|l| l["usable"] == true) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let blob = reference("/file.bin").await;
    let other = reference("/other.bin").await;
    assert_ne!(blob, other);

    // 1. every network drops mid-download: it waits (not failed), then finishes when they're back
    // (through B, where the rig serves it slowly)
    let id = app.call("add_download", json!({"source":"http://10.9.9.9/shaped.bin", "networks": [b]})).await.unwrap()["id"].as_str().unwrap().to_string();
    wait_dl(&app, &id, "progress", |d| d["done"].as_u64().unwrap() > 4 << 20).await;
    for l in [&a, &b] {
        app.call("update_network", json!({"id": l, "enabled": false})).await.unwrap();
    }
    let d = wait_dl(&app, &id, "waiting for a network", |d| d["status"] == "queued" && d["wait"] == "network").await;
    assert!(d["error"].as_str().unwrap_or("").contains("Waiting"), "{d}");
    for l in [&a, &b] {
        app.call("update_network", json!({"id": l, "enabled": true})).await.unwrap();
    }
    let d = wait_dl(&app, &id, "finished after the networks came back", |d| d["status"] == "done").await;
    assert_eq!(sha(&out.join(d["name"].as_str().unwrap())), blob);
    eprintln!("1 ok: waited for the networks and finished");

    // 2. the link expires mid-download: it fails with "needs a new link", and the parts stay
    let exp = chrono::Utc::now().timestamp() + 6;
    // (through B only: the rig serves this file slowly there, so the test can stop it mid-way)
    let id = app.call("add_download", json!({"source": format!("http://10.9.9.9/signed.bin?token=exp{exp}"), "networks": [b]})).await.unwrap()["id"].as_str().unwrap().to_string();
    // enough for a whole piece: parts of one don't count once it's stopped
    wait_dl(&app, &id, "a finished piece", |d| d["done"].as_u64().unwrap() > 9 << 20).await;
    app.call("pause_download", json!({"id": id})).await.unwrap();
    tokio::time::sleep(Duration::from_secs(7)).await;
    app.call("resume_download", json!({"id": id})).await.unwrap();
    let d = wait_dl(&app, &id, "refused", |d| d["status"] == "failed").await;
    assert_eq!(d["needs_link"], true, "{d}");
    assert!(!d["error"].as_str().unwrap().contains("token="), "signed URL tokens stay out of messages: {d}");
    let name = d["name"].as_str().unwrap().to_string();
    let part = out.join(format!("{name}.ttpart"));
    assert!(part.exists());
    let done_before = d["done"].as_u64().unwrap();
    assert!(done_before > 0, "{d}");
    eprintln!("2 ok: expired link noticed with {done_before} bytes kept");

    // 3. a same-sized different file is refused, and nothing changes
    let r = app.call("replace_link", json!({"id": id, "url": "http://10.9.9.9/other.bin"})).await.unwrap();
    assert_eq!(r["match"], false, "{r}");
    // 4. no validator: refused too
    let r = app.call("replace_link", json!({"id": id, "url": "http://10.9.9.9/notag.bin"})).await.unwrap();
    assert_eq!(r["match"], false, "{r}");
    // 5. no range support
    let r = app.call("replace_link", json!({"id": id, "url": "http://10.9.9.9/norange.bin"})).await.unwrap();
    assert_eq!(r["match"], false, "{r}");
    let d = dl(&state(&app).await, &id).clone();
    assert_eq!(d["status"], "failed");
    assert_eq!(d["done"].as_u64().unwrap(), done_before, "parts untouched");
    assert!(part.exists());
    eprintln!("3-5 ok: different file, no validator and no ranges all refused");

    // 6. the browser hands over a fresh link for the same file: the old download continues
    let fresh = format!("http://10.9.9.9/signed.bin?token=exp{}", chrono::Utc::now().timestamp() + 600);
    let r = app.call("add_download", json!({"source": fresh})).await.unwrap();
    assert_eq!(r["id"], id, "no second download for the same file");
    let d = wait_dl(&app, &id, "finished with the fresh link", |d| d["status"] == "done").await;
    assert_eq!(sha(&out.join(d["name"].as_str().unwrap())), blob);
    assert_eq!(state(&app).await["downloads"].as_array().unwrap().iter().filter(|d| d["name"].as_str().unwrap().starts_with("signed")).count(), 1);
    eprintln!("6 ok: adopted the fresh link and finished");

    // 7. no validator, but the user knows the SHA-256: the parts are kept and the result checked
    let exp = chrono::Utc::now().timestamp() + 2;
    let id = app.call("add_download", json!({"source": format!("http://10.9.9.9/signed.bin?token=exp{exp}"), "networks": [b]})).await.unwrap()["id"].as_str().unwrap().to_string();
    wait_dl(&app, &id, "some progress", |d| d["done"].as_u64().unwrap() > 0).await;
    app.call("pause_download", json!({"id": id})).await.unwrap();
    let r = app.call("replace_link", json!({"id": id, "url": "http://10.9.9.9/notag.bin", "sha256": blob})).await.unwrap();
    assert_eq!(r["match"], true, "{r}");
    let d = wait_dl(&app, &id, "finished and verified", |d| d["status"] == "done").await;
    assert_eq!(sha(&out.join(d["name"].as_str().unwrap())), blob);
    eprintln!("7 ok: SHA-256 kept the parts and checked the result");

    // 8. a wrong SHA-256 is caught at the end
    let id = app.call("add_download", json!({"source": "http://10.9.9.9/notag.bin", "paused": true, "networks": [b]})).await.unwrap()["id"].as_str().unwrap().to_string();
    let r = app.call("replace_link", json!({"id": id, "url": "http://10.9.9.9/notag.bin", "sha256": other})).await.unwrap();
    assert_eq!(r["match"], true);
    let d = wait_dl(&app, &id, "digest mismatch", |d| d["status"] == "failed").await;
    assert!(d["error"].as_str().unwrap().contains("SHA-256"), "{d}");
    eprintln!("8 ok: wrong SHA-256 caught");

    // 9. starting over from a different file, by choice
    let r = app.call("replace_link", json!({"id": id, "url": "http://10.9.9.9/other.bin", "restart": true})).await.unwrap();
    assert_eq!(r["match"], true);
    assert_eq!(r["kept"], false);
    // (the SHA-256 given for the old file goes with it)
    let d = wait_dl(&app, &id, "restarted download done", |d| d["status"] == "done" || d["status"] == "failed").await;
    assert_eq!(d["status"], "done", "{d}");
    assert_eq!(sha(&out.join(d["name"].as_str().unwrap())), other);
    eprintln!("9 ok: started over from the new link");

    // 10. a download waiting to retry can be paused, and stays paused
    let id = app.call("add_download", json!({"source": "http://10.9.9.9/shaped.bin", "networks": [b]})).await.unwrap()["id"].as_str().unwrap().to_string();
    for l in [&a, &b] {
        app.call("update_network", json!({"id": l, "enabled": false})).await.unwrap();
    }
    wait_dl(&app, &id, "waiting", |d| d["status"] == "queued").await;
    app.call("pause_download", json!({"id": id})).await.unwrap();
    for l in [&a, &b] {
        app.call("update_network", json!({"id": l, "enabled": true})).await.unwrap();
    }
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(dl(&state(&app).await, &id)["status"], "paused", "a pause by hand isn't undone");
    eprintln!("10 ok");
    app.shutdown().await;
}
