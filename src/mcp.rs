//! `rectwin mcp`: a Model Context Protocol server on stdin/stdout, so an AI
//! agent can see and arrange the windows on this desktop. One JSON-RPC
//! message per line; independent of the tray instance.

use std::io::{self, BufRead, Write};
use std::ptr::null;

use serde_json::{Value, json};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
use windows_sys::w;

use crate::config;
use crate::geometry::{Fraction, Rect};
use crate::hotkeys::Action;
use crate::ops;
use crate::win;

/// Revisions this server speaks; the first is offered to unknown clients.
const PROTOCOL_VERSIONS: [&str; 4] = ["2025-06-18", "2025-11-25", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Arranges windows on the user's Windows desktop. \
Call list_windows to get window ids, then snap_window, move_window or focus_window. \
Without a `window` argument, snap_window and move_window act on the foreground window. \
All coordinates are physical pixels of the visible window frame.";

fn rect_json(r: Rect) -> Value {
    json!({ "x": r.left, "y": r.top, "width": r.width(), "height": r.height() })
}

fn tools() -> Value {
    let actions = Action::names().join(", ");
    let window = json!({
        "type": "integer",
        "description": "Window id from list_windows. Default: the foreground window."
    });
    json!([
        {
            "name": "list_windows",
            "description": "List the open windows, front to back: id, title, process, position, monitor and state.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "list_monitors",
            "description": "List the monitors: index, bounds, work area (bounds minus taskbar), primary flag and scale factor.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": { "readOnlyHint": true }
        },
        {
            "name": "snap_window",
            "description": format!(
                "Snap a window to a part of its monitor. Actions: {actions}. Edge and corner \
                 actions take an optional size, e.g. \"left 2/3\" or \"top-right 1/3\" (default \
                 1/2; corners are always half the height). \"always-on-top\" toggles."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "description": "For example \"left\", \"right 1/3\", \"center\" or \"maximize\"." },
                    "window": window,
                    "monitor": { "type": "integer", "description": "Monitor index from list_monitors to move the window to. Default: the monitor it is on." }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        },
        {
            "name": "move_window",
            "description": "Move and resize a window to an exact rectangle, in physical pixels of the visible frame.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "width": { "type": "integer", "minimum": 1 },
                    "height": { "type": "integer", "minimum": 1 },
                    "window": window
                },
                "required": ["x", "y", "width", "height"],
                "additionalProperties": false
            }
        },
        {
            "name": "focus_window",
            "description": "Bring a window to the front and give it keyboard focus. Windows can refuse this for background programs; `focused` tells whether it worked.",
            "inputSchema": {
                "type": "object",
                "properties": { "window": { "type": "integer", "description": "Window id from list_windows." } },
                "required": ["window"],
                "additionalProperties": false
            }
        },
        {
            "name": "get_config",
            "description": "Show rectwin's settings: the config file path, gap, size cycle, ignored programs and keyboard shortcuts. Fails with the parse error if the config file is invalid, so it doubles as a check after editing the file.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
            "annotations": { "readOnlyHint": true }
        }
    ])
}

fn int_arg(args: &Value, name: &str) -> Result<Option<i64>, String> {
    // An explicit null is refused rather than read as "not given": for
    // `window` that would silently mean the foreground window.
    match args.get(name) {
        None => Ok(None),
        Some(value) => value
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("`{name}` must be a whole number")),
    }
}

fn required_int(args: &Value, name: &str) -> Result<i32, String> {
    let value = int_arg(args, name)?.ok_or_else(|| format!("`{name}` is required"))?;
    i32::try_from(value).map_err(|_| format!("`{name}` is out of range"))
}

/// The window an operation is about: `window` if given, else the foreground.
fn target_window(args: &Value) -> Result<HWND, String> {
    match int_arg(args, "window")? {
        Some(id) => win::from_id(id as isize)
            .ok_or_else(|| format!("no window with id {id}; call list_windows for current ids")),
        None => win::foreground().ok_or_else(|| "there is no foreground window".to_string()),
    }
}

/// Refuse windows of programs on the config's `ignore` list.
fn check_ignored(config: &config::Config, hwnd: HWND) -> Result<(), String> {
    let process = win::process_name(hwnd);
    if config.ignores(&process) {
        return Err(format!(
            "\"{process}\" is on the `ignore` list in the rectwin config"
        ));
    }
    Ok(())
}

fn window_json(w: &win::Window) -> Value {
    let state = if w.minimized {
        "minimized"
    } else if w.maximized {
        "maximized"
    } else {
        "normal"
    };
    json!({
        "id": w.id,
        "title": w.title,
        "process": w.process,
        "rect": rect_json(w.rect),
        "monitor": w.monitor,
        "state": state,
        "focused": w.foreground,
        "always_on_top": w.topmost,
    })
}

