//! Adaptive streams against the old fixed four streams per network, on one fast and one slow
//! tunnel (the rig serves shaped.bin at ~2 MB/s per request through tunnel1), and on a server
//! that answers 503 past three requests at a time. Prints wall time, bytes per network, duplicate
//! bytes and peak memory; asserts the adaptive run is correct and not slower by more than 15%.
use serde_json::json;
use std::time::{Duration, Instant};
use ttcore::api::App;

fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()))
        .unwrap_or(0)
}

struct Run {
    secs: f64,
    per_link: Vec<u64>,
    dup: u64,
    peak_mib: u64,
}

async fn fetch(app: &App, url: &str, links: &[String]) -> Run {
    let t = Instant::now();
    let id = app.call("add_download", json!({ "source": url })).await.unwrap()["id"].as_str().unwrap().to_string();
    let mut peak = 0;
    let d = loop {
        peak = peak.max(rss_kib());
        let s = app.call("state", json!({})).await.unwrap();
        let d = s["downloads"].as_array().unwrap().iter().find(|d| d["id"] == id).unwrap().clone();
        assert_ne!(d["status"], "failed", "{d}");
        if d["status"] == "done" {
            break d;
        }
        assert!(t.elapsed() < Duration::from_secs(120), "too slow: {d}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let secs = t.elapsed().as_secs_f64();
    let per_link: Vec<u64> = links.iter().map(|l| d["per_link"][l].as_u64().unwrap_or(0)).collect();
    let dup = per_link.iter().sum::<u64>().saturating_sub(d["total"].as_u64().unwrap());
    app.call("remove_download", json!({ "id": id, "deleteFiles": true })).await.unwrap();
    Run { secs, per_link, dup, peak_mib: peak / 1024 }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn adaptive_streams_hold_their_own() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped: set WG_TEST_CONF0/1");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-adaptive-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("out")).unwrap();
    std::fs::write(dir.join("settings.json"), json!({"listen": "127.0.0.1:18131", "download_dir": dir.join("out")}).to_string()).unwrap();
    let app = App::start(&dir).await.unwrap();
    let mut links = vec![];
    for (n, c) in [("Fast", &c0), ("Slow", &c1)] {
        links.push(app.call("add_network", json!({"name": n, "adapter": "eth0", "conf": std::fs::read_to_string(c).unwrap()})).await.unwrap()["id"].as_str().unwrap().to_string());
    }
    for _ in 0..900 {
        if app.call("state", json!({})).await.unwrap()["links"].as_array().unwrap().iter().all(|l| l["usable"] == true) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for path in ["/shaped.bin", "/busy.bin"] {
        let url = format!("http://10.9.9.9{path}");
        // SAFETY: read by the downloader when a download starts; nothing else touches it
        unsafe { std::env::set_var("TT_FIXED_STREAMS", "4") };
        let fixed = fetch(&app, &url, &links).await;
        unsafe { std::env::remove_var("TT_FIXED_STREAMS") };
        let adaptive = fetch(&app, &url, &links).await;
        for (name, r) in [("fixed 4", &fixed), ("adaptive", &adaptive)] {
            eprintln!(
                "{path} {name}: {:.1}s, fast {} MB, slow {} MB, duplicates {} MB, peak {} MiB",
                r.secs,
                r.per_link[0] >> 20,
                r.per_link[1] >> 20,
                r.dup >> 20,
                r.peak_mib
            );
        }
        assert!(adaptive.secs < fixed.secs * 1.15 + 1.0, "adaptive is not meaningfully slower");
    }
    app.shutdown().await;
}
