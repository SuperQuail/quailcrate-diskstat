use super::{Result, Session, string};
use crate::ops::recycle::TrashRequest;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct TrashBatchArgs {
    items: Vec<TrashRequest>,
    #[serde(default)]
    permanent: bool,
}

fn node_id(args: &Value) -> Result<u32> {
    args["nodeId"]
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .ok_or_else(|| "Invalid nodeId".into())
}

impl Session {
    pub(super) fn action(&mut self, operation: &str, args: &Value) -> Result<Value> {
        match operation {
            "scan.cancel" => {
                if let Some(progress) = &self.progress {
                    progress.cancel();
                }
            }
            "scan.start" => self.start(PathBuf::from(string(args, "path")?))?,
            "drive.refresh" => self.refresh(),
            "scan.pickFolder" => self.pick()?,
            "items.trashBatch" => {
                let batch = TrashBatchArgs::deserialize(args).map_err(|e| e.to_string())?;
                self.trash(batch.items, batch.permanent)?;
            }
            "explore.navigate" | "explore.loadMore" => {
                let id = node_id(args)?;
                let analysis = self.analysis.as_ref().ok_or("No completed scan")?;
                if !analysis.tree.get(id).is_some_and(|n| n.is_dir()) {
                    return Err("Unknown directory".into());
                }
                if operation == "explore.navigate"
                    || (self.view.zoom == id && args["offset"].as_u64() == Some(0))
                {
                    self.view.navigate(id);
                } else {
                    let limit = args["limit"].as_u64().unwrap_or(200).clamp(1, 200);
                    self.view.advance(id, limit as usize)?;
                }
                self.set_explorer();
            }
            "item.reveal" => {
                let path = Path::new(string(args, "path")?);
                let tree = &self.analysis.as_ref().ok_or("No completed scan")?.tree;
                let id = if args.get("nodeId").is_some() {
                    node_id(args)?
                } else {
                    tree.find_path(path).ok_or("Unknown path")?
                };
                let matched = tree.path(id).ok_or("Unknown item")?;
                if matched != path {
                    return Err("The item path has changed".into());
                }
                self.reveal(matched)?;
            }
            _ => return Err("Unknown page operation".into()),
        }
        Ok(json!({"accepted":true}))
    }
}

#[test]
fn permanent_deletion_requires_an_explicit_boolean() {
    let legacy = json!({"items":[]});
    assert!(!TrashBatchArgs::deserialize(&legacy).unwrap().permanent);
    for mode in [false, true] {
        let request = json!({"items":[], "permanent":mode});
        assert_eq!(
            TrashBatchArgs::deserialize(&request).unwrap().permanent,
            mode
        );
    }
    for invalid in [json!("true"), json!(1), Value::Null] {
        let request = json!({"items":[], "permanent":invalid});
        assert!(TrashBatchArgs::deserialize(&request).is_err());
    }
}
