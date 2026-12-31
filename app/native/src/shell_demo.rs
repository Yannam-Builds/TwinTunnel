use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

type Result = std::result::Result<Option<String>, String>;

fn clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn values<'a>(state: &'a Value, field: &str) -> &'a [Value] {
    state[field]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn rows<'a>(state: &'a mut Value, field: &str) -> &'a mut Vec<Value> {
    if !state[field].is_array() {
        state[field] = json!([]);
    }
    state[field]
        .as_array_mut()
        .expect("initialized fixture list")
}

fn edit<'a>(
    state: &'a mut Value,
    field: &str,
    id: &Value,
) -> std::result::Result<&'a mut Value, String> {
    rows(state, field)
        .iter_mut()
        .find(|row| row["id"] == *id)
        .ok_or_else(|| "This item no longer exists.".into())
}

fn set(state: &mut Value, field: &str, value: &Value) {
    state["settings"][field] = value.clone();
}

fn done(message: &str) -> Result {
    Ok(Some(message.into()))
}

fn summarize_link(link: &mut Value) {
    let capped = link["budget"]["limit"]
        .as_u64()
        .is_some_and(|cap| link["budget"]["used"].as_u64().unwrap_or_default() >= cap);
    let paused = link["pauseUntil"]
        .as_u64()
        .is_some_and(|until| until > clock());
    let enabled = link["enabledInSettings"] == true && !paused;
    link["enabled"] = json!(enabled);
    link["usable"] = json!(enabled && !capped);
    link["temporarilyPaused"] = json!(paused);
    link["budget"]["blocked"] = json!(capped);
    link["state"] =
        json!({"kind": if !enabled { "paused" } else if capped { "capped" } else { "up" }});
}

fn update_network(state: &mut Value, args: &Value) -> Result {
    let link = edit(state, "links", &args["id"])?;
    for key in [
        "name", "priority", "hotspot", "color", "weight", "downMbps", "upMbps", "healthTarget",
    ] {
        if let Some(value) = args.get(key) {
            link[key] = value.clone();
        }
    }
    if let Some(enabled) = args.get("enabled") {
        link["enabledInSettings"] = enabled.clone();
        link["pauseUntil"] = Value::Null;
    }
    if let Some(budget) = args.get("budget") {
        link["budget"]["limit"] = budget["limitGb"]
            .as_f64()
            .map(|value| json!((value * 1e9).round() as u64))
            .unwrap_or(Value::Null);
        link["budget"]["resetDay"] = budget["resetDay"].clone();
    }
    summarize_link(link);
    done("Network settings saved.")
}

fn add_network(state: &mut Value, args: &Value, command: &str) -> Result {
    let Some(adapter) = rows(state, "adapters")
        .iter_mut()
        .find(|adapter| adapter["name"] == args["adapter"])
    else {
        return Err("Choose a connected adapter.".into());
    };
    let kind = adapter["kind"].clone();
    adapter["used"] = json!(true);
    let id = format!("network-{}", clock());
    let provider = match command {
        "warp_network" => "Cloudflare WARP",
        "add_network_file" | "add_network_paste" => "WireGuard",
        _ => "No VPN",
    };
    rows(state, "links").push(json!({
        "id": id, "name": args["name"], "adapter": args["adapter"], "adapterKind": kind,
        "vpn": provider != "No VPN", "provider": provider, "color": "#34d399", "weight": 1,
        "enabled": true, "enabledInSettings": true, "usable": true, "priority": "balanced",
        "state": {"kind": "up"}, "budget": {"used": 0, "limit": null, "resetDay": 1}, "active": 0,
        "down": 0, "up": 0
    }));
    done("Network added to the offline preview.")
}

fn remove_network(state: &mut Value, id: &Value) -> Result {
    let adapter = edit(state, "links", id)?["adapter"].clone();
    rows(state, "links").retain(|link| link["id"] != *id);
    let still_used = values(state, "links")
        .iter()
        .any(|link| link["adapter"] == adapter);
    if let Some(adapter) = rows(state, "adapters")
        .iter_mut()
        .find(|item| item["name"] == adapter)
    {
        adapter["used"] = json!(still_used);
    }
    for app in rows(state, "apps") {
        rows(app, "networks").retain(|network| network != id);
    }
    done("Network removed.")
}