fn list_monitors() -> Value {
    let monitors: Vec<Value> = win::monitors()
        .iter()
        .enumerate()
        .map(|(index, m)| {
            json!({
                "index": index,
                "primary": m.primary,
                "bounds": rect_json(m.bounds),
                "work_area": rect_json(m.work),
                "scale": m.scale,
            })
        })
        .collect();
    json!({ "monitors": monitors })
}

fn snap_window(args: &Value) -> Result<Value, String> {
    let text = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or("`action` is required")?;
    let action = Action::parse(text)?;
    let hwnd = target_window(args)?;
    let work = match int_arg(args, "monitor")? {
        None => None,
        Some(index) => {
            let monitors = win::monitors();
            let monitor = usize::try_from(index)
                .ok()
                .and_then(|i| monitors.get(i))
                .ok_or_else(|| format!("no monitor {index}; there are {}", monitors.len()))?;
            Some(monitor.work)
        }
    };
    let (config, _) = config::load()?;
    check_ignored(&config, hwnd)?;
    let size = config.cycle.first().copied().unwrap_or(Fraction::HALF);
    let changed = ops::apply(hwnd, action, size, config.gap, work).map_err(|e| e.to_string())?;
    let mut result = json!({
        "window": hwnd as isize,
        "action": action.to_string(),
        "changed": changed,
        "rect": rect_json(win::frame(hwnd).map_err(|e| e.to_string())?),
    });
    if action == Action::ToggleTopmost {
        result["always_on_top"] = json!(changed);
    }
    Ok(result)
}

fn move_window(args: &Value) -> Result<Value, String> {
    let (x, y) = (required_int(args, "x")?, required_int(args, "y")?);
    let (width, height) = (required_int(args, "width")?, required_int(args, "height")?);
    if width < 1 || height < 1 {
        return Err("`width` and `height` must be at least 1".into());
    }
    let hwnd = target_window(args)?;
    check_ignored(&config::load()?.0, hwnd)?;
    let target = Rect::new(x, y, x.saturating_add(width), y.saturating_add(height));
    let changed = win::place(hwnd, None, |_, _| target).map_err(|e| e.to_string())?;
    Ok(json!({
        "window": hwnd as isize,
        "changed": changed,
        // What the window actually ended up as: it may have a minimum size.
        "rect": rect_json(win::frame(hwnd).map_err(|e| e.to_string())?),
    }))
}

fn focus_window(args: &Value) -> Result<Value, String> {
    if int_arg(args, "window")?.is_none() {
        return Err("`window` is required".into());
    }
    let hwnd = target_window(args)?;
    let focused = win::focus(hwnd).map_err(|e| e.to_string())?;
    Ok(json!({ "window": hwnd as isize, "focused": focused }))
}

fn get_config() -> Result<Value, String> {
    let (config, path) = config::load()?;
    let keys: serde_json::Map<String, Value> = config
        .keys
        .iter()
        .map(|hk| (hk.combo(), json!(hk.action.to_string())))
        .collect();
    let running = !unsafe { FindWindowW(w!("rectwin"), null()) }.is_null();
    Ok(json!({
        "path": path.map(|p| p.display().to_string()),
        "create_at": config::default_path().map(|p| p.display().to_string()),
        "gap": config.gap,
        "ignore": config.ignore,
        "updates": config.updates.name(),
        "cycle": config.cycle.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "keys": keys,
        "hotkeys_active": running,
        "note": "The running tray app reloads the file within a few seconds of a save. \
                 With no file, the built-in defaults shown here apply.",
    }))
}

/// `None`: no such tool.
fn call_tool(name: &str, args: &Value) -> Option<Result<Value, String>> {
    Some(match name {
        "list_windows" => {
            let windows: Vec<Value> = win::windows().iter().map(window_json).collect();
            Ok(json!({ "windows": windows }))
        }
        "list_monitors" => Ok(list_monitors()),
        "snap_window" => snap_window(args),
        "move_window" => move_window(args),
        "focus_window" => focus_window(args),
        "get_config" => get_config(),
        _ => return None,
    })
}

fn tool_result(outcome: Result<Value, String>) -> Value {
    match outcome {
        Ok(value) => json!({
            "content": [{ "type": "text", "text": value.to_string() }],
            "structuredContent": value,
        }),
        Err(message) => json!({
            "content": [{ "type": "text", "text": message }],
            "isError": true,
        }),
    }
}

