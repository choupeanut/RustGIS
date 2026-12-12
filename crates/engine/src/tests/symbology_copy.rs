//! `layer.copySymbology` and `layer.pasteSymbology`: one layer's symbology onto others (#4060).

use serde_json::{Value, json};

use crate::Session;

/// The sample world with `Countries copy` and `Countries copy 2` beside Countries, each drawn as one
/// plain symbol at 40 % transparency, while Countries is graduated on its population.
fn with_copies() -> Session {
    let mut s = super::world();
    s.run("layer.copy", &json!({"layer": "Countries"})).unwrap();
    s.run("layer.paste", &Value::Null).unwrap();
    s.run("layer.paste", &Value::Null).unwrap();
    let copies: Vec<String> = s.map().layers.iter().filter(|l| l.name.starts_with("Countries copy")).map(|l| l.name.clone()).collect();
    assert_eq!(copies.len(), 2, "{copies:?}");
    for c in &copies {
        s.run("layer.symbology", &json!({"layer": c, "type": "single"})).unwrap();
        s.run("layer.transparency", &json!({"layer": c, "value": 40})).unwrap();
    }
    s
}

fn look(s: &Session, layer: &str) -> (String, f32) {
    let l = s.map().layer_by_name(layer).unwrap();
    (format!("{:?}", l.renderer), l.transparency)
}

fn said(s: &Session, mark: u64) -> Vec<String> {
    s.notices_since(mark).iter().map(|n| n.text.clone()).collect()
}

#[test]
fn paste_symbology_makes_two_polygon_layers_alike() {
    let mut s = with_copies();
    s.run("layer.transparency", &json!({"layer": "Countries", "value": 25})).unwrap();
    s.run("layer.fillLayers", &json!({"layer": "Countries", "fills": [{"color": "#336699"}, {"color": "#99cc33"}]})).unwrap();
    let want = look(&s, "Countries");
    assert_ne!(look(&s, "Countries copy"), want);
    let before = look(&s, "Countries copy");
    let mark = s.notice_mark();
    let r = s.run("layer.copySymbology", &json!({"layer": "Countries"})).unwrap();
    assert_eq!(r["copied"], "Countries");
    assert_eq!(said(&s, mark), ["Copied the symbology of Countries"]);
    assert_eq!(look(&s, "Countries copy"), before, "a copy changes no layer");
    let depth = s.undo_depth();
    let mark = s.notice_mark();
    s.run("layer.pasteSymbology", &json!({"layer": "Countries copy"})).unwrap();
    assert_eq!(said(&s, mark), ["Pasted the symbology of Countries onto Countries copy"]);
    assert_eq!(look(&s, "Countries copy"), want);
    let (a, b) = (s.map().layer_by_name("Countries").unwrap(), s.map().layer_by_name("Countries copy").unwrap());
    assert_eq!(a.fill_layers.len(), 2);
    assert_eq!(format!("{:?}", a.fill_layers), format!("{:?}", b.fill_layers), "its stacked fills come too");
    assert_eq!(b.name, "Countries copy");
    assert_eq!(s.undo_depth(), depth + 1);
    s.run("edit.undo", &Value::Null).unwrap();
    assert_eq!(look(&s, "Countries copy"), before);
    assert!(s.map().layer_by_name("Countries copy").unwrap().fill_layers.is_empty());
}

#[test]
fn paste_symbology_goes_onto_every_picked_layer_in_one_undo_step() {
    let mut s = with_copies();
    let before = look(&s, "Countries copy");
    s.run("layer.copySymbology", &json!({"layer": "Countries"})).unwrap();
    s.run("layer.select", &json!({"layer": ["Countries copy", "Countries copy 2"]})).unwrap();
    let (depth, mark) = (s.undo_depth(), s.notice_mark());
    s.run("layer.pasteSymbology", &Value::Null).unwrap();
    assert_eq!(said(&s, mark), ["Pasted the symbology of Countries onto 2 layers"]);
    let want = look(&s, "Countries");
    assert_eq!(look(&s, "Countries copy"), want);
    assert_eq!(look(&s, "Countries copy 2"), want);
    assert_eq!(s.undo_depth(), depth + 1);
    s.run("edit.undo", &Value::Null).unwrap();
    assert_eq!(look(&s, "Countries copy"), before);
    assert_eq!(look(&s, "Countries copy 2"), before);
}

#[test]
fn paste_symbology_skips_a_layer_it_cannot_draw_and_says_so() {
    let mut s = with_copies();
    s.run("layer.copySymbology", &json!({"layer": "Countries"})).unwrap();
    let (cities, lakes) = (look(&s, "Cities"), look(&s, "Lakes"));
    assert!(s.map().layer_by_name("Lakes").unwrap().dataset.field_index("pop_est").is_none());
    let mark = s.notice_mark();
    s.run("layer.pasteSymbology", &json!({"layer": ["Cities", "Lakes", "Countries copy"]})).unwrap();
    assert_eq!(look(&s, "Cities"), cities);
    assert_eq!(look(&s, "Lakes"), lakes);
    assert_eq!(look(&s, "Countries copy"), look(&s, "Countries"));
    let notes = said(&s, mark).join("\n");
    assert!(
        notes.contains("Paste Symbology: Cities is a Point layer; the symbology copied from Countries is for Polygon layers"),
        "{notes}"
    );
    assert!(notes.contains("Lakes has no field 'pop_est', which the symbology copied from Countries draws by"), "{notes}");
    assert!(notes.contains("Pasted the symbology of Countries onto Countries copy"), "{notes}");
    // Nothing it can draw: an error, and nothing changed.
    let depth = s.undo_depth();
    let err = s.run("layer.pasteSymbology", &json!({"layer": "Cities"})).unwrap_err();
    assert_eq!(err, "Cities is a Point layer; the symbology copied from Countries is for Polygon layers");
    assert_eq!(s.undo_depth(), depth);
    assert_eq!(look(&s, "Cities"), cities);
}

