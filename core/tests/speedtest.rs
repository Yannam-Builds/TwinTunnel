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
}