fn save_app(state: &mut Value, args: &Value) -> Result {
    let rule = &args["rule"];
    if values(rule, "networks").is_empty()
        || values(rule, "networks")
            .iter()
            .any(|id| !values(state, "links").iter().any(|link| link["id"] == *id))
    {
        return Err("Choose at least one available network.".into());
    }
    let mut new = json!({"running": false, "active": 0, "down": 0, "up": 0, "total": 0, "by": {}, "error": null});
    let id = rule["id"].as_str().filter(|id| !id.is_empty());
    let app = if id.is_some() {
        edit(state, "apps", &rule["id"])?
    } else {
        if rule["path"].as_str().is_none_or(str::is_empty) {
            return Err("Choose an app or folder first.".into());
        }
        new["id"] = json!(format!("app-{}", clock()));
        let apps = rows(state, "apps");
        apps.push(new);
        apps.last_mut().expect("new preview rule")
    };
    for key in ["name", "path", "folder", "networks", "fallback", "enabled"] {
        if let Some(value) = rule.get(key) {
            app[key] = value.clone();
        }
    }
    app["children"] = json!(false);
    done("Program route saved.")
}

fn programs(state: &mut Value) -> Result {
    state["shellResults"]["programs"] = json!([
        {"name": "Firefox", "path": "C:/Preview/Apps/firefox.exe", "online": true},
        {"name": "Media player", "path": "C:/Preview/Apps/player.exe", "online": false},
        {"name": "Blender", "path": "C:/Preview/Apps/Blender/blender.exe", "online": false},
        {"name": "Web browser", "path": "C:/Preview/Apps/Browser/browser.exe", "online": true},
    ]);
    Ok(None)
}

fn endpoint(state: &mut Value, command: &str, args: &Value) -> Result {
    let (field, key) = if command.ends_with("profile") {
        ("profiles", "name")
    } else {
        ("rules", "host")
    };
    if command.starts_with("remove") {
        rows(state, field).retain(|item| item["id"] != args["id"]);
        return done("Route removed.");
    }
    let mut item = json!({"id": args["id"], "route": args["route"]});
    item[key] = args[key].clone();
    if field == "profiles" {
        item["port"] = json!(args["port"]
            .as_u64()
            .unwrap_or(1081 + values(state, field).len() as u64));
        item["listening"] = json!(false);
    }
    if args["id"].is_null() {
        item["id"] = json!(format!("{field}-{}", clock()));
        rows(state, field).push(item);
    } else {
        *edit(state, field, &args["id"])? = item;
    }
    done("Route saved.")
}

fn preset(state: &mut Value, args: &Value) -> Result {
    let mode = args["mode"].as_str().unwrap_or_default();
    let mut any = false;
    let mut candidate = values(state, "links").to_vec();
    for link in &mut candidate {
        let enabled = match mode {
            "speed" => true,
            "save" => {
                link["hotspot"] != true
                    && link["budget"]["limit"].is_null()
                    && link["adapterKind"] != "phone"
            }
            "wifi" => link["adapterKind"] == "wifi",
            "gaming" => link["enabledInSettings"] == true,
            _ => return Err("Unknown network preset.".into()),
        };
        any |= enabled;
        link["enabledInSettings"] = json!(enabled);
        if mode == "speed" {
            link["priority"] = json!("balanced");
        }
        summarize_link(link);
    }
    if !any {
        return Err("No configured network matches this preset.".into());
    }
    state["links"] = json!(candidate);
    set(state, "protectRealtime", &json!(mode == "gaming"));
    done("Network preset applied.")
}

