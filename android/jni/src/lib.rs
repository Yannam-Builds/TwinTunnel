//! The Android app talks to the engine through five calls on `app.twintunnel.Native`. Everything
//! else goes through `call`, the same command set the desktop app uses, so both stay in step.

#[path = "../../../app/src-tauri/src/log_file.rs"]
mod log_file;

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;
use serde_json::{json, Value};
use std::os::fd::{FromRawFd, OwnedFd};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use ttcore::api::App;

struct Core {
    rt: tokio::runtime::Runtime,
    app: Arc<App>,
}

static CORE: OnceLock<Core> = OnceLock::new();

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

fn out(env: &mut JNIEnv, s: String) -> jstring {
    env.new_string(s).map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// A Rust panic must not cross into Java: it becomes an error answer instead.
fn guard(f: impl FnOnce() -> String) -> String {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| json!({ "ok": false, "error": "internal error (see the log)" }).to_string())
}

fn answer(r: anyhow::Result<Value>) -> String {
    match r {
        Ok(v) => json!({ "ok": true, "value": v }).to_string(),
        Err(e) => json!({ "ok": false, "error": format!("{e:#}") }).to_string(),
    }
}

fn start(dir: PathBuf, log_dir: PathBuf) -> anyhow::Result<()> {
    if CORE.get().is_some() {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    // The local log is private. Settings shares a separate report built from counters.
    std::fs::create_dir_all(&log_dir)?;
    let log = log_file::LogFile::open(log_dir.join("twintunnel.log"), log_dir.join("twintunnel.old.log"), 4 << 20)?;
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("ttcore=info,ttjni=info,librqbit=info,librqbit_core=warn,librqbit::peer_connection=warn,warn"))
        .with_ansi(false)
        .with_writer(std::sync::Mutex::new(log))
        .try_init();
    std::panic::set_hook(Box::new(|p| tracing::error!("panic: {p}")));
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().thread_name("tt").build()?;
    let app = rt.block_on(App::start(&dir))?;
    tracing::info!("engine started in {}", dir.display());
    let _ = CORE.set(Core { rt, app });
    Ok(())
}

/// Starts the engine once per process. Returns null, or the reason it couldn't start.
#[no_mangle]
pub extern "system" fn Java_app_twintunnel_Native_start(mut env: JNIEnv, _: JClass, dir: JString, log_dir: JString) -> jstring {
    let dir = PathBuf::from(text(&mut env, &dir));
    let log_dir = PathBuf::from(text(&mut env, &log_dir));
    let r = guard(|| match start(dir, log_dir) {
        Ok(()) => String::new(),
        Err(e) => format!("{e:#}"),
    });
    if r.is_empty() {
        std::ptr::null_mut()
    } else {
        out(&mut env, r)
    }
}

/// One engine command with JSON arguments. Answers {"ok":true,"value":…} or {"ok":false,"error":…}.
#[no_mangle]
pub extern "system" fn Java_app_twintunnel_Native_call(mut env: JNIEnv, _: JClass, cmd: JString, args: JString) -> jstring {
    let cmd = text(&mut env, &cmd);
    let args = text(&mut env, &args);
    let r = guard(|| {
        let Some(c) = CORE.get() else { return answer(Err(anyhow::anyhow!("the engine isn't running"))) };
        let args: Value = serde_json::from_str(&args).unwrap_or(json!({}));
        let r = c.rt.block_on(c.app.call(&cmd, args));
        if r.is_err() {
            tracing::warn!("{cmd} failed");
        }
        answer(r)
    });
    out(&mut env, r)
}

/// The networks the phone has open right now (see `ttcore::adapters::PlatformNetwork`).
#[no_mangle]
pub extern "system" fn Java_app_twintunnel_Native_setNetworks(mut env: JNIEnv, _: JClass, nets: JString) {
    let nets = text(&mut env, &nets);
    let _ = catch_unwind(|| match serde_json::from_str(&nets) {
        Ok(n) => ttcore::adapters::set_platform_networks(n),
        Err(e) => tracing::warn!("bad network list: {e}"),
    });
}

/// Whole-phone mode: `fd` is the VPN service's virtual adapter (the engine closes it when done),
/// or -1 to stop. `forget` stops it without remembering it as off (the phone took it away).
#[no_mangle]
pub extern "system" fn Java_app_twintunnel_Native_vpn(mut env: JNIEnv, _: JClass, fd: jint, forget: jboolean) -> jstring {
    let fd = (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) });
    let r = guard(|| {
        let Some(c) = CORE.get() else { return "the engine isn't running".into() };
        let Some(fd) = fd else {
            c.rt.block_on(c.app.stop_vpn(forget == 0));
            return String::new();
        };
        match c.rt.block_on(c.app.start_vpn(fd)) {
            Ok(()) => String::new(),
            Err(e) => format!("{e:#}"),
        }
    });
    if r.is_empty() {
        std::ptr::null_mut()
    } else {
        out(&mut env, r)
    }
}

/// Saves the download list (the app may be killed at any time after this).
#[no_mangle]
pub extern "system" fn Java_app_twintunnel_Native_save(_: JNIEnv, _: JClass) {
    let _ = catch_unwind(|| {
        if let Some(c) = CORE.get() {
            c.rt.block_on(c.app.shutdown_soft());
        }
    });
}