fn error(id: Value, code: i32, message: String) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Answer one message. `None` for notifications and anything not a request.
pub fn handle(msg: &Value) -> Option<Value> {
    if !msg.is_object() {
        return Some(error(
            Value::Null,
            -32600,
            "expected a JSON-RPC object".into(),
        ));
    }
    let method = msg.get("method").and_then(Value::as_str)?;
    let id = msg.get("id").filter(|id| !id.is_null())?.clone();
    let empty = json!({});
    let params = msg.get("params").unwrap_or(&empty);
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = PROTOCOL_VERSIONS
                .iter()
                .find(|v| Some(**v) == asked)
                .unwrap_or(&PROTOCOL_VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "rectwin", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").unwrap_or(&empty);
            match call_tool(name, args) {
                Some(outcome) => tool_result(outcome),
                None => return Some(error(id, -32602, format!("unknown tool: {name}"))),
            }
        }
        _ => return Some(error(id, -32601, format!("method not found: {method}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// Serve until stdin closes.
pub fn serve() {
    win::enable_dpi_awareness();
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&msg),
            Err(e) => Some(error(Value::Null, -32700, format!("parse error: {e}"))),
        };
        let sent = match reply {
            Some(reply) => writeln!(out, "{reply}").and_then(|()| out.flush()),
            None => Ok(()),
        };
        if sent.is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(method: &str, params: Value) -> Value {
        handle(&json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params }))
            .expect("a response")
    }

    fn call(name: &str, args: Value) -> Value {
        request("tools/call", json!({ "name": name, "arguments": args }))["result"].clone()
    }

    #[test]
    fn initialize_negotiates_the_version() {
        let known = request("initialize", json!({ "protocolVersion": "2024-11-05" }));
        assert_eq!(known["id"], 7);
        assert_eq!(known["jsonrpc"], "2.0");
        assert_eq!(known["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(known["result"]["serverInfo"]["name"], "rectwin");
        assert!(known["result"]["capabilities"]["tools"].is_object());

        let unknown = request("initialize", json!({ "protocolVersion": "1999-01-01" }));
        assert_eq!(unknown["result"]["protocolVersion"], PROTOCOL_VERSIONS[0]);
    }

    #[test]
    fn notifications_get_no_reply() {
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert_eq!(handle(&note), None);
        // A response from the client is not a request either.
        assert_eq!(
            handle(&json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
            None
        );
    }

    #[test]
    fn protocol_errors() {
        assert_eq!(request("no/such", json!({}))["error"]["code"], -32601);
        let unknown_tool = request("tools/call", json!({ "name": "explode" }));
        assert_eq!(unknown_tool["error"]["code"], -32602);
        assert_eq!(handle(&json!([1, 2])).unwrap()["error"]["code"], -32600);
        assert_eq!(request("ping", json!({}))["result"], json!({}));
    }

    #[test]
    fn every_tool_is_listed_with_a_schema_and_dispatches() {
        let listed = request("tools/list", json!({}));
        let tools = listed["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "list_windows",
                "list_monitors",
                "snap_window",
                "move_window",
                "focus_window",
                "get_config"
            ]
        );
        for tool in tools {
            assert_eq!(tool["inputSchema"]["type"], "object", "{}", tool["name"]);
            assert!(tool["description"].as_str().unwrap().len() > 20);
            // Listed tools exist: an unknown one would be a protocol error.
            let name = tool["name"].as_str().unwrap();
            let reply = request(
                "tools/call",
                json!({ "name": name, "arguments": { "window": -1 } }),
            );
            assert!(reply.get("error").is_none(), "{name}: {reply}");
        }
    }

    #[test]
    fn read_only_tools_report_the_desktop() {
        let monitors = call("list_monitors", json!({}));
        assert!(monitors.get("isError").is_none());
        let list = monitors["structuredContent"]["monitors"]
            .as_array()
            .unwrap();
        assert!(!list.is_empty());
        assert_eq!(list[0]["primary"], true);
        assert!(list[0]["work_area"]["width"].as_i64().unwrap() > 0);
        // The text block is the same data as JSON.
        let text = monitors["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(text).unwrap(),
            monitors["structuredContent"]
        );

        let windows = call("list_windows", json!({}));
        assert!(windows["structuredContent"]["windows"].is_array());
    }

    #[test]
    fn bad_arguments_are_tool_errors_with_a_reason() {
        let text = |result: &Value| result["content"][0]["text"].as_str().unwrap().to_string();

        let bad_action = call("snap_window", json!({ "action": "sideways" }));
        assert_eq!(bad_action["isError"], true);
        assert!(text(&bad_action).contains("unknown action"));

        let no_action = call("snap_window", json!({}));
        assert!(text(&no_action).contains("`action` is required"));

        let no_window = call("snap_window", json!({ "action": "left", "window": -1 }));
        assert_eq!(no_window["isError"], true);
        assert!(text(&no_window).contains("no window with id -1"));

        let missing = call("move_window", json!({ "x": 0, "y": 0, "width": 100 }));
        assert!(text(&missing).contains("`height` is required"));

        let tiny = call(
            "move_window",
            json!({ "x": 0, "y": 0, "width": 0, "height": 5 }),
        );
        assert!(text(&tiny).contains("at least 1"));

        let null_id = call("snap_window", json!({ "action": "left", "window": null }));
        assert_eq!(null_id["isError"], true);
        assert!(text(&null_id).contains("`window` must be a whole number"));

        let text_id = call("focus_window", json!({ "window": "first" }));
        assert!(text(&text_id).contains("whole number"));
        assert!(text(&call("focus_window", json!({}))).contains("`window` is required"));
    }
}