pub fn apply(state: &mut Value, command: &str, args: &Value) -> Option<Result> {
    let result = match command {
        "programs" => programs(state),
        "save_app_rule" => save_app(state, args),
        "remove_app_rule" => {
            rows(state, "apps").retain(|app| app["id"] != args["id"]);
            done("Program rule removed.")
        }
        "update_network" => update_network(state, args),
        "add_network" | "warp_network" | "add_network_file" | "add_network_paste" => {
            add_network(state, args, command)
        }
        "remove_network" => remove_network(state, &args["id"]),
        "network_preset" => preset(state, args),
        "save_profile" | "remove_profile" | "save_rule" | "remove_rule" => {
            endpoint(state, command, args)
        }
        "set_allow_direct" | "set_prevent_sleep" | "set_protect_realtime" | "set_mpv" => {
            let field = match command {
                "set_allow_direct" => "allowDirect",
                "set_prevent_sleep" => "preventSleep",
                "set_protect_realtime" => "protectRealtime",
                _ => "useMpv",
            };
            set(state, field, &args["on"]);
            done("Setting saved for this preview.")
        }
        "set_slow_mode" if args.get("limit").is_some() => {
            set(state, "slowLimit", &args["limit"]);
            done("Slow mode limit saved.")
        }
        "set_ui_language" => {
            if !matches!(args["language"].as_str(), Some("en" | "es")) {
                return Some(Err("Choose English or Spanish.".into()));
            }
            set(state, "uiLanguage", &args["language"]);
            done("Language preference saved.")
        }
        "set_download_dir" | "set_listen" => {
            let (field, arg) = if command == "set_listen" {
                ("listen", "listen")
            } else {
                ("downloadDir", "dir")
            };
            set(state, field, &args[arg]);
            done("Setting saved for this preview.")
        }
        "set_download_settings" => {
            for key in ["maxActiveHttp", "schedule"] {
                if let Some(value) = args.get(key) {
                    set(state, key, value);
                }
            }
            done("Download settings saved.")
        }
        "set_torrent_settings" => {
            for (key, arg) in [
                ("torrentDownLimit", "downLimit"),
                ("torrentUpLimit", "upLimit"),
                ("maxActiveTorrents", "maxActive"),
                ("seedRatio", "seedRatio"),
            ] {
                if let Some(value) = args.get(arg) {
                    set(state, key, value);
                }
            }
            done("Torrent settings saved.")
        }
        "temporary_speed" => {
            let minutes = args["minutes"].as_u64().unwrap_or_default();
            set(state, "temporarySpeed", &args["limit"]);
            set(
                state,
                "temporarySpeedUntil",
                &json!(clock().saturating_add(minutes * 60_000)),
            );
            done(if minutes == 0 {
                "Temporary speed limit ended."
            } else {
                "Temporary speed limit applied."
            })
        }
        "elevate" => {
            state["system"]["admin"] = json!(true);
            done("Administrator rights simulated for this preview.")
        }
        "startup_status"
        | "admin_status"
        | "torrent_default_app"
        | "bridge_status"
        | "extension_info" => {
            if state["shellResults"][command].is_null() {
                state["shellResults"][command] = json!({});
            }
            Ok(None)
        }
        "set_startup" => {
            state["shellResults"]["startup_status"]["enabled"] = args["on"].clone();
            done("Startup preference saved for this preview.")
        }
        "remove_admin_tasks" => {
            state["shellResults"]["admin_status"]["askOnce"] = json!(false);
            done("Administrator launch preference saved for this preview.")
        }
        "set_torrent_default_app" => {
            state["shellResults"]["torrent_default_app"]["isDefault"] = json!(true);
            done("Default app simulated for this preview.")
        }
        "speedtest_start" => {
            let id = args["id"].as_str();
            let results = values(state, "links")
                .iter()
                .filter(|link| link["usable"] == true && id.is_none_or(|id| link["id"] == id))
                .map(|link| {
                    json!({"id": link["id"], "name": link["name"], "pingMs": 44,
                    "down": link["down"], "up": link["up"]})
                })
                .collect::<Vec<_>>();
            state["shellResults"]["speedtest_status"] =
                json!({"phase": "done", "running": false, "links": results});
            done("Showing simulated speed-test results.")
        }
        "speedtest_weights" => {
            let test = &state["shellResults"]["speedtest_status"];
            let measured = values(test, "links");
            let minimum = measured
                .iter()
                .filter_map(|row| row["down"].as_f64())
                .filter(|rate| *rate > 0.0)
                .min_by(f64::total_cmp)
                .unwrap_or(1.0);
            let weights = measured.iter().filter_map(|row| {
                let link = values(state, "links").iter().find(|link| link["id"] == row["id"])?;
                let measured = row["down"].as_f64().filter(|rate| *rate > 0.0)?;
                Some(json!({"id": row["id"], "name": row["name"], "current": link["weight"], "proposed": (measured / minimum).round()}))
            }).collect::<Vec<_>>();
            state["shellResults"]["speedtest_weights"] = json!(weights);
            Ok(None)
        }
        "apply_weights" => {
            for link in rows(state, "links") {
                if let Some(weight) = link["id"].as_str().and_then(|id| args["weights"].get(id)) {
                    link["weight"] = weight.clone();
                }
            }
            done("Network shares updated for this preview.")
        }
        "speedtest_status" | "speedtest_stop" => Ok(None),
        "export_network_file" | "export_settings" | "inspect_backup" | "import_settings" => {
            done("File operations are unavailable in the offline preview.")
        }
        _ => return None,
    };
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_wireguard_paste_never_records_profile_content() {
        let mut state =
            json!({"adapters": [{"name": "Ethernet", "kind": "ethernet"}], "links": []});
        let args =
            json!({"adapter": "Ethernet", "name": "Imported", "conf": "fixture-paste-content"});
        apply(&mut state, "add_network_paste", &args)
            .unwrap()
            .unwrap();
        assert_eq!(state["links"][0]["provider"], "WireGuard");
        assert!(!state.to_string().contains("fixture-paste-content"));
    }

    #[test]
    fn saving_old_rules_discards_children_flag_and_preserves_folder() {
        let mut state = json!({"links": [{"id": "wifi"}], "apps": []});
        let rule = json!({"id": "", "path": "C:/Preview/Apps", "networks": ["wifi"], "folder": true, "children": true});
        apply(&mut state, "save_app_rule", &json!({"rule": rule}))
            .unwrap()
            .unwrap();
        assert_eq!(state["apps"][0]["folder"], true);
        assert_eq!(state["apps"][0]["children"], false);
    }
}
