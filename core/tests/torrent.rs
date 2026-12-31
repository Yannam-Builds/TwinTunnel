//! A torrent whose only tracker is a UDP tracker inside the tunnels, seeded by a librqbit on this
//! host that is reachable only through them (tttest/fakevpn forwards 10.9.9.9:6881 to it).
//! Recovery from a saved UDP-only magnet with no librqbit cache proves:
//! app-made UDP announce through a tunnel -> peers injected into librqbit ->
//! peer connections through the SOCKS balancer into the tunnels.
use sha2::{Digest, Sha256};
use std::time::Duration;
use ttcore::download::{Downloads, Status};
use ttcore::engine::Engine;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn torrent_through_tunnels() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped");
        return;
    };
    let _ = tracing_subscriber::fmt().with_env_filter(std::env::var("RUST_LOG").unwrap_or("ttcore=debug".into())).with_test_writer().try_init();
    let dir = std::env::temp_dir().join(format!("tt-tor-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let seed = dir.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    let mut data = vec![0u8; 24 << 20];
    for (i, b) in data.iter_mut().enumerate() {
        *b = (i.wrapping_mul(2654435761) >> 13) as u8;
    }
    let file = seed.join("payload.bin");
    std::fs::write(&file, &data).unwrap();
    let want = hex::encode(Sha256::digest(&data));

    let created = librqbit::create_torrent(
        &file,
        librqbit::CreateTorrentOptions { name: None, trackers: vec!["udp://10.9.9.9:6969/announce".into()], piece_length: Some(256 << 10), ..Default::default() },
        &librqbit::spawn_utils::BlockingSpawner::new(4),
    )
    .await
    .unwrap();
    let torrent = created.as_bytes().unwrap().to_vec();

    // the seeder: listens on 127.0.0.1:16881, no trackers, no DHT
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
    let seed_handle = seeder
        .add_torrent(librqbit::AddTorrent::from_bytes(torrent.clone()), Some(librqbit::AddTorrentOptions { output_folder: Some(seed.to_string_lossy().into()), overwrite: true, ..Default::default() }))
        .await
        .unwrap()
        .into_handle()
        .unwrap();

    // the app
    let app = dir.join("app");
    std::fs::create_dir_all(&app).unwrap();
    let out = dir.join("out");
    std::fs::write(app.join("settings.json"), format!(r#"{{"listen":"127.0.0.1:18082","download_dir":{:?}}}"#, out.to_str().unwrap())).unwrap();
    let e = Engine::start(&app).await.unwrap();
    e.add_link("College", "eth0", Some(&std::fs::read_to_string(&c0).unwrap())).await.unwrap();
    e.add_link("Phone", "eth0", Some(&std::fs::read_to_string(&c1).unwrap())).await.unwrap();
    for _ in 0..100 {
        if e.usable().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let hash = seed_handle.info_hash().as_string();
    let id = "recover-magnet";
    let dest = out.join("payload.bin");
    std::fs::create_dir_all(&dest).unwrap();
    let saved = serde_json::json!([{
        "id": id, "kind": "torrent", "name": "payload.bin", "dir": out, "total": data.len(),
        "status": "queued", "networks": [], "added": 0, "info_hash": hash, "file_prio": [1],
        "source": format!("magnet:?xt=urn:btih:{hash}&tr=udp%3A%2F%2F10.9.9.9%3A6969%2Fannounce"),
        "torrent_destination": dest
    }]);
    std::fs::write(app.join("downloads.json"), saved.to_string()).unwrap();
    assert!(!app.join("torrents-state").exists());
    let d = Downloads::start(e.clone()).await.unwrap();
    let t0 = std::time::Instant::now();
    loop {
        let v = d.list().into_iter().find(|v| v.id == id).unwrap();
        if matches!(v.status, Status::Done | Status::Seeding) {
            break;
        }
        assert!(v.status != Status::Failed, "{:?}", v.error);
        assert!(t0.elapsed() < Duration::from_secs(55), "stuck: {v:?}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let got = hex::encode(Sha256::digest(std::fs::read(out.join("payload.bin").join("payload.bin")).unwrap()));
    assert_eq!(got, want);
    let via: Vec<(String, u64)> = e.links().iter().map(|l| (l.name(), l.rx.load(std::sync::atomic::Ordering::Relaxed) >> 20)).collect();
    eprintln!("torrent done in {:.1}s through the tunnels, MB per network: {via:?}", t0.elapsed().as_secs_f64());
    let _ = std::fs::remove_dir_all(&dir);
}
