//! Every setting the app can change is still there after a restart, and a damaged settings
//! file falls back to the last good copy instead of resetting everything.
use ttcore::engine::Engine;

#[tokio::test]
async fn settings_survive_restart() {
    let dir = std::env::temp_dir().join(format!("tt-persist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), r#"{"listen":"127.0.0.1:18091"}"#).unwrap();
    {
        let e = Engine::start(&dir).await.unwrap();
        e.set_allow_direct(true).await.unwrap();
        e.set_download_dir(Some("/tmp/somewhere".into())).unwrap();
        e.update_settings(|s| {
            s.torrent_down_limit = 5 << 20;
            s.torrent_up_limit = 1 << 20;
            s.max_active_torrents = 7;
            s.seed_ratio = Some(1.5);
        })
        .unwrap();
        let id = e.add_link("College", "eth0", None).await.unwrap();
        e.update_link(&id, ttcore::engine::LinkPatch { name: Some("Uni".into()), enabled: Some(false), weight: Some(2.0), color: Some("#f472b6".into()), ..Default::default() }).unwrap();
        e.set_listen("127.0.0.1:18092").await.unwrap();
    }
    let check = |e: &Engine| {
        let s = e.settings();
        assert!(s.allow_direct);
        assert_eq!(s.download_dir.as_deref(), Some("/tmp/somewhere"));
        assert_eq!((s.torrent_down_limit, s.torrent_up_limit, s.max_active_torrents, s.seed_ratio), (5 << 20, 1 << 20, 7, Some(1.5)));
        assert_eq!(s.listen, "127.0.0.1:18092");
        let l = &s.links[0];
        assert_eq!((l.name.as_str(), l.enabled, l.weight, l.color.as_str()), ("Uni", false, 2.0, "#f472b6"));
    };
    let e = Engine::start(&dir).await.unwrap();
    check(&e);
    // one more save so a .bak of the good state exists, then damage the main file
    e.set_allow_direct(true).await.unwrap();
    drop(e);
    std::fs::write(dir.join("settings.json"), b"{ \"listen\": \"127.0.0.1:18092\", \"allow_direct\": tru").unwrap();
    let e = Engine::start(&dir).await.unwrap();
    check(&e);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn backup_round_trip() {
    let dir = std::env::temp_dir().join(format!("tt-backup-{}", std::process::id()));
    let other = std::env::temp_dir().join(format!("tt-backup2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), r#"{"listen":"127.0.0.1:18093"}"#).unwrap();
    let conf = "[Interface]\nPrivateKey = AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=\nAddress = 10.0.0.2/32\n\n[Peer]\nPublicKey = aGVsbG8gd29ybGQgdGhpcyBpcyAzMiBieXRlcyEhISE=\nEndpoint = 127.0.0.1:51820\nAllowedIPs = 0.0.0.0/0\n";
    std::fs::write(dir.join("downloads.json"), "[]").unwrap();
    let file = dir.join("mine.ttbackup");
    let games = std::env::temp_dir().join("tt-games").to_string_lossy().into_owned();
    {
        let e = Engine::start(&dir).await.unwrap();
        e.add_link("College", "eth0", Some(conf)).await.unwrap();
        e.update_settings(|s| s.max_active_torrents = 5).unwrap();
        e.set_download_dir(Some(games.clone())).unwrap();
        let m = ttcore::backup::export(&dir, &file, true).unwrap();
        assert_eq!(m.networks, 1);
    }
    // restore on a "different PC" that already has its own settings
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("settings.json"), r#"{"listen":"127.0.0.1:18094","max_active_torrents":1}"#).unwrap();
    assert_eq!(ttcore::backup::inspect(&file).unwrap().networks, 1);
    std::fs::write(other.join("downloads.json"), "[]").unwrap();
    let saved = ttcore::backup::import(&other, &file).unwrap();
    assert!(saved.exists(), "the settings it replaced are kept");
    let e = Engine::start(&other).await.unwrap();
    let s = e.settings();
    assert_eq!(s.max_active_torrents, 5);
    assert_eq!(s.download_dir.as_deref(), Some(games.as_str()));
    assert_eq!(s.links.len(), 1);
    assert_eq!(e.link_conf_text(&s.links[0].id).is_some(), true, "VPN config restored");
    // something that isn't a backup is refused and changes nothing
    std::fs::write(other.join("junk.ttbackup"), b"not a zip").unwrap();
    assert!(ttcore::backup::import(&other, &other.join("junk.ttbackup")).is_err());
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other);
}
