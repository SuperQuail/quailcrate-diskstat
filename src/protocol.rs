use crate::ops::shell::Drive;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::LazyLock;

pub const PAGE_ACTIONS: &[&str] = &[
    "drive.refresh",
    "scan.start",
    "scan.pickFolder",
    "scan.cancel",
    "explore.navigate",
    "explore.loadMore",
    "item.reveal",
    "items.trashBatch",
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub request_id: String,
    pub op: String,
    #[serde(default)]
    pub payload: Value,
}

pub fn ok(request_id: &str, data: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({ "requestId": request_id, "ok": true, "data": data })).unwrap()
}

pub fn error(request_id: &str, code: &str, message: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "requestId": request_id, "ok": false, "error": { "code": code, "message": message }
    }))
    .unwrap()
}

type Dictionary = HashMap<String, String>;
static ENGLISH: LazyLock<Dictionary> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../locales/en-US.json")).expect("English locale")
});
static CHINESE: LazyLock<Dictionary> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../locales/zh-CN.json")).expect("Chinese locale")
});

fn label(locale: &str, key: &str) -> &'static str {
    let dictionary = if locale.eq_ignore_ascii_case("zh-CN") {
        &CHINESE
    } else {
        &ENGLISH
    };
    &dictionary[key]
}

pub fn init(locale: &str) -> Value {
    json!({
        "appTabs": [{
            "id": "analyzer", "title": label(locale, "app.title"), "icon": "hard-drive",
            "page": "web/index.html", "pageActions": PAGE_ACTIONS
        }],
        "widgets": [{
            "id": "drives", "title": label(locale, "widget.title"), "width": 320, "height": 220, "default": true
        }],
        "commands": [
            { "id": "scan.drive", "title": label(locale, "command.scanDrive") },
            { "id": "scan.system", "title": label(locale, "command.scanSystem") }
        ],
        "search": true,
        "tray": [{
            "id": "quick-scan", "title": label(locale, "command.scanSystem"), "icon": "hard-drive",
            "intent": "command", "command": "scan.system", "order": 60
        }]
    })
}

fn capacity(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut n = bytes as f64;
    let mut unit = 0;
    while n >= 1024.0 && unit < UNITS.len() - 1 {
        n /= 1024.0;
        unit += 1;
    }
    format!("{n:.1} {}", UNITS[unit])
}

fn drive_title(drive: &Drive) -> String {
    if drive.label.is_empty() {
        return drive.root.clone();
    }
    format!("{} ({})", drive.label, drive.root)
}

pub fn widget(locale: &str, drives: &[Drive]) -> Value {
    let mut children = vec![json!({
        "type": "row", "id": "header", "props": { "placement": "header" },
        "children": [{
            "type": "button", "id": "refresh", "props": { "label": label(locale, "widget.refresh"), "icon": "refresh" },
            "events": { "activate": "drive.refresh" }
        }]
    })];
    if drives.is_empty() {
        children.push(json!({"type": "text", "id": "empty", "props": {"text": label(locale, "widget.empty")}}));
    }
    for (i, drive) in drives.iter().enumerate() {
        let used = drive.total.saturating_sub(drive.free);
        let fraction = if drive.total == 0 {
            0.0
        } else {
            (used as f64 / drive.total as f64).clamp(0.0, 1.0)
        };
        children.push(json!({
            "type": "row", "id": format!("drive.{i}"), "props": {"gap": 8},
            "children": [
                {"type": "text", "id": format!("name.{i}"), "props": {"text": drive_title(drive), "grow": 1}},
                {"type": "text", "id": format!("capacity.{i}"), "props": {
                    "text": format!("{} / {} {}", capacity(used), capacity(drive.total), label(locale, "widget.used")),
                    "variant": "caption"
                }}
            ]
        }));
        children.push(
            json!({"type": "progress", "id": format!("usage.{i}"), "props": {"value": fraction}}),
        );
    }
    json!({"view": {
        "uiVersion": 2, "title": label(locale, "widget.title"),
        "root": { "type": "column", "id": "drive-list", "props": {"gap": 6}, "children": children }
    }})
}

pub fn search(locale: &str, drives: &[Drive], text: &str, limit: usize) -> Value {
    let query = text.trim().to_lowercase();
    let generic = ["disk", "storage", "clean", "空间", "磁盘", "清理"]
        .iter()
        .any(|word| query.contains(word));
    let results: Vec<_> = drives.iter().enumerate()
        .filter(|(_, drive)| generic || (!query.is_empty() && drive.root.trim_end_matches('\\').eq_ignore_ascii_case(query.trim_end_matches('\\'))))
        .take(limit.min(100))
        .map(|(i, drive)| json!({
            "id": format!("drive.{i}"), "title": format!("{} {}", label(locale, "search.scan"), drive_title(drive)),
            "subtitle": format!("{} {}", capacity(drive.free), label(locale, "search.free")),
            "score": 1.0, "icon": "hard-drive", "command": {"id": "scan.drive", "args": {"path": drive.root}}
        })).collect();
    json!({"results": results})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive(letter: &str, total: u64, free: u64) -> Drive {
        Drive {
            root: format!("{letter}:\\"),
            label: "Work".into(),
            fs: "NTFS".into(),
            bus: "NVMe".into(),
            total,
            free,
        }
    }

    #[test]
    fn initialization_matches_host_contributions_and_locales() {
        for locale in ["zh-CN", "en-US"] {
            let data = init(locale);
            assert_eq!(
                data["appTabs"][0]["pageActions"].as_array().unwrap().len(),
                PAGE_ACTIONS.len()
            );
            let command = &data["tray"][0]["command"];
            assert!(
                data["commands"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| &entry["id"] == command)
            );
            assert_eq!(data["search"], true);
        }
        assert_eq!(CHINESE.len(), ENGLISH.len());
        assert!(ENGLISH.keys().all(|k| CHINESE.contains_key(k)));
    }

    #[test]
    fn page_args_follow_the_host_event_envelope() {
        let r: Request = serde_json::from_value(json!({
            "requestId": "7", "op": "event", "payload": {"tabId":"analyzer","event": {
                "type":"page.message","tabId":"analyzer","controlId":"explore.navigate","actionId":"pick.1",
                "detail":{"nodeId":32}
            }}
        })).unwrap();
        assert_eq!(r.request_id, "7");
        assert_eq!(r.op, "event");
        assert_eq!(r.payload["event"]["detail"]["nodeId"], 32);
    }

    #[test]
    fn widget_and_search_are_read_only_and_bounded() {
        let drives = [drive("C", 100, 30), drive("E", 0, 20)];
        let widget = widget("zh-CN", &drives);
        let nodes = widget["view"]["root"]["children"].as_array().unwrap();
        assert_eq!(nodes[0]["props"]["placement"], "header");
        assert_eq!(nodes[2]["props"]["value"], 0.7);
        assert_eq!(nodes[4]["props"]["value"], 0.0);
        let result = search("en-US", &drives, "磁盘", 1);
        assert_eq!(result["results"].as_array().unwrap().len(), 1);
        for data in [widget, result] {
            assert!(data.get("actions").is_none() && data.get("state").is_none());
        }
        assert_eq!(
            search("en-US", &drives, "e:", 5)["results"][0]["command"]["args"]["path"],
            "E:\\"
        );
        assert_eq!(search("en-US", &drives, "", 5)["results"], json!([]));
    }
}
