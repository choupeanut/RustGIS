//! A GeoTIFF member of a zip is a raster layer when `layer` names it (#3886).

use super::*;
use base64::Engine;

fn tiff(fill: f32) -> Vec<u8> {
    use rustgis_data::raster::{ColorHint, Crs, GeoTransform, Raster, geotiff};
    let gt = GeoTransform { origin_x: 10.0, origin_y: 45.04, pixel_width: 0.01, pixel_height: -0.01 };
    let r = Raster::new("m", 5, 4, vec![vec![fill; 20]], gt, Crs::LonLat, None, ColorHint::Gray, "Float32").unwrap();
    geotiff::write(&r, 0).unwrap()
}

fn zip() -> Vec<u8> {
    let entries =
        vec![("d/a.tif".to_string(), tiff(1.0)), ("d/b.tif".to_string(), tiff(2.0)), ("d/legend.txt".to_string(), b"legend".to_vec())];
    rustgis_data::zip::write(&entries).unwrap()
}

fn first_value(s: &Session, id: u32) -> f32 {
    s.map().layer(id).unwrap().raster.as_ref().unwrap().data.as_ref().unwrap().bands[0].data[0]
}

#[test]
fn a_geotiff_member_picked_with_layer_is_a_raster_layer() {
    let data = base64::engine::general_purpose::STANDARD.encode(zip());
    let mut s = world();
    let added = s.run("layer.addDataBytes", &json!({"fileName": "t.zip", "data": data, "layer": "d/b.tif"})).unwrap();
    let id = added["layer"].as_u64().unwrap() as u32;
    assert_eq!(first_value(&s, id), 2.0);
    assert_eq!(s.map().layer(id).unwrap().name, "b");
    // Its file name picks it when no other member has it.
    let by_name = s.run("layer.addDataBytes", &json!({"fileName": "t.zip", "data": data, "layer": "A.TIF", "name": "first"})).unwrap();
    assert_eq!(first_value(&s, by_name["layer"].as_u64().unwrap() as u32), 1.0);
    // The way back.
    let before = s.map().layers.len();
    s.run("edit.undo", &Value::Null).unwrap();
    assert_eq!(s.map().layers.len(), before - 1);
}

#[test]
fn a_geotiff_member_of_a_zip_on_disk_is_read_by_add_data() {
    let dir = std::env::temp_dir().join(format!("rustgis-zip-geotiff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.zip");
    std::fs::write(&path, zip()).unwrap();
    let mut s = world();
    let added = s.run("layer.addData", &json!({"path": path.display().to_string(), "layer": "d/a.tif"})).unwrap();
    assert_eq!(first_value(&s, added["layer"].as_u64().unwrap() as u32), 1.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_member_that_is_not_there_names_the_geotiff_members() {
    let data = base64::engine::general_purpose::STANDARD.encode(zip());
    let mut s = world();
    let layers = s.map().layers.len();
    let e = s.run("layer.addDataBytes", &json!({"fileName": "t.zip", "data": data, "layer": "d/c.tif"})).unwrap_err();
    assert!(e.contains("no GeoTIFF member 'd/c.tif' (GeoTIFF members: d/a.tif, d/b.tif)"), "{e}");
    assert_eq!(s.map().layers.len(), layers);
}

#[test]
fn a_zip_of_geotiffs_without_layer_says_how_to_pick() {
    let only = rustgis_data::zip::write(&[("a.tif".to_string(), tiff(1.0))]).unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(only);
    let e = world().run("layer.addDataBytes", &json!({"fileName": "t.zip", "data": data})).unwrap_err();
    assert!(e.contains(r#"1 GeoTIFF member not added (a.tif): name one with "layer", such as a.tif"#), "{e}");
}
