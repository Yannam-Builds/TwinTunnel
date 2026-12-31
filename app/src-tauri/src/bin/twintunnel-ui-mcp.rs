use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::sync::{mpsc, Mutex};
use std::time::Duration;
use tauri::{Manager, WebviewWindow, WebviewWindowBuilder};

const FIXTURE: &str = include_str!("../../../../scripts/ui-test/fixture.js");
const ACTIONS: &str = include_str!("../../../../scripts/ui-test/actions.js");
// @personal-begin
const PAGES: [&str; 7] = [
// @personal-end
// @public: const PAGES: [&str; 6] = [
    "Overview",
    "Networks",
    "Downloads",
    // @personal-begin
    "Search",
    // @personal-end
    "Whole PC",
    "Other apps",
    "Settings",
];
const SCROLL: [&str; 4] = ["top", "bottom", "next", "previous"];
// @personal-begin
const SCENARIOS: [&str; 7] = [
// @personal-end
// @public: const SCENARIOS: [&str; 6] = [
    "navigation",
    "downloads",
    "torrent",
    // @personal-begin
    "search",
    // @personal-end
    "networks",
    "slow_state",
    "schedule",
];

#[derive(Default)]
struct UiResponse(Mutex<Option<(u64, mpsc::SyncSender<Value>)>>);

#[tauri::command]
fn ui_reply(state: tauri::State<'_, UiResponse>, sequence: u64, result: Value) {
    let mut pending = state.0.lock().unwrap();
    // A reply from a timed-out action cannot complete a later action.
    if pending.as_ref().is_some_and(|(id, _)| *id == sequence) {
        if let Some((_, sender)) = pending.take() {
            let _ = sender.send(result);
        }
    }
}

fn schema(key: &str, values: Option<&[&str]>) -> Value {
    let rule = match values {
        Some(values) => json!({"type": "string", "enum": values}),
        None => json!({"type": "string", "minLength": 1, "maxLength": 150}),
    };
    json!({"type": "object", "properties": { (key): rule }, "required": [key], "additionalProperties": false})
}

fn tools() -> Value {
    json!([
        {"name": "ui_snapshot", "description": "Read the current page and visible control labels in the offline TwinTunnel window.",
         "inputSchema": {"type": "object", "additionalProperties": false}},
        {"name": "ui_navigate", "description": "Open a TwinTunnel sidebar page.", "inputSchema": schema("page", Some(&PAGES))},
        {"name": "ui_click", "description": "Click an enabled button by its exact label in the offline fixture.", "inputSchema": schema("label", None)},
        {"name": "ui_scroll", "description": "Scroll the current page or dialog by a page or to an edge.", "inputSchema": schema("position", Some(&SCROLL))},
        {"name": "ui_type", "description": "Enter text into an offline fixture field by label or placeholder.",
         "inputSchema": {"type": "object", "properties": {"label": {"type": "string", "maxLength": 150},
                         "text": {"type": "string", "maxLength": 1000}}, "required": ["label", "text"], "additionalProperties": false}},
        {"name": "ui_stress", "description": "Run a synthetic UI workload and report timing and DOM size. No real network traffic.",
         "inputSchema": schema("scenario", Some(&SCENARIOS))}
    ])
}

