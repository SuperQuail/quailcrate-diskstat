mod actions;
mod jobs;
#[cfg(test)]
mod tests;
mod view;

use crate::ops::{
    recycle::CleanupProgress,
    shell::{self, Drive},
};
use crate::protocol::{self, Request};
use crate::scanner::{CancelToken, ScanProgress};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use view::{Analysis, View};

static SESSION: LazyLock<Mutex<Session>> = LazyLock::new(Default::default);
const PAGE: &[u8] = br#"{"type":"page.notify","tabId":"analyzer"}"#;
const WIDGETS: &[u8] = br#"{"type":"widget.refresh"}"#;
type Result<T> = std::result::Result<T, String>;

struct Cleaning {
    cancel: CancelToken,
    progress: Arc<CleanupProgress>,
}

#[derive(Default)]
struct Session {
    locale: String,
    drives: Vec<Drive>,
    refreshing: bool,
    generation: u64,
    stopped: bool,
    jobs: Vec<JoinHandle<()>>,
    target: PathBuf,
    progress: Option<Arc<ScanProgress>>,
    started: Option<Instant>,
    elapsed: Duration,
    analysis: Option<Analysis>,
    // This projection stays visible while a recycle worker owns and updates the arena.
    overview: Option<Value>,
    view: View,
    error: String,
    picking: bool,
    revealing: bool,
    cleaning: Option<Cleaning>,
    notice_id: u64,
    last_notice: Option<Value>,
}

impl Session {
    fn set_explorer(&mut self) {
        if let (Some(analysis), Some(page)) = (&self.analysis, &mut self.overview) {
            if analysis.tree.get(self.view.zoom).is_none() {
                self.view.navigate(0);
            }
            page["explorer"] = self.view.project(analysis, self.locale == "zh-CN");
        }
    }

    fn page(&self) -> Value {
        let mut page = self.overview.clone().unwrap_or_else(view::empty_overview);
        let ready = self.overview.is_some();
        page["phase"] = (if self.progress.is_some() {
            "scanning"
        } else if ready {
            "ready"
        } else {
            "idle"
        })
        .into();
        page["locale"] = json!(self.locale);
        page["error"] = json!(self.error);
        page["busy"] = (self.cleaning.is_some() || self.picking || self.revealing).into();
        page["lastNotice"] = json!(self.last_notice);
        page["drives"] = self.drives.iter().map(|d| json!({"id":d.root.trim_end_matches([':', '\\']),
            "label":d.label,"root":d.root,"bus":d.bus,"total":d.total,"used":d.total.saturating_sub(d.free),
            "free":d.free,"scanned":ready && self.target.to_string_lossy().eq_ignore_ascii_case(&d.root)})).collect();
        let scan = &mut page["scan"];
        scan["targetPath"] = json!(self.target.to_string_lossy());
        scan["isVolumeRoot"] = (self.target.is_absolute() && self.target.parent().is_none()).into();
        scan["elapsedMs"] = (self
            .started
            .map_or(self.elapsed, |t| t.elapsed())
            .as_millis() as u64)
            .into();
        scan["busyCleaning"] = self.cleaning.is_some().into();
        if let Some(cleaning) = &self.cleaning {
            let progress = cleaning.progress.snapshot();
            scan["cleanupProgress"] = json!({
                "phase": progress.phase, "processed": progress.processed, "total": progress.total
            });
        }
        scan["generation"] = self.generation.into();
        if let Some(progress) = &self.progress {
            let (files, dirs, bytes) = progress.counts();
            scan["scannedFiles"] = files.into();
            scan["scannedDirs"] = dirs.into();
            scan["scannedAlloc"] = bytes.into();
        }
        view::enforce_budget(&mut page);
        page
    }
}

fn string<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key].as_str().ok_or_else(|| format!("Missing {key}"))
}

fn handle(req: &Request) -> Result<Value> {
    let p = &req.payload;
    if req.op == "stop" {
        jobs::stop();
        return Ok(json!({}));
    }
    let mut s = SESSION.lock();
    if req.op == "init" {
        s.stopped = false;
    }
    if s.stopped {
        return Err("Plugin stopped".into());
    }
    if let Some(locale) = p["locale"].as_str() {
        s.locale = if locale.eq_ignore_ascii_case("zh-CN") {
            "zh-CN"
        } else {
            "en-US"
        }
        .into();
    } else if s.locale.is_empty() {
        s.locale = "en-US".into();
    }
    match req.op.as_str() {
        "init" => {
            s.refresh();
            Ok(protocol::init(&s.locale))
        }
        "tab_state" if p["tabId"] == "analyzer" => Ok(json!({"pageState":s.page()})),
        "widget_state" if p["widgetType"] == "drives" => Ok(protocol::widget(&s.locale, &s.drives)),
        "search" => Ok(protocol::search(
            &s.locale,
            &s.drives,
            p["text"].as_str().unwrap_or(""),
            p["limit"].as_u64().unwrap_or(10).min(100) as usize,
        )),
        "command" => {
            let path = match p["commandId"].as_str() {
                Some("scan.system") => shell::system_root(),
                Some("scan.drive") => PathBuf::from(string(&p["args"], "path")?),
                _ => return Err("Unknown command".into()),
            };
            s.start(path)?;
            Ok(json!({}))
        }
        "event" => {
            let event = &p["event"];
            match event["type"].as_str() {
                Some("page.message") if event["tabId"] == "analyzer" => {
                    let args = &event["detail"];
                    if !args.is_object() || serde_json::to_vec(args).unwrap().len() > 65536 {
                        return Err("Invalid page arguments".into());
                    }
                    Ok(json!({"pageReply":s.action(string(event,"controlId")?,args)?}))
                }
                Some("widget.action") if event["controlId"] == "drive.refresh" => {
                    s.refresh();
                    Ok(json!({}))
                }
                _ => Err("Unknown event".into()),
            }
        }
        _ => Err("Unknown request target".into()),
    }
}

pub(crate) fn dispatch(bytes: &[u8]) -> Vec<u8> {
    let req: Request = match serde_json::from_slice(bytes) {
        Ok(req) => req,
        Err(e) => return protocol::error("", "invalid_request", &e.to_string()),
    };
    match handle(&req) {
        Ok(data) => protocol::ok(&req.request_id, data),
        Err(err) => protocol::error(&req.request_id, "operation_failed", &err),
    }
}
