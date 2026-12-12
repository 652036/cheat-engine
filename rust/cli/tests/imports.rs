//! Public commands take paths only from argv. No automatic part discovery.
use ce_core::{PointerSet, Search};
use serde_json::{Value, json};
use std::{fs, process::Command};

fn run(dir: &tempfile::TempDir, args: &[&str], ok: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_ce-cli"))
        .current_dir(dir)
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        ok,
        "{args:?} stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(if ok { &output.stdout } else { &output.stderr }).unwrap()
}

#[test]
fn original_pointer_results_need_named_parts_and_do_not_clobber_any_input() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut image = [0u8; 32];
    image[0] = 16;
    fs::write(root.join("image.bin"), image).unwrap();
    let header = [0xce, 2, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0];
    fs::write(root.join("data.PTR"), header).unwrap();
    let mut row = [0u8; 20];
    row[..4].fill(0xff);
    row[12] = 1;
    fs::write(root.join("data.PTR.results.0"), row).unwrap();
    fs::write(root.join("data.PTR.results.1"), [0]).unwrap();
    let info = run(&dir, &["import", "inspect", "data.PTR"], true);
    assert_eq!(info["header"]["entry_size"], 20);
    let mut args = [
        "import",
        "pointers",
        "image.bin",
        "data.PTR",
        "--part",
        "data.PTR.results.0",
        "--target",
        "10",
        "--pointer-width",
        "4",
        "--save",
        "kept.ceptr",
    ];
    let result = run(&dir, &args, true);
    assert_eq!(result["count"], 1);
    assert_eq!(result["preview"][0]["offsets"], json!([0]));
    assert_eq!(
        PointerSet::load(&root.join("kept.ceptr"))
            .unwrap()
            .results
            .paths
            .len(),
        1
    );
    assert!(run(&dir, &args, false)["error"].is_string());
    for file in ["data.PTR", "data.PTR.results.0", "image.bin"] {
        args[11] = file;
        assert!(run(&dir, &args, false)["error"].is_string());
    }
    assert_eq!(fs::read(root.join("data.PTR")).unwrap(), header);
    assert_eq!(fs::read(root.join("data.PTR.results.0")).unwrap(), row);
    assert_eq!(fs::read(root.join("image.bin")).unwrap(), image);
    args[11] = "partial.ceptr";
    args[5] = "data.PTR.results.1";
    assert!(run(&dir, &args, false)["error"].is_string());
    assert!(!root.join("partial.ceptr").exists());
    let recheck = run(
        &dir,
        &["pointers", "image.bin", "10", "--load-paths", "kept.ceptr"],
        true,
    );
    assert_eq!(recheck["paths"], result["preview"]);
}

#[test]
fn original_scan_is_a_verified_session_and_can_be_used_for_a_followup() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("image.bin"), [1, 0, 2, 0, 3, 0]).unwrap();
    fs::write(root.join("later.bin"), [2, 0, 2, 0, 4, 0]).unwrap();
    let addresses = b"\x06NORMAL\x00\x00\x00\x00\x02\x00\x00\x00";
    fs::write(root.join("ADDRESSES.FIRST"), addresses).unwrap();
    fs::write(root.join("MEMORY.FIRST"), [1, 0, 2, 0]).unwrap();
    let info = run(&dir, &["import", "inspect", "ADDRESSES.FIRST"], true);
    assert_eq!(info["format"], "NORMAL");
    fs::write(root.join("ADDRESSES.PTR"), addresses).unwrap();
    let collision = run(&dir, &["import", "inspect", "ADDRESSES.PTR"], true);
    assert_eq!(collision["format"], "NORMAL");
    let mut args = [
        "import",
        "scan",
        "image.bin",
        "ADDRESSES.FIRST",
        "MEMORY.FIRST",
        "--address-width",
        "4",
        "--type",
        "u16",
        "--limit",
        "1",
        "--save",
        "saved.cescan",
    ];
    let result = run(&dir, &args, true);
    assert_eq!(result["count"], 2);
    assert_eq!(
        result["preview"],
        json!([{"address":0,"bytes":[1,0],"value":"1"}])
    );
    let search = Search::load(&root.join("saved.cescan")).unwrap();
    assert_eq!(search.len(), 2);
    assert_eq!(search.image().bytes(), &[1, 0, 2, 0, 3, 0]);
    let next = run(
        &dir,
        &[
            "scan",
            "--resume",
            "saved.cescan",
            "--next",
            "later.bin",
            "increased",
        ],
        true,
    );
    assert_eq!(next["count"], 1);
    for file in [
        "ADDRESSES.FIRST",
        "MEMORY.FIRST",
        "image.bin",
        "saved.cescan",
    ] {
        args[12] = file;
        assert!(run(&dir, &args, false)["error"].is_string());
    }
    assert_eq!(fs::read(root.join("ADDRESSES.FIRST")).unwrap(), addresses);
    assert_eq!(fs::read(root.join("MEMORY.FIRST")).unwrap(), [1, 0, 2, 0]);
    args[2] = "later.bin";
    args[12] = "wrong.cescan";
    let failure = run(&dir, &args, false);
    assert!(failure["error"].as_str().unwrap().contains("历史字节"));
    assert!(!root.join("wrong.cescan").exists());
}
