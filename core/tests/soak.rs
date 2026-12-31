//! Memory soak: a torrent kept running for SOAK_SECS (default 240) through both rig tunnels,
//! re-added each time it finishes, with the diagnostics snapshot printed every 10 s.
//!
//!   start `--example seeders <dir> <MiB>` first; TT_SEED=<dir>
//!   rig: DEAD_PEERS=n in fakevpn's environment adds n stale peers to every announce
//!   SOAK_OUT=<dir>   where the torrent saves (e.g. a small tmpfs, to see what a full or failing
//!                    disk does); default a temp folder
//!
//! Ignored by default: `cargo test --release -p ttcore --test soak -- --ignored --nocapture`
use serde_json::json;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use ttcore::api::App;
use ttcore::download::Status;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seeding_torrent_keeps_a_bounded_peer_table_under_address_churn() {
    use librqbit::{AddTorrent, AddTorrentOptions, BoxPeerRead, BoxPeerWrite, ConnectionOptions, PeerConnector, Session, SessionOptions, create_torrent};
    use std::net::SocketAddr;
    use std::sync::Arc;

    struct OfflinePeers;
    impl PeerConnector for OfflinePeers {
        fn connect(&self, _: SocketAddr) -> futures_util::future::BoxFuture<'static, std::io::Result<(BoxPeerRead, BoxPeerWrite)>> {
            Box::pin(async { Err(std::io::ErrorKind::ConnectionRefused.into()) })
        }
    }

    let dir = std::env::temp_dir().join(format!("tt-peer-soak-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("synthetic.bin");
    std::fs::write(&file, b"synthetic test payload").unwrap();
    let torrent = create_torrent(&file, Default::default(), &librqbit::spawn_utils::BlockingSpawner::new(1)).await.unwrap();
    let session = Session::new_with_opts(dir.clone(), SessionOptions {
        dht: None,
        disable_trackers: true,
        disable_local_service_discovery: true,
        connect: Some(ConnectionOptions { enable_tcp: false, connector: Some(Arc::new(OfflinePeers)), ..Default::default() }),
        ..Default::default()
    }).await.unwrap();
    let handle = session.add_torrent(AddTorrent::from_bytes(torrent.as_bytes().unwrap().to_vec()), Some(AddTorrentOptions {
        overwrite: true,
        ..Default::default()
    })).await.unwrap().into_handle().unwrap();
    tokio::time::timeout(Duration::from_secs(10), handle.wait_until_completed()).await.unwrap().unwrap();
    let live = handle.live().unwrap();
    let mut admitted = 0;
    for batch in 0..96 {
        for offset in 0..64 {
            let addr = SocketAddr::from(([192, 0, 2, 1], 1 + batch * 64 + offset));
            admitted += live.add_peer_if_not_seen(addr).unwrap() as usize;
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let p = live.stats_snapshot().peer_stats;
                assert!(p.seen <= 2048);
                if p.not_needed == p.seen && p.queued == 0 && p.connecting == 0 { break; }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();
    }
    let peers = live.stats_snapshot().peer_stats;
    assert!(admitted > 4096);
    assert_eq!(peers.seen, 2048);
    assert_eq!(peers.not_needed, peers.seen);
    session.stop().await;
    drop(live);
    drop(handle);
    drop(session);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn soak() {
    let (Ok(c0), Ok(c1), Ok(seed)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1"), std::env::var("TT_SEED")) else {
        eprintln!("soak: set WG_TEST_CONF0/1 and TT_SEED");
        return;
    };
    let secs: u64 = std::env::var("SOAK_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(240);
    let dir = std::env::temp_dir().join(format!("tt-soak-{}", std::process::id()));
    let out = std::env::var("SOAK_OUT").map(PathBuf::from).unwrap_or_else(|_| dir.join("out"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let _ = std::fs::create_dir_all(&out);
    std::fs::write(dir.join("settings.json"), json!({"listen": "127.0.0.1:18401", "download_dir": out}).to_string()).unwrap();
    let app = App::start(&dir).await.unwrap();
    for (n, c) in [("A", &c0), ("B", &c1)] {
        app.call("add_network", json!({"name": n, "adapter": "eth0", "conf": std::fs::read_to_string(c).unwrap()})).await.unwrap();
    }
    for _ in 0..200 {
        if app.engine.usable().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let torrent = std::fs::read(PathBuf::from(&seed).join("payload.torrent")).unwrap();
    let t0 = Instant::now();
    let mut id = app.downloads.add_torrent_file("payload.torrent", torrent.clone(), None, false).await.unwrap();
    let (mut rounds, mut next_diag, mut first, mut peak) = (0, Duration::ZERO, 0u64, 0u64);
    while t0.elapsed() < Duration::from_secs(secs) {
        if t0.elapsed() >= next_diag {
            let (m, lines) = ttcore::diag::snapshot(&app);
            let v = app.downloads.list().into_iter().find(|v| v.id == id);
            eprintln!("[{:>4}s] {}", t0.elapsed().as_secs(), lines.join("\n        "));
            if let Some(v) = v {
                eprintln!("        download {:?} {} MiB {}", v.status, v.done >> 20, v.error.unwrap_or_default());
            }
            if first == 0 {
                first = m.private;
            }
            peak = peak.max(m.private);
            next_diag += Duration::from_secs(10);
        }
        let v = app.downloads.list().into_iter().find(|v| v.id == id).unwrap();
        if matches!(v.status, Status::Done | Status::Seeding) {
            rounds += 1;
            app.call("remove_download", json!({"id": id, "deleteFiles": true})).await.unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
            id = app.downloads.add_torrent_file("payload.torrent", torrent.clone(), None, false).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let (m, lines) = ttcore::diag::snapshot(&app);
    eprintln!("[end] {}", lines.join("\n      "));
    eprintln!("soak: {rounds} full downloads in {secs} s; private {} MiB at first, peak {} MiB, end {} MiB", first >> 20, peak.max(m.private) >> 20, m.private >> 20);
    app.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
