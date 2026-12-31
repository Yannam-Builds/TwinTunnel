//! Adding a magnet mustn't make the app stutter: a torrent of thousands of files is added while a
//! probe asks for the app's state 20 times a second, the way the window does, and another measures
//! how late the runtime wakes a sleeping task.
//!
//! Needs the rig (DEAD_PEERS=800 for a realistic swarm) and ports 16881 free. Ignored by default:
//! `cargo test --release -p ttcore --test smooth -- --ignored --nocapture`
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use ttcore::api::App;

const FILES: usize = 4000;

fn worst(name: &str, mut v: Vec<Duration>) -> Duration {
    v.sort();
    let at = |p: f64| v[((v.len() - 1) as f64 * p) as usize];
    eprintln!("{name}: n={} median {:?} p95 {:?} p99 {:?} worst {:?}", v.len(), at(0.5), at(0.95), at(0.99), at(1.0));
    at(1.0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn adding_a_big_magnet_keeps_the_app_responsive() {
    let Ok(c0) = std::env::var("WG_TEST_CONF0") else {
        eprintln!("smooth: set WG_TEST_CONF0");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-smooth-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let seed = dir.join("seed/Pack");
    for i in 0..FILES {
        let sub = seed.join(format!("Folder {}", i % 40));
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join(format!("File {i}.bin")), vec![(i % 251) as u8; 3000]).unwrap();
    }
    let made = librqbit::create_torrent(
        &seed,
        librqbit::CreateTorrentOptions { name: None, trackers: vec!["udp://10.9.9.9:6969/announce".into()], piece_length: Some(65536), ..Default::default() },
        &librqbit::spawn_utils::BlockingSpawner::new(2),
    )
    .await
    .unwrap();
    let hash = made.info_hash().as_string();
    // the seeder has its own runtime on its own threads, so it doesn't slow the app's
    let (bytes, sdir) = (made.as_bytes().unwrap().to_vec(), dir.join("seed"));
    let (ready_tx, ready) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        rt.block_on(async {
            let s = librqbit::Session::new_with_opts(
                sdir.join("s"),
                librqbit::SessionOptions {
                    dht: None,
                    disable_trackers: true,
                    disable_local_service_discovery: true,
                    listen: Some(librqbit::ListenerOptions { listen_addr: "127.0.0.1:16881".parse().unwrap(), ..Default::default() }),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            let h = s
                .add_torrent(librqbit::AddTorrent::from_bytes(bytes), Some(librqbit::AddTorrentOptions { output_folder: Some(sdir.join("Pack").to_string_lossy().into()), overwrite: true, ..Default::default() }))
                .await
                .unwrap()
                .into_handle()
                .unwrap();
            h.wait_until_completed().await.unwrap();
            let _ = ready_tx.send(());
            std::future::pending::<()>().await;
        });
    });
    ready.await.unwrap();

    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(dir.join("settings.json"), json!({"listen": "127.0.0.1:18402", "download_dir": out}).to_string()).unwrap();
    let app = App::start(&dir).await.unwrap();
    app.call("add_network", json!({"name": "A", "adapter": "eth0", "conf": std::fs::read_to_string(&c0).unwrap()})).await.unwrap();
    while app.engine.usable().is_empty() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let stop = Arc::new(AtomicBool::new(false));
    let (state, late) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(vec![])));
    let probe = {
        let (app, stop, state) = (app.clone(), stop.clone(), state.clone());
        tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                let t = Instant::now();
                app.call("state", json!({})).await.unwrap();
                state.lock().unwrap().push(t.elapsed());
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
    };
    let ticks = {
        let (stop, late) = (stop.clone(), late.clone());
        tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                let t = Instant::now();
                tokio::time::sleep(Duration::from_millis(5)).await;
                late.lock().unwrap().push(t.elapsed().saturating_sub(Duration::from_millis(5)));
            }
        })
    };
    tokio::time::sleep(Duration::from_secs(1)).await;

    // one tracker answers, one never does (10.77.0.1 swallows everything)
    let magnet = format!("magnet:?xt=urn:btih:{hash}&tr=udp%3A%2F%2F10.9.9.9%3A6969%2Fannounce&tr=udp%3A%2F%2F10.77.0.1%3A6969%2Fannounce");
    let t = Instant::now();
    let r = app.call("add_download", json!({"source": magnet, "networks": [], "paused": true})).await.unwrap();
    let added = t.elapsed();
    let id = r["id"].as_str().unwrap().to_string();
    let t = Instant::now();
    let detail = app.call("torrent_detail", json!({"id": id})).await.unwrap();
    eprintln!("file list after {added:?}, then details in {:?}", t.elapsed());
    assert_eq!(detail["files"].as_array().unwrap().len(), FILES);
    let created = walk(&out);
    eprintln!("files on disk before anything was picked: {created}");
    // pick ten files and start
    app.call("set_file_priority", json!({"id": id, "files": (10..FILES).collect::<Vec<_>>(), "priority": 0})).await.unwrap();
    app.call("resume_download", json!({"id": id})).await.unwrap();
    let t = Instant::now();
    loop {
        let v = app.downloads.list().remove(0);
        if v.status == ttcore::download::Status::Seeding {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(120), "{v:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!("ten files done after {:?}", t.elapsed());
    tokio::time::sleep(Duration::from_secs(2)).await;
    stop.store(true, Ordering::Relaxed);
    let _ = tokio::join!(probe, ticks);
    let s = worst("state", state.lock().unwrap().clone());
    let l = worst("wake-up delay", late.lock().unwrap().clone());
    let left = walk(&out);
    eprintln!("files on disk at the end: {left}");
    app.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    if std::env::var("SMOOTH_REPORT").is_err() {
        assert_eq!(created, 0, "nothing is written before files are picked");
        assert!(left >= 10 && left < 200, "only picked files (and what shares their pieces): {left}");
        assert!(s < Duration::from_millis(150), "the window waited {s:?} for the app's state");
        assert!(l < Duration::from_millis(150), "a task was woken {l:?} late");
    }
}

fn walk(d: &std::path::Path) -> usize {
    std::fs::read_dir(d).map(|r| r.flatten().map(|e| if e.path().is_dir() { walk(&e.path()) } else { 1 }).sum()).unwrap_or(0)
}
