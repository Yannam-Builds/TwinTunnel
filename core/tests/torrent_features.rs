//! qBittorrent-style controls on top of the tunnel torrent path (same rig as torrent.rs):
//! a multi-file torrent added paused, one file skipped and one made high priority, a per-torrent
//! speed limit, the details panel (files, peers with their network, trackers, pieces), the
//! download queue (max 1 active), sharing after finishing, and the share-ratio stop.
use std::time::{Duration, Instant};
use ttcore::download::{Downloads, Status, View};
use ttcore::engine::Engine;

fn pattern(n: usize, seed: u32) -> Vec<u8> {
    (0..n).map(|i| ((i as u32).wrapping_mul(2654435761).wrapping_add(seed) >> 13) as u8).collect()
}

async fn make_torrent(path: &std::path::Path) -> Vec<u8> {
    librqbit::create_torrent(
        path,
        librqbit::CreateTorrentOptions { name: None, trackers: vec!["udp://10.9.9.9:6969/announce".into()], piece_length: Some(256 << 10), ..Default::default() },
        &librqbit::spawn_utils::BlockingSpawner::new(4),
    )
    .await
    .unwrap()
    .as_bytes()
    .unwrap()
    .to_vec()
}

fn view(d: &Downloads, id: &str) -> View {
    d.list().into_iter().find(|v| v.id == id).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn torrent_features() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped");
        return;
    };
    let _ = tracing_subscriber::fmt().with_env_filter(std::env::var("RUST_LOG").unwrap_or("ttcore=info".into())).with_test_writer().try_init();
    let dir = std::env::temp_dir().join(format!("tt-feat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let seed = dir.join("seed");
    let pack = seed.join("pack");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::write(pack.join("a-skip.bin"), pattern(6 << 20, 1)).unwrap();
    std::fs::write(pack.join("b-normal.bin"), pattern(6 << 20, 2)).unwrap();
    std::fs::write(pack.join("c-high.bin"), pattern(6 << 20, 3)).unwrap();
    std::fs::write(seed.join("second.bin"), pattern(3 << 20, 4)).unwrap();
    let t_pack = make_torrent(&pack).await;
    let t_second = make_torrent(&seed.join("second.bin")).await;

    let seeder = librqbit::Session::new_with_opts(
        seed.clone(),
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
    for t in [&t_pack, &t_second] {
        seeder
            .add_torrent(librqbit::AddTorrent::from_bytes(t.clone()), Some(librqbit::AddTorrentOptions { overwrite: true, ..Default::default() }))
            .await
            .unwrap();
    }

    let app = dir.join("app");
    std::fs::create_dir_all(&app).unwrap();
    let out = dir.join("out");
    std::fs::write(app.join("settings.json"), format!(r#"{{"listen":"127.0.0.1:18083","download_dir":{:?},"max_active_torrents":1}}"#, out.to_str().unwrap())).unwrap();
    let e = Engine::start(&app).await.unwrap();
    e.add_link("College", "eth0", Some(&std::fs::read_to_string(&c0).unwrap())).await.unwrap();
    e.add_link("Phone", "eth0", Some(&std::fs::read_to_string(&c1).unwrap())).await.unwrap();
    for _ in 0..100 {
        if e.usable().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let d = Downloads::start(e.clone()).await.unwrap();

    // added paused, so files can be chosen first
    let id = d.add_torrent_file("pack.torrent", t_pack, None, true).await.unwrap();
    assert_eq!(view(&d, &id).status, Status::Paused);
    let det = d.torrent_detail(&id).await.unwrap();
    let files = det["files"].as_array().unwrap();
    assert_eq!(files.len(), 3);
    let idx = |name: &str| files.iter().find(|f| f["path"].as_str().unwrap().ends_with(name)).unwrap()["index"].as_u64().unwrap() as usize;
    let (a, c) = (idx("a-skip.bin"), idx("c-high.bin"));
    d.set_file_priority(&id, &[a], 0).await.unwrap();
    d.set_file_priority(&id, &[c], 3).await.unwrap();
    assert!(d.set_file_priority(&id, &[0, 1, 2], 0).await.is_err(), "all skipped must be refused");
    assert_eq!(view(&d, &id).total, Some(12 << 20), "skipped file must not count");
    // 2 MB/s for this torrent
    d.set_limits(&id, 2 << 20, 0, None).unwrap();

    // the second torrent waits in line while the first runs
    d.resume(&id).await.unwrap();
    let id2 = d.add_torrent_file("second.torrent", t_second, None, false).await.unwrap();
    let v2 = view(&d, &id2);
    assert_eq!(v2.status, Status::Queued, "max 1 active");
    assert_eq!(v2.queue_pos, Some(1));

    let t0 = Instant::now();
    let mut peak = 0u64;
    let mut saw_peer_via = false;
    let mut saw_tracker = false;
    let mut saw_pieces = false;
    let mut c_first = None;
    loop {
        let v = view(&d, &id);
        assert!(v.status != Status::Failed, "{:?}", v.error);
        if t0.elapsed() > Duration::from_secs(2) {
            peak = peak.max(v.rate);
        }
        let det = d.torrent_detail(&id).await.unwrap();
        for p in det["peers"].as_array().unwrap() {
            saw_peer_via |= p["via"].as_str().is_some_and(|n| n == "College" || n == "Phone");
        }
        saw_tracker |= det["trackers"].as_array().unwrap().iter().any(|t| t["status"] == "Working");
        saw_pieces |= det["pieces"].as_array().is_some_and(|p| !p.is_empty());
        if c_first.is_none() {
            let f = det["files"].as_array().unwrap();
            let done = |i: usize| f[i]["done"].as_u64().unwrap();
            let b = 3 - a - c;
            if done(c) + done(b) > (2 << 20) {
                c_first = Some(done(c) >= done(b));
            }
        }
        if matches!(v.status, Status::Seeding | Status::Done) {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(40), "stuck: {v:?}");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let took = t0.elapsed().as_secs_f64();
    eprintln!("12 MB at a 2 MB/s limit took {took:.1}s, peak sample {} KB/s", peak >> 10);
    assert!(took > 4.5, "speed limit ignored ({took:.1}s)");
    assert!(saw_peer_via, "peer list should name the network");
    assert!(saw_tracker, "udp tracker should show as working");
    assert!(saw_pieces, "piece map should be there while running");
    assert_eq!(c_first, Some(true), "high priority file should come first");
    assert_eq!(view(&d, &id).status, Status::Seeding, "keeps sharing by default");
    let got = out.join("pack");
    assert_eq!(std::fs::read(got.join("c-high.bin")).unwrap(), pattern(6 << 20, 3));
    assert_eq!(std::fs::read(got.join("b-normal.bin")).unwrap(), pattern(6 << 20, 2));
    let skipped_len = std::fs::metadata(got.join("a-skip.bin")).map(|m| m.len()).unwrap_or(0);
    let skipped_ok = std::fs::read(got.join("a-skip.bin")).map(|b| b == pattern(6 << 20, 1)).unwrap_or(false);
    assert!(!skipped_ok, "skipped file was downloaded anyway ({skipped_len} bytes)");
    assert!(!got.join("a-skip.bin").exists(), "skipped file should not be left on disk ({skipped_len} bytes)");

    // the queued one starts once the first stops downloading
    let t1 = Instant::now();
    loop {
        let v = view(&d, &id2);
        if matches!(v.status, Status::Seeding | Status::Done) {
            break;
        }
        assert!(v.status != Status::Failed, "{:?}", v.error);
        assert!(t1.elapsed() < Duration::from_secs(25), "queued torrent never started: {v:?}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(std::fs::read(out.join("second.bin").join("second.bin")).unwrap(), pattern(3 << 20, 4));

    // share ratio: a limit of 0 is met at once, so it stops sharing
    d.set_limits(&id, 0, 0, Some(0.0)).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(view(&d, &id).status, Status::Done, "ratio limit should stop sharing");
    // and sharing again on request
    d.set_limits(&id, 0, 0, Some(-1.0)).unwrap();
    d.resume(&id).await.unwrap();
    assert_eq!(view(&d, &id).status, Status::Seeding);
    eprintln!("torrent features ok");
    let _ = std::fs::remove_dir_all(&dir);
}
