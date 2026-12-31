//! The download window, the link-download line and bulk actions, through two tunnels on the rig.
use serde_json::json;
use std::time::Duration;
use ttcore::api::App;

async fn state(app: &App) -> serde_json::Value {
    app.call("state", json!({})).await.unwrap()
}

fn dl(s: &serde_json::Value, id: &str) -> serde_json::Value {
    s["downloads"].as_array().unwrap().iter().find(|d| d["id"] == id).cloned().unwrap_or(serde_json::Value::Null)
}

async fn wait_dl(app: &App, id: &str, what: &str, f: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    for _ in 0..900 {
        let d = dl(&state(app).await, id);
        if f(&d) {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {what}: {}", dl(&state(app).await, id));
}

/// A window that is closed right now: one minute, twelve hours away.
fn closed_window() -> serde_json::Value {
    use chrono::Timelike;
    let now = chrono::Local::now();
    let m = ((now.hour() * 60 + now.minute() + 720) % 1440) as u16;
    json!({"enabled": true, "days": [true, true, true, true, true, true, true], "start": m, "end": (m + 1) % 1440})
}

async fn start(dir: &std::path::Path, listen: &str) -> std::sync::Arc<App> {
    let s = std::fs::read_to_string(dir.join("settings.json")).unwrap_or_default();
    let mut v: serde_json::Value = serde_json::from_str(&s).unwrap_or(json!({}));
    v["listen"] = json!(listen);
    std::fs::write(dir.join("settings.json"), v.to_string()).unwrap();
    App::start(dir).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn window_line_and_bulk() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped: set WG_TEST_CONF0/1");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-sched-{}", std::process::id()));
    let out = dir.join("out");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(dir.join("settings.json"), json!({"download_dir": out}).to_string()).unwrap();
    let app = start(&dir, "127.0.0.1:18121").await;
    let mut ids = vec![];
    for (n, c) in [("A", &c0), ("B", &c1)] {
        ids.push(app.call("add_network", json!({"name": n, "adapter": "eth0", "conf": std::fs::read_to_string(c).unwrap()})).await.unwrap()["id"].as_str().unwrap().to_string());
    }
    for _ in 0..900 {
        if state(&app).await["links"].as_array().unwrap().iter().all(|l| l["usable"] == true) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let b = ids[1].clone();
    // slow through B (the rig serves shaped.bin at ~2 MB/s per request there)
    let slow = |name: &str| json!({"source": format!("http://10.9.9.9/shaped.bin?{name}"), "networks": [b]});

    // one link download at a time: the second waits in line
    app.call("set_download_settings", json!({"maxActiveHttp": 1})).await.unwrap();
    let d1 = app.call("add_download", slow("one")).await.unwrap()["id"].as_str().unwrap().to_string();
    let d2 = app.call("add_download", slow("two")).await.unwrap()["id"].as_str().unwrap().to_string();
    let s = state(&app).await;
    assert_eq!(dl(&s, &d1)["status"], "running");
    assert_eq!(dl(&s, &d2)["status"], "queued");
    assert_eq!(dl(&s, &d2)["queue_pos"], 1);
    assert!(dl(&s, &d2)["wait"].is_null());

    // the window closes: running downloads stop and wait for it; a hand pause outranks it
    app.call("pause_download", json!({"id": d2})).await.unwrap();
    app.call("set_download_settings", json!({"schedule": closed_window()})).await.unwrap();
    wait_dl(&app, &d1, "stopped by the window", |d| d["status"] == "queued" && d["wait"] == "schedule").await;
    let d3 = app.call("add_download", slow("three")).await.unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(dl(&state(&app).await, &d3)["wait"], "schedule", "new downloads wait for the window");
    assert_eq!(dl(&state(&app).await, &d2)["status"], "paused");

    // restart outside the window: nothing starts, nothing is replayed
    app.shutdown().await;
    for l in app.engine.links() {
        if let Some(t) = l.tunnel.write().unwrap().take() {
            t.shutdown();
        }
    }
    drop(app);
    let app = start(&dir, "127.0.0.1:18122").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let s = state(&app).await;
    assert_eq!(dl(&s, &d1)["wait"], "schedule");
    assert_eq!(dl(&s, &d3)["wait"], "schedule");
    assert_eq!(dl(&s, &d2)["status"], "paused");
    for _ in 0..900 {
        if state(&app).await["links"].as_array().unwrap().iter().all(|l| l["usable"] == true) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // "Start now" runs one outside the window
    app.call("force_start", json!({"id": d3})).await.unwrap();
    wait_dl(&app, &d3, "forced start", |d| d["status"] == "running" && d["done"].as_u64().unwrap() > 0).await;
    assert_eq!(dl(&state(&app).await, &d1)["wait"], "schedule");

    // the window opens (turned off): waiting ones go back in line, one at a time
    app.call("set_download_settings", json!({"schedule": {"enabled": false, "days": [true, true, true, true, true, true, true], "start": 0, "end": 0}})).await.unwrap();
    wait_dl(&app, &d1, "back in line", |d| d["wait"].is_null()).await;
    let s = state(&app).await;
    let running = s["downloads"].as_array().unwrap().iter().filter(|d| d["status"] == "running").count();
    assert!(running <= 1, "the line's limit still holds (the forced one counts): {running}");

    // bulk: pause everything (one id is bogus: reported, the rest still done)
    let r = app.call("bulk_downloads", json!({"ids": [d1, d2, d3, "nope"], "action": "pause"})).await.unwrap();
    assert_eq!(r["done"], 3);
    assert_eq!(r["failed"].as_array().unwrap().len(), 1);
    let s = state(&app).await;
    for id in [&d1, &d2, &d3] {
        assert_eq!(dl(&s, id)["status"], "paused");
    }
    // resume all: the line takes them one at a time again
    app.call("set_download_settings", json!({"maxActiveHttp": 2})).await.unwrap();
    let r = app.call("bulk_downloads", json!({"ids": [d1, d2, d3], "action": "resume"})).await.unwrap();
    assert_eq!(r["done"], 3);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let s = state(&app).await;
    let running = [&d1, &d2, &d3].iter().filter(|id| dl(&s, id)["status"] == "running").count();
    assert_eq!(running, 2, "two at a time now");

    // remove: the job only, then the job and its file
    let done = wait_dl(&app, &d1, "first finished", |d| d["status"] == "done").await;
    let f1 = out.join(done["name"].as_str().unwrap());
    assert!(f1.exists());
    let r = app.call("bulk_downloads", json!({"ids": [d1], "action": "remove"})).await.unwrap();
    assert_eq!(r["done"], 1);
    assert!(f1.exists(), "removing the job keeps the file");
    let done = wait_dl(&app, &d2, "second finished", |d| d["status"] == "done").await;
    let f2 = out.join(done["name"].as_str().unwrap());
    app.call("bulk_downloads", json!({"ids": [d2, d3], "action": "remove", "deleteFiles": true})).await.unwrap();
    assert!(!f2.exists(), "asked to, the file goes too");
    assert!(state(&app).await["downloads"].as_array().unwrap().is_empty());
    app.shutdown().await;
}
