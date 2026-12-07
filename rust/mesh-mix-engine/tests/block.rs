use std::fs;

#[test]
fn block_converts_to_one_six_plane_solid() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/samples/block.stl");
    let bytes = fs::read(path).expect("the sample block is committed");
    let (step, report) = mesh_mix_engine::convert_stl_bytes(&bytes).expect("block converts");
    let report: serde_json::Value = serde_json::from_str(&report).expect("report is JSON");
    assert_eq!(report["faces"], 6);
    assert_eq!(report["planes"], 6);
    assert_eq!(report["step_solids"], 1);
    assert_eq!(report["closed"], true);
    let volume = report["volume"].as_f64().expect("volume");
    assert!((volume - 24_000.0).abs() < 1e-3, "{volume}");
    let text = std::str::from_utf8(&step).expect("STEP is UTF-8");
    assert!(text.starts_with("ISO-10303-21;"));
}