fn run_action(window: &WebviewWindow, sequence: u64, params: &Value) -> Result<Value, String> {
    let args = &params["arguments"];
    let (action, argument) = match params["name"].as_str() {
        Some("ui_snapshot") => ("snapshot", Value::Null),
        Some("ui_navigate") if args["page"].as_str().is_some_and(|s| PAGES.contains(&s)) => {
            ("navigate", args["page"].clone())
        }
        Some("ui_click")
            if args["label"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.len() <= 150) =>
        {
            ("click", args["label"].clone())
        }
        Some("ui_scroll")
            if args["position"]
                .as_str()
                .is_some_and(|s| SCROLL.contains(&s)) =>
        {
            ("scroll", args["position"].clone())
        }
        Some("ui_type")
            if args["label"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.len() <= 150)
                && args["text"].as_str().is_some_and(|s| s.len() <= 1000) =>
        {
            (
                "type",
                json!({"label": args["label"], "text": args["text"]}),
            )
        }
        Some("ui_stress")
            if args["scenario"]
                .as_str()
                .is_some_and(|s| SCENARIOS.contains(&s)) =>
        {
            ("stress", args["scenario"].clone())
        }
        _ => return Err("Unknown tool or invalid arguments".into()),
    };
    let (sender, receiver) = mpsc::sync_channel(1);
    let response = window.state::<UiResponse>();
    *response.0.lock().unwrap() = Some((sequence, sender));
    let js = format!("window.__ttMcp({sequence}, {}, {argument})", json!(action));
    let result = window
        .eval(js)
        .map_err(|error| error.to_string())
        .and_then(|_| {
            receiver
                .recv_timeout(Duration::from_secs(22))
                .map_err(|_| "UI action timed out".to_string())
        });
    response.0.lock().unwrap().take();
    let result = result?;
    if let Some(error) = result["error"].as_str() {
        return Err(error.into());
    }
    Ok(result["value"].clone())
}

fn serve(window: WebviewWindow) -> io::Result<()> {
    let stdin = io::stdin();
    let mut out = io::stdout().lock();
    for (index, line) in stdin.lock().lines().enumerate() {
        let line = line?;
        let reply = match serde_json::from_str::<Value>(&line) {
            Err(_) => {
                json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}})
            }
            Ok(req) => {
                let Some(id) = req.get("id") else { continue };
                let result = match req["method"].as_str() {
                    Some("initialize") => {
                        let requested = req["params"]["protocolVersion"].as_str().unwrap_or("");
                        let version = match requested {
                            "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25" => requested,
                            _ => "2025-11-25",
                        };
                        json!({"protocolVersion": version, "capabilities": {"tools": {}},
                               "serverInfo": {"name": "twintunnel-ui-mcp", "version": env!("CARGO_PKG_VERSION")}})
                    }
                    Some("ping") => json!({}),
                    Some("tools/list") => json!({"tools": tools()}),
                    Some("tools/call") => {
                        let result = run_action(&window, (index + 1) as u64, &req["params"]);
                        let is_error = result.is_err();
                        let content = result
                            .map(|value| value.to_string())
                            .unwrap_or_else(|error| error);
                        json!({"content": [{"type": "text", "text": content}], "isError": is_error})
                    }
                    _ => {
                        writeln!(
                            out,
                            "{}",
                            json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}})
                        )?;
                        out.flush()?;
                        continue;
                    }
                };
                json!({"jsonrpc": "2.0", "id": id, "result": result})
            }
        };
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}

fn main() -> tauri::Result<()> {
    let context = tauri::generate_context!();
    let profile = std::env::temp_dir().join(format!("twintunnel-ui-mcp-{}", std::process::id()));
    let script = format!(
        "{FIXTURE}\n;\n{ACTIONS}\n;\n{}",
        r#"
        window.__ttMcp = async (sequence, action, argument) => {
            let result;
            try {
                const deadline = performance.now() + 3000;
                while (!document.querySelector('nav button') && performance.now() < deadline) {
                    await new Promise(resolve => setTimeout(resolve, 25));
                }
                result = { value: await window.__ttUi[action](argument) };
            } catch (error) {
                result = { error: error.message };
            }
            await window.__TAURI_INTERNALS__.invoke('ui_reply', { sequence, result });
        };
    "#
    );
    tauri::Builder::default()
        .manage(UiResponse::default())
        .invoke_handler(tauri::generate_handler![ui_reply])
        .setup(move |app| {
            let builder = WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
                .inner_size(1240.0, 820.0)
                .visible(false)
                .focused(false)
                .skip_taskbar(true)
                .data_directory(profile)
                .initialization_script(script);
            #[cfg(windows)]
            let builder = builder.additional_browser_args(
                "--disable-background-networking --disable-component-update --disable-background-timer-throttling --disable-renderer-backgrounding",
            );
            let window = builder.build()?;
            let application = app.handle().clone();
            std::thread::spawn(move || {
                if let Err(error) = serve(window) {
                    eprintln!("TwinTunnel UI MCP: {error}");
                }
                application.exit(0);
            });
            Ok(())
        })
        .run(context)
}
