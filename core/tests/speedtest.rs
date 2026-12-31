//! The speed test, end to end through two real tunnels (rig/fakevpn plays the test server).
use std::time::Duration;
use ttcore::api::App;
use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn measures_every_network() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped");
        return;
    };
    // SAFETY: set before the engine starts any thread that reads the environment.
    unsafe { std::env::set_var("TT_SPEEDTEST_BASE", "http://10.9.9.9") };
    let dir = std::env::temp_dir().join(format!("tt-st-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), r#"{"listen":"127.0.0.1:18093"}"#).unwrap();
    let app = App::start(&dir).await.unwrap();
    for (n, c) in [("A", &c0), ("B", &c1)] {
        app.call("add_network", json!({ "name": n, "adapter": "eth0", "conf": std::fs::read_to_string(c).unwrap() })).await.unwrap();
    }
    for _ in 0..300 {
        let s = app.call("state", json!({})).await.unwrap();
        if s["links"].as_array().unwrap().iter().all(|l| l["usable"] == true) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let s = app.call("state", json!({})).await.unwrap();
    eprintln!("links: {}", s["links"].as_array().unwrap().iter().map(|l| format!("{} {} {}", l["name"], l["state"], l["adapter"])).collect::<Vec<_>>().join(", "));
    eprintln!("adapters: {}", s["adapters"]);
    app.call("speedtest_start", json!({})).await.unwrap();
    assert!(app.call("speedtest_start", json!({})).await.is_err(), "only one at a time");
    let mut saw_live = false;
    let st = loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let st = app.call("speedtest_status", json!({})).await.unwrap();
        if st["phase"] == "download" && st["links"][0]["down"].as_u64().unwrap_or(0) > 0 {
            saw_live = true;
        }
        if st["running"] == false {
            break st;
        }
    };
    eprintln!("{}", serde_json::to_string_pretty(&st).unwrap());
    assert!(saw_live, "live numbers while it runs");
    assert_eq!(st["phase"], "done");
    assert!(st["error"].is_null());
    for l in st["links"].as_array().unwrap() {
        assert!(l["error"].is_null(), "{l}");
        assert!(l["pingMs"].as_u64().is_some());
        assert!(l["down"].as_u64().unwrap() > 100_000, "download measured: {l}");
        assert!(l["up"].as_u64().unwrap() > 100_000, "upload measured: {l}");
    }

    // weights from the result: a preview first, nothing changes until it's applied
    let before: Vec<f64> = app.call("state", json!({})).await.unwrap()["links"].as_array().unwrap().iter().map(|l| l["weight"].as_f64().unwrap()).collect();
    let preview = app.call("speedtest_weights", json!({})).await.unwrap();
    eprintln!("proposed weights: {preview}");
    assert_eq!(preview.as_array().unwrap().len(), 2);
    for r in preview.as_array().unwrap() {
        let w = r["proposed"].as_f64().unwrap();
        assert!((0.25..=4.0).contains(&w) && (w * 4.0).fract() == 0.0, "{r}");
    }
    let after_preview: Vec<f64> = app.call("state", json!({})).await.unwrap()["links"].as_array().unwrap().iter().map(|l| l["weight"].as_f64().unwrap()).collect();
    assert_eq!(before, after_preview, "a preview changes nothing");
    let mut weights = serde_json::Map::new();
    for r in preview.as_array().unwrap() {
        weights.insert(r["id"].as_str().unwrap().into(), r["proposed"].clone());
    }
    app.call("apply_weights", json!({ "weights": weights })).await.unwrap();
    let applied: Vec<f64> = app.call("state", json!({})).await.unwrap()["links"].as_array().unwrap().iter().map(|l| l["weight"].as_f64().unwrap()).collect();
    let want: Vec<f64> = preview.as_array().unwrap().iter().map(|r| r["proposed"].as_f64().unwrap()).collect();
    assert_eq!(applied, want);

    // one network only, stopped part-way: it ends at once and says so
    let one = st["links"][0]["id"].as_str().unwrap().to_string();
    app.call("speedtest_start", json!({ "id": one })).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let t = std::time::Instant::now();
    app.call("speedtest_stop", json!({})).await.unwrap();
    let st = loop {
        let st = app.call("speedtest_status", json!({})).await.unwrap();
        if st["running"] == false {
            break st;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(t.elapsed() < Duration::from_secs(2), "stops promptly");
    assert_eq!(st["cancelled"], true);
    assert_eq!(st["links"].as_array().unwrap().len(), 1);
    assert!(app.call("speedtest_weights", json!({})).await.unwrap().as_array().unwrap().is_empty(), "one network: nothing to compare");

    // a server that isn't there: the test fails clearly instead of reporting 0
    unsafe { std::env::set_var("TT_SPEEDTEST_BASE", "http://10.9.9.9:81") };
    app.call("speedtest_start", json!({})).await.unwrap();
    let st = loop {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let st = app.call("speedtest_status", json!({})).await.unwrap();
        if st["running"] == false {
            break st;
        }
    };
    assert!(st["error"].is_string(), "{st}");
    assert!(st["links"].as_array().unwrap().iter().all(|l| l["error"].is_string()));
}
