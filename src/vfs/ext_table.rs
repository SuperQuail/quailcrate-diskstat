use rustc_hash::FxHashMap;
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Extension {
    pub ext_id: u16,
    pub ext: String,
    pub color: &'static str,
    pub alloc: u64,
    pub count: u32,
    pub pct: f64,
}

fn color(ext: &str) -> &'static str {
    match ext {
        ".vhd" | ".vhdx" | ".vmdk" | ".iso" | ".wsl" | ".qcow2" => "#E06C53",
        ".mp4" | ".mkv" | ".mov" | ".flac" | ".wav" | ".mp3" | ".avi" | ".webm" => "#8B6CEF",
        ".zip" | ".7z" | ".rar" | ".msi" | ".exe" | ".gz" | ".tar" => "#4B8BF4",
        ".dll" | ".pdb" | ".lib" | ".rlib" | ".pak" | ".asar" | ".obj" => "#2AB3A6",
        ".png" | ".psd" | ".raw" | ".webp" | ".blend" | ".jpg" | ".jpeg" | ".tiff" => "#DE639A",
        ".db" | ".sqlite" | ".log" | ".parquet" | ".bak" => "#D99B26",
        _ => "#64748B",
    }
}

#[derive(Default)]
pub(crate) struct ExtTable {
    ids: FxHashMap<String, u16>,
    rows: Vec<Extension>,
}

impl ExtTable {
    pub fn intern(&mut self, name: &str) -> u16 {
        if self.rows.is_empty() {
            self.rows.push(Extension {
                ext_id: 0,
                ext: String::new(),
                color: color(""),
                alloc: 0,
                count: 0,
                pct: 0.0,
            });
        }
        let Some((stem, suffix)) = name.rsplit_once('.') else {
            return 0;
        };
        if stem.is_empty() || suffix.is_empty() {
            return 0;
        }
        let ext = &name[stem.len()..];
        let lower;
        let key = if ext.chars().any(char::is_uppercase) {
            lower = ext.to_lowercase();
            lower.as_str()
        } else {
            ext
        };
        if let Some(&id) = self.ids.get(key) {
            return id;
        }
        if self.rows.len() >= u16::MAX as usize {
            return 0;
        }
        let ext_id = self.rows.len() as u16;
        self.ids.insert(key.into(), ext_id);
        self.rows.push(Extension {
            ext_id,
            ext: key.into(),
            color: color(key),
            alloc: 0,
            count: 0,
            pct: 0.0,
        });
        ext_id
    }

    pub fn add(&mut self, id: u16, bytes: u64) {
        self.rows[id as usize].alloc += bytes;
        self.rows[id as usize].count += 1;
    }

    pub fn subtract(&mut self, id: u16, bytes: u64) {
        self.rows[id as usize].alloc -= bytes;
        self.rows[id as usize].count -= 1;
    }

    pub fn ranked(&self) -> Vec<Extension> {
        let mut rows: Vec<_> = self.rows.iter().filter(|r| r.count != 0).cloned().collect();
        rows.sort_unstable_by(|a, b| b.alloc.cmp(&a.alloc).then(a.ext.cmp(&b.ext)));
        let total: u64 = rows.iter().map(|r| r.alloc).sum();
        if rows.len() > 64 {
            let tail = rows.split_off(64);
            rows.push(Extension {
                ext_id: u16::MAX,
                ext: "Other".into(),
                color: color(""),
                alloc: tail.iter().map(|r| r.alloc).sum(),
                count: tail.iter().map(|r| r.count).sum(),
                pct: 0.0,
            });
        }
        for row in &mut rows {
            row.pct = row.alloc as f64 / total.max(1) as f64;
        }
        rows
    }
}
