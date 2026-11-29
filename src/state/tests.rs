use super::*;
use crate::vfs::flat_fixture;

fn ready(count: usize) -> Session {
    let analysis = Analysis::new(flat_fixture(count));
    let mut s = Session {
        target: analysis.tree.root.clone(),
        overview: Some(analysis.overview()),
        analysis: Some(analysis),
        ..Session::default()
    };
    s.set_explorer();
    s
}

#[test]
fn paged_directories_fit_the_host_budget_and_conserve_allocation() {
    let mut s = ready(50_000);
    let first = s.page();
    let bytes = serde_json::to_vec(&first).unwrap().len();
    let explorer = &first["explorer"];
    let rows = explorer["children"].as_array().unwrap();
    assert_eq!(rows.len(), 200);
    assert_eq!(first["largeFiles"].as_array().unwrap().len(), 150);
    assert!(bytes < 480 * 1024);
    assert_eq!(explorer["hasMore"], true);
    let tiles = explorer["treemap"].as_array().unwrap();
    assert_eq!(tiles.len(), 40);
    assert_eq!(
        tiles
            .iter()
            .map(|t| t["bytes"].as_u64().unwrap())
            .sum::<u64>(),
        50_000 * 4096
    );
    for cell in tiles {
        let val = |k: &str| cell[k].as_f64().unwrap();
        assert!(val("w") > 0.0 && val("h") > 0.0);
        assert!(val("x") + val("w") <= 100.00001 && val("y") + val("h") <= 100.00001);
    }
    assert!(serde_json::to_vec(tiles).unwrap().len() < 30 * 1024);
    assert!(explorer["sunburst"].as_array().unwrap().is_empty());
    s.action("explore.loadMore", &json!({"nodeId":0,"limit":8}))
        .unwrap();
    let next = s.page();
    assert_eq!(next["explorer"]["offset"], rows.len());
    assert_eq!(next["explorer"]["children"].as_array().unwrap().len(), 8);
    assert_ne!(next["explorer"]["children"][0]["nodeId"], rows[0]["nodeId"]);
    s.action("explore.navigate", &json!({"nodeId":0})).unwrap();
    assert_eq!(s.page()["explorer"]["children"][0], rows[0]);
    eprintln!(
        "50,000 files, {bytes} byte page, {} rows, {} tiles",
        rows.len(),
        tiles.len()
    );
}

#[test]
fn protected_trash_request_is_rejected_before_starting_a_worker() {
    let mut s = ready(1);
    assert!(
        s.action(
            "items.trashBatch",
            &json!({"items":[{
                "path":r"C:\Windows\System32","nodeId":1,"mode":"removeDir","expectBytes":4096
            }]})
        )
        .is_err()
    );
    assert!(s.cleaning.is_none() && s.jobs.is_empty());
}

#[test]
fn navigation_rejects_stale_pages_and_files() {
    let mut s = ready(3);
    assert!(s.action("explore.navigate", &json!({"nodeId":1})).is_err());
    assert!(s.action("explore.loadMore", &json!({"nodeId":0})).is_err());
    assert_eq!(
        s.page()["explorer"]["sunburst"].as_array().unwrap().len(),
        3
    );
}

#[test]
fn oversized_rankings_keep_full_paths_and_stay_below_the_wire_limit() {
    let mut page = view::empty_overview();
    let parent = "长路径".repeat(200);
    for key in ["largeFiles", "devCaches"] {
        page[key] = (0..150)
            .map(|id| json!({"nodeId":id,"path":format!(r"C:\{parent}\{id}")}))
            .collect();
    }
    assert!(serde_json::to_vec(&page).unwrap().len() >= 480 * 1024);
    view::enforce_budget(&mut page);
    assert!(serde_json::to_vec(&page).unwrap().len() < 480 * 1024);
    for key in ["largeFiles", "devCaches"] {
        let rows = page[key].as_array().unwrap();
        assert!(!rows.is_empty() && rows.len() < 150);
        assert_eq!(rows[0]["path"], format!(r"C:\{parent}\0"));
    }
}
