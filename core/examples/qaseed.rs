//! QA helper: seeds a multi-file "season pack" on 127.0.0.1:16881 (the test rig forwards
//! 10.9.9.9:6881 there) and writes its .torrent to /tmp/qa/Show.S01.torrent.
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let root = std::path::PathBuf::from("/tmp/qa/seed");
    let pack = root.join("Show.S01.1080p");
    std::fs::create_dir_all(pack.join("Extras"))?;
    let mk = |p: std::path::PathBuf, mb: usize, k: u8| std::fs::write(p, (0..mb << 20).map(|i| (i as u8).wrapping_mul(k)).collect::<Vec<u8>>());
    for e in 1..=6u8 {
        mk(pack.join(format!("Show.S01E0{e}.1080p.mkv")), 8, e)?;
        mk(pack.join(format!("Show.S01E0{e}.en.srt")), 1, e + 20)?;
    }
    mk(pack.join("Extras").join("Behind.the.Scenes.mkv"), 6, 40)?;
    mk(pack.join("Extras").join("Poster.jpg"), 1, 41)?;
    mk(pack.join("Show.S01.nfo"), 1, 42)?;
    let t = librqbit::create_torrent(
        &pack,
        librqbit::CreateTorrentOptions { name: None, trackers: vec!["udp://10.9.9.9:6969/announce".into()], piece_length: Some(256 << 10), ..Default::default() },
        &librqbit::spawn_utils::BlockingSpawner::new(4),
    )
    .await?;
    let bytes = t.as_bytes()?.to_vec();
    std::fs::write("/tmp/qa/Show.S01.torrent", &bytes)?;
    let s = librqbit::Session::new_with_opts(
        root.clone(),
        librqbit::SessionOptions {
            dht: None,
            disable_trackers: true,
            disable_local_service_discovery: true,
            listen: Some(librqbit::ListenerOptions { listen_addr: "127.0.0.1:16881".parse()?, ..Default::default() }),
            ..Default::default()
        },
    )
    .await?;
    s.add_torrent(librqbit::AddTorrent::from_bytes(bytes), Some(librqbit::AddTorrentOptions { overwrite: true, ..Default::default() })).await?;
    eprintln!("seeding /tmp/qa/Show.S01.torrent");
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    }
}
