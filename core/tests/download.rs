//! HTTP downloads across two real tunnels (tttest/fakevpn serves the same 64 MB file on both).
use sha2::{Digest, Sha256};
use std::time::Duration;
use ttcore::download::{Downloads, Status};
use ttcore::engine::Engine;
use ttcore::link::LinkState;

const FILE_SHA: &str = "d745278d4f77ed7b6d724563c9eab84fcbb6321fd3795df74a9b02380a4cff31";
const SMALL_SHA: &str = "a1cb1bcb34431d0eb32645d7340a6556bd889d74bcbc7f1b47a56030690384ba";

fn sha(path: &std::path::Path) -> String {
    hex::encode(Sha256::digest(std::fs::read(path).unwrap()))
}

async fn wait(d: &Downloads, id: &str, want: Status, secs: u64) -> ttcore::download::View {
    for _ in 0..secs * 10 {
        let v = d.list().into_iter().find(|v| v.id == id).unwrap();
        if v.status == want {
            return v;
        }
        if v.status == Status::Failed {
            panic!("download failed: {:?}", v.error);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {want:?}: {:?}", d.list().into_iter().find(|v| v.id == id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn http_downloads_across_tunnels() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped");
        return;
    };
    let dir = std::env::temp_dir().join(format!("tt-dl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("out");
    std::fs::write(dir.join("settings.json"), format!(r#"{{"listen":"127.0.0.1:18081","download_dir":{:?}}}"#, out.to_str().unwrap())).unwrap();
    let e = Engine::start(&dir).await.unwrap();
    let a = e.add_link("College", "eth0", Some(&std::fs::read_to_string(&c0).unwrap())).await.unwrap();
    let b = e.add_link("Phone", "eth0", Some(&std::fs::read_to_string(&c1).unwrap())).await.unwrap();
    for _ in 0..100 {
        if e.links().iter().all(|l| matches!(l.state(), LinkState::Up | LinkState::NoInternet)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let d = Downloads::start(e.clone()).await.unwrap();

    // 64 MB over both networks, paused halfway and resumed
    let t0 = std::time::Instant::now();
    let id = d.add("http://10.9.9.9/file.bin", vec![], None, false).await.unwrap();
    for _ in 0..200 {
        let v = d.list().into_iter().find(|v| v.id == id).unwrap();
        if v.done > 16 << 20 || v.status == Status::Done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    d.pause(&id).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mid = d.list().into_iter().find(|v| v.id == id).unwrap();
    eprintln!("paused at {} MB", mid.done >> 20);
    d.resume(&id).await.unwrap();
    let v = wait(&d, &id, Status::Done, 120).await;
    let secs = t0.elapsed().as_secs_f64();
    let path = d.path_of(&id).unwrap();
    assert_eq!(path.file_name().unwrap(), "test file.bin", "name comes from Content-Disposition");
    assert_eq!(sha(&path), FILE_SHA, "merged file must be byte-identical");
    let split: Vec<(String, u64)> = v.per_link.iter().map(|(k, n)| (if *k == a { "College".into() } else if *k == b { "Phone".into() } else { k.clone() }, *n >> 20)).collect();
    eprintln!("64 MB in {secs:.1}s, split MB: {split:?}");
    assert!(v.per_link.get(&a).copied().unwrap_or(0) > 4 << 20 && v.per_link.get(&b).copied().unwrap_or(0) > 4 << 20, "both networks should carry a share");

    // pinned to one network only
    let id2 = d.add("http://10.9.9.9/file.bin", vec![b.clone()], None, false).await.unwrap();
    let v2 = wait(&d, &id2, Status::Done, 120).await;
    assert_eq!(v2.per_link.keys().cloned().collect::<Vec<_>>(), vec![b.clone()]);
    assert_eq!(d.path_of(&id2).unwrap().file_name().unwrap(), "test file (1).bin", "no overwrite");
    assert_eq!(sha(&d.path_of(&id2).unwrap()), FILE_SHA);

    // a server without range support: one stream
    let id3 = d.add("http://10.9.9.9/norange.bin", vec![], None, false).await.unwrap();
    let v3 = wait(&d, &id3, Status::Done, 60).await;
    assert!(!v3.ranges);
    assert_eq!(sha(&d.path_of(&id3).unwrap()), SMALL_SHA);
    eprintln!("all HTTP download checks passed");
    let _ = std::fs::remove_dir_all(&dir);
}
