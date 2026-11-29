use super::anchors::{Anchors, norm, tail};
use std::env;
use std::path::Path;
use std::sync::OnceLock;

pub(super) fn component(path: &str, expected: &str) -> bool {
    path.split('\\').any(|c| c == expected)
}

pub(super) struct Protection {
    windows: String,
    roots: Vec<String>,
}

impl Protection {
    pub fn new(windows: String, roots: Vec<String>) -> Self {
        Self { windows, roots }
    }
    pub fn from_anchors(a: &Anchors) -> Self {
        let mut roots = vec![
            a.profile.clone(),
            a.local.clone(),
            a.roaming.clone(),
            a.program_data.clone(),
        ];
        for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(path) = env::var_os(var) {
                roots.push(norm(Path::new(&path)));
            }
        }
        Self::new(a.windows.clone(), roots)
    }

    pub fn windows_core(&self, path: &str) -> bool {
        let rel = tail(path, &self.windows)
            .or_else(|| volume_relative(path).and_then(|r| tail(r, "windows")));
        rel.is_some_and(|rel| {
            ![
                "temp",
                r"softwaredistribution\download",
                "minidump",
                "memory.dmp",
            ]
            .iter()
            .any(|except| tail(rel, except).is_some())
        })
    }

    pub fn root_lock(&self, path: &str) -> bool {
        let rel = volume_relative(path);
        path.is_empty()
            || rel == Some("")
            || self.roots.iter().any(|r| r == path)
            || rel.is_some_and(|s| {
                matches!(
                    s,
                    "users" | "program files" | "program files (x86)" | "programdata"
                ) || s.strip_prefix("users\\").is_some_and(|r| !r.contains('\\'))
            })
    }

    pub fn private_tree(&self, path: &str) -> bool {
        let rel = volume_relative(path).unwrap_or("");
        tail(rel, "$recycle.bin").is_some()
            || tail(rel, "system volume information").is_some()
            || ((component(path, "wechat files") || component(path, "xwechat_files"))
                && ["msg", "chatmsg", "config", "db_storage"]
                    .iter()
                    .any(|n| component(path, n)))
            || ((component(path, "tencent files") || component(path, "qq"))
                && component(path, "nt_msg"))
            || (component(path, "jianyingpro")
                && (component(path, "drafts")
                    || component(path, "projects")
                    || component(path, "com.lveditor.draft")))
    }
}

pub(super) fn volume_relative(path: &str) -> Option<&str> {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Some(path[2..].trim_start_matches('\\'));
    }
    path.strip_prefix("\\\\")
        .and_then(|r| r.split_once('\\'))
        .map(|(_, share)| share.split_once('\\').map_or("", |(_, tail)| tail))
}

pub(super) fn system_file(path: &str) -> bool {
    matches!(
        volume_relative(path),
        Some("hiberfil.sys" | "pagefile.sys" | "swapfile.sys" | "dumpstack.log.tmp")
    )
}

pub fn is_protected_path(path: &Path) -> bool {
    use std::path::Component;
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return true;
    }
    static SETTINGS: OnceLock<Protection> = OnceLock::new();
    let settings = SETTINGS.get_or_init(|| {
        let mut roots = Vec::new();
        for var in [
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
            "ProgramData",
        ] {
            if let Some(p) = env::var_os(var) {
                roots.push(norm(Path::new(&p)));
            }
        }
        Protection::new(
            env::var_os("WINDIR")
                .map(|p| norm(Path::new(&p)))
                .unwrap_or_else(|| r"c:\windows".into()),
            roots,
        )
    });
    let key = norm(path);
    settings.root_lock(&key)
        || settings.windows_core(&key)
        || settings.private_tree(&key)
        || system_file(&key)
        || key.ends_with(".vhdx")
        || (key.ends_with(".db") && (component(&key, "tencent files") || component(&key, "qq")))
}
