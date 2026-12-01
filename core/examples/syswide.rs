//! Whole-PC mode, routed for 10.9.9.9 only (so this machine's other traffic is untouched):
//! plain curl, with no proxy settings, should come back from the tunnels.
use std::time::Duration;
use ttcore::engine::Engine;
use ttcore::system::SystemWide;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join("tt-sys");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("settings.json"), r#"{"listen":"127.0.0.1:18083"}"#)?;
    let e = Engine::start(&dir).await?;
    e.add_link("College", "eth0", Some(&std::fs::read_to_string(std::env::var("WG_TEST_CONF0")?)?)).await?;
    e.add_link("Phone", "eth0", Some(&std::fs::read_to_string(std::env::var("WG_TEST_CONF1")?)?)).await?;
    eprintln!("links added");
    while e.usable().len() < 2 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!("links up, starting whole-PC mode");
    let only = if std::env::var("FULL").is_ok() { None } else { Some(vec!["10.9.9.9/32".into()]) };
    let sw = SystemWide::start("127.0.0.1:18083", only).await?;
    println!("default via: {}", String::from_utf8_lossy(&std::process::Command::new("ip").args(["route", "get", "1.2.3.4"]).output()?.stdout).trim());
    eprintln!("whole-PC mode on");
    println!("route: {}", String::from_utf8_lossy(&std::process::Command::new("ip").args(["route", "get", "10.9.9.9"]).output()?.stdout).trim());
    for _ in 0..6 {
        let out = tokio::process::Command::new("curl").args(["-s", "--max-time", "8", "--noproxy", "*", "http://10.9.9.9/"]).output().await?;
        println!("plain curl -> {}", String::from_utf8_lossy(&out.stdout));
    }
    sw.stop();
    tokio::time::sleep(Duration::from_millis(300)).await;
    println!("after stop: {}", String::from_utf8_lossy(&std::process::Command::new("ip").args(["route", "get", "10.9.9.9"]).output()?.stdout).trim());
    Ok(())
}
