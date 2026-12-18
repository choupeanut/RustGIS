//! `labels.report`: which names the map placed and which it left out (#4883).

use super::*;
use rustgis_data::{Dataset, Field, FieldType, Geometry, GeometryType, Value as Cell};

/// Three towns, two of them on nearly the same spot, so the longer name can't fit beside the
/// shorter one; a view that shows them at a size where the third has room.
fn towns() -> Session {
    let mut ds = Dataset::new("towns", GeometryType::Point, vec![Field::new("nome", FieldType::Text)]);
    for (x, name) in [(0.0, "Ouro"), (0.0001, "Santa Maria de Itabira"), (0.2, "Mariana")] {
        ds.push(Some(Geometry::Point(rustgis_geom::Coord::new(x, 0.0))), vec![Cell::Text(name.into())]);
    }
    let mut s = Session::new(Project::default());
    s.map_mut().add_dataset(ds);
    s.run("labels.field", &json!({"layer": "towns", "field": "nome"})).unwrap();
    s.run("labels.placement", &json!({"layer": "towns", "otherPositions": false})).unwrap();
    s.run("map.zoomToExtent", &json!({"extent": [-0.1, -0.1, 0.3, 0.1]})).unwrap();
    s
}

fn feature_ids(s: &Session) -> Vec<u64> {
    s.map().layer_by_name("towns").unwrap().dataset.features.rows().map(|f| f.id()).collect()
}

#[test]
fn a_report_counts_the_names_placed_and_the_one_left_out() {
    let mut s = towns();
    let report = s.run("labels.report", &json!({"layer": "towns"})).unwrap();
    let ids = feature_ids(&s);
    assert_eq!(report["layers"], json!([{"layer": "towns", "class": "Default", "placed": 2, "unplaced": 1, "moved": 0}]));
    assert_eq!(report["unplaced"], json!([{"layer": "towns", "feature": ids[1], "class": "Default", "text": "Santa Maria de Itabira"}]));
    assert_eq!(report["truncated"], json!(false));
    assert!(report.get("placed").is_none(), "the placed names only when asked");
}

#[test]
fn the_report_changes_nothing() {
    let mut s = towns();
    let before = (serde_json::to_string(&s.project).unwrap(), s.dirty(), s.map().label_display, s.undo_depth());
    let notices = s.notice_mark();
    s.run("labels.report", &json!({})).unwrap();
    assert_eq!((serde_json::to_string(&s.project).unwrap(), s.dirty(), s.map().label_display, s.undo_depth()), before);
    assert!(s.notices_since(notices).is_empty(), "{:?}", s.notices_since(notices));
}

#[test]
fn limit_cuts_the_list_and_not_the_counts() {
    let mut s = towns();
    // A fourth name on the same spot: two are left out.
    let id = s.map().layer_by_name("towns").unwrap().id;
    let ds = &mut s.map_mut().layer_mut(id).unwrap().dataset;
    ds.push(Some(Geometry::Point(rustgis_geom::Coord::new(0.0002, 0.0))), vec![Cell::Text("Conceição do Mato Dentro".into())]);
    let full = s.run("labels.report", &json!({})).unwrap();
    assert_eq!(full["layers"][0]["unplaced"], json!(2));
    assert_eq!(full["unplaced"].as_array().unwrap().len(), 2);
    assert_eq!(full["truncated"], json!(false));
    let cut = s.run("labels.report", &json!({"limit": 1})).unwrap();
    assert_eq!(cut["unplaced"].as_array().unwrap().len(), 1);
    assert_eq!(cut["layers"][0]["unplaced"], json!(2));
    assert_eq!(cut["truncated"], json!(true));
}

/// A page with a 100 mm frame on the towns' map centred between them, at 1:`scale`.
fn framed(s: &mut Session, scale: f64) -> Value {
    s.run("layout.new", &json!({"name": "Page", "template": "blank", "page": "a4"})).unwrap();
    let frame = s.run("layout.addFrame", &json!({"x": 10, "y": 10, "w": 100, "h": 100})).unwrap()["element"].clone();
    s.run("layout.update", &json!({"element": frame, "center": [0.1, 0.0], "scale": scale})).unwrap();
    frame
}

fn counts(report: &Value) -> (u64, u64) {
    let layer = &report["layers"][0];
    (layer["placed"].as_u64().unwrap(), layer["unplaced"].as_u64().unwrap())
}

#[test]
fn the_counts_follow_the_frame_not_the_view() {
    let mut s = towns();
    assert_eq!(counts(&s.run("labels.report", &json!({})).unwrap()), (2, 1), "the view");
    let frame = framed(&mut s, 500_000.0);
    // Wide enough for the three towns, as in the view.
    let near = s.run("labels.report", &json!({"layout": "Page", "frame": frame})).unwrap();
    assert_eq!(counts(&near), (2, 1), "{near}");
    // Far out, the three names crowd one another.
    s.run("layout.update", &json!({"element": frame, "scale": 50_000_000.0})).unwrap();
    let far = s.run("labels.report", &json!({"layout": "Page"})).unwrap();
    assert_eq!(counts(&far), (1, 2), "{far}");
    assert_eq!(far["unplaced"].as_array().unwrap().len(), 2);
    // The view is as it was.
    assert_eq!(counts(&s.run("labels.report", &json!({})).unwrap()), (2, 1));
}

