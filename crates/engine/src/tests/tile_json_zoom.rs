//! Zoom To Tile Layer for a raster layer added by a TileJSON address (#3760).
use super::*;

/// A raster TileJSON address's layer zooms to its document's `bounds` once the document arrives;
/// one without bounds, or that can't be read, says so, and no secret in the address reaches the
/// error. The tiles' cache is process-wide, so this runs in an instance of its own.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_raster_tilejson_layer_zooms_to_its_documents_bounds() {
    if isolate_process_test("tests::tile_json_zoom::a_raster_tilejson_layer_zooms_to_its_documents_bounds") {
        return;
    }
    crate::render::rustgis_tiles::cache::set_fetcher(|url, done| {
        done(if url.contains("/bounded.json") {
            Ok(br#"{"tiles": ["https://tj.example/{z}/{x}/{y}.png"], "bounds": [-10, 40, 20, 60]}"#.to_vec())
        } else if url.contains("/plain.json") {
            Ok(br#"{"tiles": ["https://tj.example/{z}/{x}/{y}.png"]}"#.to_vec())
        } else {
            Err(format!("HTTP 500 from {url}"))
        });
    });
    let mut s = world();
    let zoom = |s: &mut Session, name: &str| {
        let mut last = Err(String::new());
        for _ in 0..5 {
            last = s.run("map.zoomToTiles", &json!({"name": name}));
            if !last.as_ref().err().is_some_and(|e| e.contains("still being read")) {
                break;
            }
            crate::render::rustgis_tiles::cache::wait(std::time::Duration::from_secs(2));
        }
        last
    };
    for (name, file) in [("Bounded", "bounded"), ("Plain", "plain"), ("Broken", "broken")] {
        let url = format!("https://tj.example/{file}.json?token=SECRETKEY");
        s.run("map.addTiles", &json!({"url": url, "kind": "raster", "name": name})).unwrap();
    }
    s.run("map.zoomToExtent", &json!({"extent": [100.0, -10.0, 110.0, 0.0]})).unwrap();
    let before = s.map().camera.center;
    let r = zoom(&mut s, "Bounded").unwrap();
    assert_eq!(r["bounds"], json!([-10.0, 40.0, 20.0, 60.0]), "{r}");
    assert_ne!(s.map().camera.center, before, "the map moved to the document's bounds");
    for (name, says) in [("Plain", "Plain: the TileJSON gives no bounds"), ("Broken", "Broken: ")] {
        let e = zoom(&mut s, name).unwrap_err();
        assert!(e.contains(says), "{e}");
        assert!(!e.contains("SECRETKEY"), "the secret reached the error: {e}");
    }
}
