use std::path::Path;
use ttcore::download::{Downloads, Status};
use ttcore::engine::Engine;

async fn fixture_file(file: &Path) -> Vec<u8> {
    librqbit::create_torrent(file, librqbit::CreateTorrentOptions::default(), &librqbit::spawn_utils::BlockingSpawner::new(2))
        .await.unwrap().as_bytes().unwrap().to_vec()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn single_file_torrents_use_unique_folders_and_restore_the_chosen_path() {
    let dir = std::env::temp_dir().join(format!("tt-folder-test-{}", uuid::Uuid::new_v4()));
    let app = dir.join("app");
    let source = dir.join("synthetic.bin");
    let chosen = dir.join("chosen");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("settings.json"), br#"{"listen":"127.0.0.1:0"}"#).unwrap();
    std::fs::write(&source, b"example payload").unwrap();
    let first = fixture_file(&source).await;
    std::fs::write(&source, b"another payload").unwrap();
    let second = fixture_file(&source).await;

    let engine = Engine::start(&app).await.unwrap();
    let downloads = Downloads::start(engine).await.unwrap();
    let destination = Some(chosen.to_string_lossy().into_owned());
    let first_id = downloads.add_torrent_file("fixture.torrent", first.clone(), destination.clone(), true).await.unwrap();
    let second_id = downloads.add_torrent_file("fixture2.torrent", second, destination.clone(), true).await.unwrap();
    let one = downloads.path_of(&first_id).unwrap();
    let two = downloads.path_of(&second_id).unwrap();
    assert_eq!(one.parent(), Some(chosen.as_path()));
    assert_eq!(two.parent(), Some(chosen.as_path()));
    assert_ne!(one, two);
    assert!(one.is_dir() && two.is_dir());
    assert!(downloads.add_torrent_file("duplicate.torrent", first, destination, true).await.is_err());
    assert_eq!(downloads.list().len(), 2);

    let restored = Downloads::start(Engine::start(&app).await.unwrap()).await.unwrap();
    assert_eq!(restored.path_of(&first_id).unwrap(), one);
    assert_eq!(restored.path_of(&second_id).unwrap(), two);
    assert!(restored.list().iter().all(|item| item.status == Status::Paused));
}
