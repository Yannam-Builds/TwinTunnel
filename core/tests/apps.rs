//! Routing by program, for real: a virtual adapter, two tunnels, and a network namespace standing in
//! for "the internet, reached directly" (203.0.113.2). Programs are copies of curl and Python under
//! names of their own, with no proxy settings. Needs root, WG_TEST_CONF0/1 and iproute2.
use serde_json::{json, Value};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use ttcore::api::App;

const NET: &str = "10.9.9.9";
const DIRECT: &str = "203.0.113.2";
const BIN: &str = "/usr/local/bin";

fn sh(cmd: &str) -> bool {
    Command::new("sh").args(["-c", cmd]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

async fn run(program: &str, args: &[&str]) -> (i32, String) {
    let o = tokio::process::Command::new(format!("{BIN}/{program}")).args(args).env_remove("http_proxy").kill_on_drop(true).output().await.unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Who answered a plain request by `program`: "tunnel0", "tunnel1", "direct", or curl's error number.
async fn get(program: &str, host: &str) -> String {
    let (code, out) = run(program, &["-s", "--max-time", "4", "--noproxy", "10.9.9.9,203.0.113.2", &format!("http://{host}/")]).await;
    if code != 0 {
        return format!("error {code}");
    }
    for who in ["tunnel0", "tunnel1", "direct"] {
        if out.contains(who) {
            return who.into();
        }
    }
    out
}

async fn many(program: &str, host: &str, n: usize) -> Vec<String> {
    let mut v = futures_util::future::join_all((0..n).map(|_| get(program, host))).await;
    v.sort();
    v.dedup();
    v
}

/// One datagram out, the answer back, from a program's own socket.
async fn udp(program: &str, host: &str, port: u16, len: usize) -> String {
    let py = format!("import socket;s=socket.socket(2,2);s.settimeout(2);s.sendto(b'x'*{len},('{host}',{port}));d,a=s.recvfrom(70000);print(d[:12].decode(),len(d),a[0])");
    run(program, &["-c", &py]).await.1.trim().to_string()
}

struct World;
impl World {
    fn new() -> World {
        drop(World);
        std::fs::write(
            "/tmp/tt-direct.py",
            r#"
import socket,threading,http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(s):
        b=b'direct '+s.client_address[0].encode() if s.path=='/' else b'z'*20000000
        s.send_response(200); s.send_header('Content-Length',str(len(b))); s.end_headers(); s.wfile.write(b)
    def log_message(s,*a): pass
def udp():
    u=socket.socket(2,2); u.bind(('',53000))
    while True:
        d,a=u.recvfrom(70000); u.sendto(b'echo-direct:'+d,a)
def reset():
    l=socket.socket(); l.setsockopt(1,2,1); l.bind(('',81)); l.listen()
    while True:
        c,_=l.accept(); c.recv(100); c.send(b'HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\npart'); c.setsockopt(1,13,b'\1\0\0\0\0\0\0\0'); c.close()
threading.Thread(target=udp,daemon=True).start(); threading.Thread(target=reset,daemon=True).start()
http.server.ThreadingHTTPServer(('',80),H).serve_forever()
"#,
        )
        .unwrap();
        let ok = sh("ip netns add ttdirect && ip link add ttd0 type veth peer name ttd1 && ip link set ttd1 netns ttdirect && ip addr add 203.0.0.1/16 dev ttd0 && ip link set ttd0 up && ip netns exec ttdirect sh -c 'ip addr add 203.0.113.2/16 dev ttd1; ip link set ttd1 up; ip link set lo up' && ip route add 10.9.9.0/25 dev ttd0 && ip netns exec ttdirect ip addr add 10.9.9.9/32 dev lo");
        assert!(ok, "couldn't set up the test networks");
        assert!(sh(&format!("cp $(command -v curl) {BIN}/ttchosen; cp $(command -v curl) {BIN}/ttother; cp $(readlink -f $(command -v python3)) {BIN}/ttpy; cp $(readlink -f $(command -v python3)) {BIN}/ttpyother")));
        assert!(sh("ip netns exec ttdirect python3 /tmp/tt-direct.py >/dev/null 2>&1 &"));
        assert!(sh(&format!("for i in $(seq 50); do {BIN}/ttother -s --noproxy {DIRECT} http://{DIRECT}/ && exit 0; sleep 0.1; done; exit 1")));
        World
    }
}
impl Drop for World {
    fn drop(&mut self) {
        sh("pkill -f '[t]t-direct.py'; ip link del ttd0; ip netns del ttdirect");
        sh(&format!("rm -f {BIN}/ttchosen {BIN}/ttother {BIN}/ttpy {BIN}/ttpyother"));
    }
}

async fn state(app: &App) -> Value {
    app.call("state", json!({})).await.unwrap()
}

async fn until(what: &str, secs: u64, mut f: impl AsyncFnMut() -> bool) {
    let t = Instant::now();
    while !f().await {
        assert!(t.elapsed() < Duration::from_secs(secs), "waited for: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn rule(app: &App, id: &str, program: &str, networks: &[&str], more: Value) -> String {
    let mut r = json!({"id": id, "name": program, "path": format!("{BIN}/{program}"), "networks": networks});
    for (k, v) in more.as_object().unwrap() {
        r[k] = v.clone();
    }
    let r = app.call("save_app_rule", json!({"rule": r})).await.unwrap();
    assert_eq!(r["needsAdmin"], false);
    r["id"].as_str().unwrap().into()
}

fn set(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn programs_go_where_they_are_told() {
    let (Ok(c0), Ok(c1)) = (std::env::var("WG_TEST_CONF0"), std::env::var("WG_TEST_CONF1")) else {
        eprintln!("skipped: set WG_TEST_CONF0/1");
        return;
    };
    if std::env::var("RUST_LOG").is_ok() {
        tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    }
    let _world = World::new();
    // SAFETY: nothing else reads the environment yet
    unsafe { std::env::set_var("TT_ROUTE_ONLY", "10.9.9.0/26,203.0.113.0/24") };
    let dir = std::env::temp_dir().join(format!("tt-apps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), json!({"listen": "127.0.0.1:18161"}).to_string()).unwrap();
    let app: Arc<App> = App::start(&dir).await.unwrap();
    let mut ids = vec![];
    for (n, a, c) in [("A", "eth0", Some(&c0)), ("B", "eth0", Some(&c1)), ("Wire", "ttd0", None)] {
        let conf = c.map(|c| std::fs::read_to_string(c).unwrap());
        ids.push(app.call("add_network", json!({"name": n, "adapter": a, "conf": conf})).await.unwrap()["id"].as_str().unwrap().to_string());
    }
    let (a, b, wire) = (ids[0].as_str(), ids[1].as_str(), ids[2].as_str());
    until("both tunnels", 60, async || state(&app).await["links"].as_array().unwrap().iter().take(2).all(|l| l["usable"] == true)).await;
    app.restore_system_wide().await;
    // (this address is served by both: through a tunnel, and directly)
    assert_eq!(get("ttchosen", NET).await, "direct", "no rules yet: nothing is routed");
    assert!(!std::path::Path::new("/sys/class/net/TwinTunnel").exists());

    // ---- one program, one network; everyone else as before
    let r = rule(&app, "", "ttchosen", &[a], json!({})).await;
    assert_eq!(many("ttchosen", NET, 12).await, set(&["tunnel0"]));
    assert_eq!(many("ttother", NET, 12).await, set(&["direct"]));
    assert_eq!(many("ttother", DIRECT, 12).await, set(&["direct"]));
    // it can't reach what its network can't: no quiet way round
    assert!(get("ttchosen", DIRECT).await.starts_with("error"));

    // ---- several networks: spread over them
    rule(&app, &r, "ttchosen", &[a, b], json!({})).await;
    assert_eq!(many("ttchosen", NET, 16).await, set(&["tunnel0", "tunnel1"]));

    // ---- a network without a VPN, picked by name, is used though others have one
    rule(&app, &r, "ttchosen", &[wire], json!({})).await;
    until("the wire", 20, async || get("ttchosen", NET).await == "direct").await;
    let s = state(&app).await;
    assert!(s["links"][2]["total"].as_u64().unwrap_or(1) > 0);

    // ---- its network paused: blocked at once and said so, or the normal way if that was allowed
    rule(&app, &r, "ttchosen", &[b], json!({})).await;
    app.call("update_network", json!({"id": b, "enabled": false})).await.unwrap();
    let t = Instant::now();
    assert_eq!(get("ttchosen", NET).await, "error 7", "refused, not left hanging");
    assert!(t.elapsed() < Duration::from_secs(1));
    let s = state(&app).await;
    assert_eq!(s["apps"][0]["error"], "Blocked: B is paused.");
    rule(&app, &r, "ttchosen", &[b], json!({"fallback": true})).await;
    assert_eq!(get("ttchosen", NET).await, "direct");
    app.call("update_network", json!({"id": b, "enabled": true})).await.unwrap();
    until("B is back", 60, async || state(&app).await["links"][1]["usable"] == true).await;
    assert_eq!(many("ttchosen", NET, 6).await, set(&["tunnel1"]));

    // ---- the far end's own answers come through as they are
    for who in ["ttother", "ttchosen"] {
        let host = if who == "ttother" { DIRECT } else { NET };
        let t = Instant::now();
        let (code, _) = run(who, &["-s", "--max-time", "6", "--noproxy", "10.9.9.9,203.0.113.2", &format!("http://{host}:9/")]).await;
        assert_eq!((who, code), (who, 7), "refused");
        assert!(t.elapsed() < Duration::from_secs(3));
    }
    let (code, out) = run("ttother", &["-s", "--max-time", "6", "--noproxy", "10.9.9.9,203.0.113.2", &format!("http://{DIRECT}:81/")]).await;
    assert_eq!((code, out.as_str()), (56, "part"), "a reset halfway is a reset");

    // ---- UDP: replies come back, long datagrams too
    rule(&app, "", "ttpy", &[a], json!({})).await;
    assert!(udp("ttpy", NET, 53000, 100).await.starts_with("echo-tunnel0"), "{}", udp("ttpy", NET, 53000, 100).await);
    for len in [1300, 1472, 1900] {
        assert_eq!(udp("ttpy", NET, 53000, len).await, format!("echo-tunnel0 {} {NET}", len + 13), "bigger than the tunnel's own packets");
    }
    assert_eq!(udp("ttpyother", NET, 53000, 100).await, format!("echo-direct: 112 {DIRECT}"), "answered from its other address, as that server does");
    assert_eq!(udp("ttpyother", DIRECT, 53000, 20000).await, format!("echo-direct: 20012 {DIRECT}"));
    assert_eq!(udp("ttpy", DIRECT, 53000, 100).await, "", "nothing round the tunnel");

    // ---- a UDP port passed from one program straight to another doesn't take the old one's way
    let send = |port: u16| format!("import socket;s=socket.socket(2,2);s.bind(('',{port}));s.settimeout(1.5)\nfor i in range(3):\n  s.sendto(b'x',('{NET}',53000))\n  try: print(s.recvfrom(99)[0].decode()); break\n  except Exception: pass");
    for i in 0..4 {
        assert!(run("ttpyother", &["-c", &send(45678)]).await.1.starts_with("echo-direct"), "{i}");
        assert!(run("ttpy", &["-c", &send(45678)]).await.1.starts_with("echo-tunnel0"), "{i}");
    }

    // ---- the selected launcher can't implicitly route a different executable
    let child = format!("import subprocess;print(subprocess.run(['{BIN}/ttother','-s','--max-time','4','--noproxy','10.9.9.9','http://{NET}/'],capture_output=True).stdout.decode())");
    let py = state(&app).await["apps"][1]["id"].as_str().unwrap().to_string();
    // Preserve the legacy persisted setting while demonstrating that it has no routing effect.
    rule(&app, &py, "ttpy", &[a], json!({"children": true})).await;
    assert!(run("ttpy", &["-c", &child]).await.1.contains("direct"));

    // ---- a big transfer arrives whole, both ways round, and is counted for the rule
    let before = state(&app).await["apps"][0]["total"].as_u64().unwrap();
    for (who, url) in [("ttchosen", format!("http://{NET}/file.bin")), ("ttother", format!("http://{DIRECT}/big"))] {
        let t = Instant::now();
        let (code, out) = run(who, &["-s", "--max-time", "60", "--noproxy", "10.9.9.9,203.0.113.2", "-o", "/dev/null", "-w", "%{size_download} %header{content-length}", &url]).await;
        let (got, said) = out.split_once(' ').unwrap();
        assert_eq!((code, got), (0, said));
        eprintln!("{who}: {got} bytes in {:?}", t.elapsed());
    }
    assert!(state(&app).await["apps"][0]["total"].as_u64().unwrap() - before > 1_000_000);

    // ---- changing a rule moves a running transfer; an unrelated change leaves it alone
    let long = |who: &'static str, host: &'static str, path: &'static str| {
        tokio::spawn(async move { run(who, &["-s", "--max-time", "25", "--limit-rate", "2M", "--noproxy", "10.9.9.9,203.0.113.2", "-o", "/dev/null", &format!("http://{host}{path}")]).await.0 })
    };
    let (mine, others) = (long("ttchosen", NET, "/huge.bin"), long("ttother", DIRECT, "/big"));
    until("the transfer shows", 5, async || state(&app).await["apps"][0]["by"][b] == 1).await;
    app.call("enable_app_rule", json!({"id": py, "on": false})).await.unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!mine.is_finished() && !others.is_finished(), "someone else's rule changed");
    rule(&app, &r, "ttchosen", &[a], json!({})).await;
    let t = Instant::now();
    assert_ne!(mine.await.unwrap(), 0, "cut off so it reconnects over the new network");
    assert!(t.elapsed() < Duration::from_secs(12)); // (curl first drains what had already arrived)
    assert_eq!(others.await.unwrap(), 0, "the other program never noticed");
    until("nothing left open", 10, async || state(&app).await["apps"][0]["active"] == 0).await;

    // ---- many at once
    let t = Instant::now();
    let v: Vec<_> = futures_util::future::join_all((0..150).map(|i| get(if i % 2 == 0 { "ttchosen" } else { "ttother" }, NET))).await;
    assert!(v.iter().enumerate().all(|(i, w)| w == if i % 2 == 0 { "tunnel0" } else { "direct" }), "{v:?}");
    eprintln!("150 programs at once: {:?}", t.elapsed());

    // ---- whole-PC mode with a rule on top: the rule still decides for its program
    app.call("system_wide", json!({"on": true})).await.unwrap();
    assert_eq!(state(&app).await["system"]["on"], true);
    assert_eq!(many("ttother", NET, 16).await, set(&["tunnel0", "tunnel1"]));
    assert_eq!(many("ttchosen", NET, 8).await, set(&["tunnel0"]));
    // a rule for that very address holds there too
    let site = app.call("save_rule", json!({"host": NET, "route": {"kind": "link", "id": b}})).await.unwrap()["id"].clone();
    assert_eq!(many("ttother", NET, 8).await, set(&["tunnel1"]));
    assert_eq!(many("ttchosen", NET, 4).await, set(&["tunnel0"]), "the program's own rule comes first");
    app.call("remove_rule", json!({"id": site})).await.unwrap();
    app.call("system_wide", json!({"on": false})).await.unwrap();
    assert_eq!(many("ttother", NET, 8).await, set(&["direct"]));

    // ---- the adapter disappears under it: noticed, and started again
    assert!(sh("ip link del TwinTunnel"));
    until("it comes back", 20, async || std::path::Path::new("/sys/class/net/TwinTunnel").exists()).await;
    until("and works", 10, async || get("ttchosen", NET).await == "tunnel0").await;
    assert_eq!(get("ttother", NET).await, "direct");

    // ---- nonsense is refused
    for bad in [json!({"path": "", "networks": [a]}), json!({"path": "/x", "networks": []}), json!({"path": "/x", "networks": ["gone"]}), json!({"path": format!("{BIN}/ttchosen"), "networks": [a]}), json!({"path": std::env::current_exe().unwrap(), "networks": [a]})] {
        assert!(app.call("save_app_rule", json!({"rule": bad})).await.is_err(), "{bad}");
    }

    // ---- off again: the adapter goes, everything is as it was
    let v = state(&app).await["apps"].as_array().unwrap().iter().map(|r| r["id"].clone()).collect::<Vec<_>>();
    for id in v {
        app.call("remove_app_rule", json!({"id": id})).await.unwrap();
    }
    assert!(!std::path::Path::new("/sys/class/net/TwinTunnel").exists());
    assert_eq!(get("ttchosen", NET).await, "direct");
    app.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