#[test]
fn paste_symbology_needs_a_copy_and_a_layer_to_copy_it_from() {
    let mut s = super::world();
    let err = s.run("layer.pasteSymbology", &json!({"layer": "Cities"})).unwrap_err();
    assert!(err.contains("copy a layer's symbology first (Layers › Copy Symbology)"), "{err}");
    let err = s.run("layer.copySymbology", &json!({"layer": "Nowhere"})).unwrap_err();
    assert!(err.contains("Nowhere"), "{err}");
    for bad in [json!({"layer": []}), json!({"layer": ["Cities", "Rivers"]}), json!({"layer": {"a": 1}}), json!({"layer": f64::INFINITY})] {
        let _ = s.run("layer.copySymbology", &bad);
    }
    s.run("layer.copySymbology", &json!({"layer": "Cities"})).unwrap();
    s.run("layer.remove", &json!({"layer": "Cities"})).unwrap();
    // The clipboard owns what it copied: the layer it came from may be gone.
    s.run("layer.pasteSymbology", &json!({"layer": "Rivers"})).unwrap_err();
    for bad in [json!({"layer": []}), json!({"layer": [{}]}), json!({"layer": [null]}), json!({"layer": ["No such layer"]})] {
        assert!(s.run("layer.pasteSymbology", &bad).is_err(), "{bad}");
    }
    let many: Vec<Value> = (0..10_001).map(|i| json!(i)).collect();
    assert!(s.run("layer.pasteSymbology", &json!({"layer": many})).is_err(), "a list this long is refused");
}

#[test]
fn a_graphics_layer_has_no_symbology_to_copy() {
    let mut s = super::world();
    s.run("graphics.newLayer", &json!({"name": "Notes"})).unwrap();
    let name = "Notes".to_string();
    assert!(s.map().layer_by_name(&name).unwrap().graphics);
    let err = s.run("layer.copySymbology", &json!({"layer": name})).unwrap_err();
    assert_eq!(err, format!("{name} is a graphics layer: each graphic has its own style, so it has no symbology to copy"));
}

fn with_dem(names: &[&str]) -> Session {
    let mut s = super::world();
    for name in names {
        s.run("layer.addDataBytes", &json!({"fileName": format!("{name}.tif"), "data": super::dem_b64()})).unwrap();
    }
    s
}

fn raster_look(s: &Session, layer: &str) -> String {
    let l = s.map().layer_by_name(layer).unwrap();
    format!("{:?} {}", l.raster.as_ref().unwrap().style, l.transparency)
}

#[test]
fn paste_symbology_between_rasters() {
    let mut s = with_dem(&["a", "b"]);
    s.run("raster.symbology", &json!({"layer": "a", "type": "stretch", "ramp": "viridis"})).unwrap();
    s.run("raster.enhance", &json!({"layer": "a", "brightness": 20, "contrast": 10, "gamma": 1.5})).unwrap();
    s.run("layer.transparency", &json!({"layer": "a", "value": 30})).unwrap();
    assert_ne!(raster_look(&s, "a"), raster_look(&s, "b"));
    s.run("layer.copySymbology", &json!({"layer": "a"})).unwrap();
    s.run("layer.pasteSymbology", &json!({"layer": "b"})).unwrap();
    assert_eq!(raster_look(&s, "a"), raster_look(&s, "b"));
    // A raster's symbology isn't a feature layer's, either way.
    let cities = look(&s, "Cities");
    let err = s.run("layer.pasteSymbology", &json!({"layer": "Cities"})).unwrap_err();
    assert_eq!(err, "Cities is a feature layer; the symbology copied from a is for rasters");
    assert_eq!(look(&s, "Cities"), cities);
    s.run("layer.copySymbology", &json!({"layer": "Cities"})).unwrap();
    let err = s.run("layer.pasteSymbology", &json!({"layer": "b"})).unwrap_err();
    assert_eq!(err, "b is a raster; the symbology copied from Cities is for feature layers");
}

#[test]
fn raster_symbology_that_needs_more_bands_or_a_colour_table_is_refused() {
    let mut s = with_dem(&["a", "b"]);
    // A raster with no palette is drawn through a ramp: take a Colormap and an RGB from a layer that has them.
    let colour = |s: &mut Session, style: rustgis_map::RasterRenderer| {
        let l = s.map().layer_by_name("a").unwrap().id;
        s.map_mut().layer_mut(l).unwrap().raster.as_mut().unwrap().style.renderer = style;
        s.run("layer.copySymbology", &json!({"layer": "a"})).unwrap();
    };
    let before = raster_look(&s, "b");
    colour(&mut s, rustgis_map::RasterRenderer::Rgb { red: 0, green: 1, blue: 2 });
    let err = s.run("layer.pasteSymbology", &json!({"layer": "b"})).unwrap_err();
    assert_eq!(err, "b has 1 band(s); the symbology copied from a draws band 3");
    colour(&mut s, rustgis_map::RasterRenderer::Colormap { class_labels: Default::default(), class_colors: Default::default() });
    let err = s.run("layer.pasteSymbology", &json!({"layer": "b"})).unwrap_err();
    assert_eq!(err, "b has no colour table, which the symbology copied from a draws with");
    assert_eq!(raster_look(&s, "b"), before);
}
