//! Benchmark helper: eight librqbit seeders of one payload on 127.0.0.1:16881-16888, reachable
//! from the rig's tunnels as 10.9.9.9:6881-6888. Writes the .torrent next to the payload.
//! `cargo run --release -p ttcore --example seeders -- <dir> <MiB>`
use std::time::Duration;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("dir"));
    let mib: usize = args.next().and_then(|m| m.parse().ok()).unwrap_or(512);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("payload.bin");
    if std::fs::metadata(&file).map(|m| m.len() as usize != mib << 20).unwrap_or(true) {
        use std::io::Write;
        let mut f = std::io::BufWriter::new(std::fs::File::create(&file).unwrap());
        let mut block = vec![0u8; 1 << 20];
        for i in 0..mib {
            for (j, b) in block.iter_mut().enumerate() {
                *b = ((i * 31 + j).wrapping_mul(2654435761) >> 13) as u8;
            }
            f.write_all(&block).unwrap();
        }
    }
    let created = librqbit::create_torrent(
        &file,
        librqbit::CreateTorrentOptions { name: None, trackers: vec!["udp://10.9.9.9:6969/announce".into()], piece_length: Some(1 << 20), ..Default::default() },
        &librqbit::spawn_utils::BlockingSpawner::new(4),
    )
    .await
    .unwrap();
    let torrent = created.as_bytes().unwrap().to_vec();
    std::fs::write(dir.join("payload.torrent"), &torrent).unwrap();
    let mut sessions = vec![];
    for i in 0..8u16 {
        let s = librqbit::Session::new_with_opts(
            dir.join(format!("s{i}")),
            librqbit::SessionOptions {
                dht: None,
                disable_trackers: true,
                disable_local_service_discovery: true,
                listen: Some(librqbit::ListenerOptions { listen_addr: format!("127.0.0.1:{}", 16881 + i).parse().unwrap(), ..Default::default() }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        s.add_torrent(librqbit::AddTorrent::from_bytes(torrent.clone()), Some(librqbit::AddTorrentOptions { output_folder: Some(dir.to_string_lossy().into()), overwrite: true, ..Default::default() }))
            .await
            .unwrap();
        sessions.push(s);
    }
    println!("seeding");
    loop {
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}