#[test]
fn width_and_height_size_the_view() {
    let mut s = towns();
    // A window of 64 pixels round the centre shows none of the three towns.
    let small = s.run("labels.report", &json!({"width": 64, "height": 64})).unwrap();
    assert_eq!(counts(&small), (0, 0), "{small}");
    assert_eq!(counts(&s.run("labels.report", &json!({"width": "900", "height": 600})).unwrap()), (2, 1));
}

#[test]
fn placed_lists_the_names_with_their_centres() {
    let mut s = towns();
    let report = s.run("labels.report", &json!({"placed": true})).unwrap();
    let placed = report["placed"].as_array().unwrap();
    let names: Vec<&str> = placed.iter().map(|n| n["text"].as_str().unwrap()).collect();
    assert_eq!(names, ["Ouro", "Mariana"], "{report}");
    for (n, x) in placed.iter().zip([0.0, 0.2]) {
        let at = n["at"].as_array().unwrap();
        assert!((at[0].as_f64().unwrap() - x).abs() < 0.05 && at[1].as_f64().unwrap().abs() < 0.05, "{n}");
    }
}

#[test]
fn a_callout_moved_name_is_counted_as_moved() {
    let mut s = world();
    s.run("labels.enable", &json!({"layer": "Cities", "on": true})).unwrap();
    s.run("labels.placement", &json!({"layer": "Cities", "callout": 60, "clearance": 10, "otherPositions": false})).unwrap();
    let report = s.run("labels.report", &json!({"layer": "Cities"})).unwrap();
    let layer = &report["layers"][0];
    assert!(layer["moved"].as_u64().unwrap() > 0, "{report}");
    assert!(layer["moved"].as_u64() <= layer["placed"].as_u64(), "{report}");
    // Without a callout nothing is moved.
    s.run("labels.placement", &json!({"layer": "Cities", "callout": false})).unwrap();
    assert_eq!(s.run("labels.report", &json!({"layer": "Cities"})).unwrap()["layers"][0]["moved"], json!(0));
}

#[test]
fn no_layer_with_labels_on_gives_an_empty_report() {
    let mut s = Session::new(Project::default());
    let report = s.run("labels.report", &json!({})).unwrap();
    assert_eq!(report, json!({"layers": [], "unplaced": [], "truncated": false}));
}

#[test]
fn hostile_values_are_refused_or_answered() {
    let mut s = towns();
    for bad in [
        json!({"limit": 0}),
        json!({"limit": 2001}),
        json!({"limit": -1}),
        json!({"limit": 1.5}),
        json!({"limit": "1e400"}),
        json!({"limit": [1]}),
        json!({"width": "1e400"}),
        json!({"width": 63}),
        json!({"height": 8193}),
        json!({"height": {}}),
        json!({"placed": 3}),
        json!({"layer": "nowhere"}),
        json!({"layer": []}),
        json!({"layer": [[]]}),
        json!({"layer": [{"a": 1}]}),
        json!({"layer": true}),
        json!({"layout": "nowhere"}),
        json!({"layout": 7}),
        json!({"layout": [1]}),
    ] {
        assert!(s.run("labels.report", &bad).is_err(), "{bad}");
    }
    // Several layers, and the same one twice.
    let two = s.run("labels.report", &json!({"layer": ["towns", "towns"]})).unwrap();
    assert_eq!(two["layers"].as_array().unwrap().len(), 1);
    // Null is not given.
    s.run("labels.report", &json!({"limit": null, "width": null, "layer": null, "layout": null, "placed": null})).unwrap();
    // A frame is sized by its page, not by pixels.
    let frame = framed(&mut s, 500_000.0);
    assert!(s.run("labels.report", &json!({"layout": "Page", "width": 100})).is_err());
    assert!(s.run("labels.report", &json!({"layout": "Page", "frame": 99})).is_err());
    let _ = frame;
    // Labels paused, or off for a layer asked for.
    s.run("labels.enable", &json!({"layer": "towns", "on": false})).unwrap();
    let off = s.run("labels.report", &json!({"layer": "towns"})).unwrap_err().to_string();
    assert!(off.contains("towns: its labels are off"), "{off}");
    assert_eq!(s.run("labels.report", &json!({})).unwrap()["layers"], json!([]), "not named: left out");
    s.run("labels.enable", &json!({"layer": "towns", "on": true})).unwrap();
    s.run("labels.pause", &json!({"on": true})).unwrap();
    let paused = s.run("labels.report", &json!({})).unwrap_err().to_string();
    assert!(paused.contains("labels are paused"), "{paused}");
}

#[test]
fn a_long_name_is_cut_in_the_list() {
    let mut s = towns();
    let id = s.map().layer_by_name("towns").unwrap().id;
    let long = "x".repeat(500);
    s.map_mut().layer_mut(id).unwrap().dataset.push(Some(Geometry::Point(rustgis_geom::Coord::new(0.00005, 0.0))), vec![Cell::Text(long)]);
    let report = s.run("labels.report", &json!({"limit": 2000})).unwrap();
    let text = report["unplaced"].as_array().unwrap().iter().map(|n| n["text"].as_str().unwrap().chars().count()).max().unwrap();
    assert!(text <= 201, "{text}");
}
