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

/// Removed however the test ends, and its own each run.
struct Dir(std::path::PathBuf);

impl Dir {
    fn new(what: &str) -> Dir {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("rustgis-zip-geotiff-{what}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_geotiff_member_of_a_zip_on_disk_is_read_by_add_data() {
    let dir = Dir::new("disk");
    let path = dir.0.join("t.zip");
    std::fs::write(&path, zip()).unwrap();
    let mut s = world();
    let added = s.run("layer.addData", &json!({"path": path.display().to_string(), "layer": "d/a.tif"})).unwrap();
    assert_eq!(first_value(&s, added["layer"].as_u64().unwrap() as u32), 1.0);
}

/// A zip with one GeoTIFF whose cells are 7 (and one 3), and the sidecar naming 7 no-data and the band.
fn zip_with_sidecar() -> Vec<u8> {
    use rustgis_data::raster::{ColorHint, Crs, GeoTransform, Raster, geotiff};
    let gt = GeoTransform { origin_x: 10.0, origin_y: 45.04, pixel_width: 0.01, pixel_height: -0.01 };
    let mut cells = vec![7.0f32; 20];
    cells[0] = 3.0;
    let r = Raster::new("m", 5, 4, vec![cells], gt, Crs::LonLat, None, ColorHint::Gray, "Float32").unwrap();
    let pam =
        br#"<PAMDataset><PAMRasterBand band="1"><Description>Mean</Description><NoDataValue>7</NoDataValue></PAMRasterBand></PAMDataset>"#;
    rustgis_data::zip::write(&[("d/m.tif".to_string(), geotiff::write(&r, 0).unwrap()), ("d/m.tif.aux.xml".to_string(), pam.to_vec())])
        .unwrap()
}

#[test]
fn a_sidecar_in_the_zip_still_applies_after_the_project_is_saved_and_opened() {
    let dir = Dir::new("saved");
    let data = base64::engine::general_purpose::STANDARD.encode(zip_with_sidecar());
    let mut s = world();
    let added = s.run("layer.addDataBytes", &json!({"fileName": "t.zip", "data": data, "layer": "d/m.tif"})).unwrap();
    let id = added["layer"].as_u64().unwrap() as u32;
    let look = |s: &Session, id: u32| {
        let r = s.map().layer(id).unwrap().raster.as_ref().unwrap().data.as_ref().unwrap().clone();
        (r.nodata, r.bands[0].name.clone(), r.bands[0].data.iter().filter(|v| r.is_valid(**v)).count())
    };
    assert_eq!(look(&s, id), (Some(7.0), "Mean".to_string(), 1));
    let path = dir.0.join("p.rgis");
    s.run("project.saveAs", &json!({"path": path.display().to_string()})).unwrap();
    let mut t = Session::new(Project::default());
    t.run("project.open", &json!({"path": path.display().to_string()})).unwrap();
    let reopened = t.map().layers.iter().find(|l| l.name == "m").unwrap().id;
    assert_eq!(look(&t, reopened), (Some(7.0), "Mean".to_string(), 1));
}

#[test]
fn what_is_given_for_tables_is_said_to_be_left_out_of_a_geotiff_member() {
    let data = base64::engine::general_purpose::STANDARD.encode(zip());
    let said = |extra: Value| {
        let mut s = world();
        let mark = s.notice_mark();
        let mut p = json!({"fileName": "t.zip", "data": data, "layer": "d/a.tif"});
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        s.run("layer.addDataBytes", &p).unwrap();
        s.notices_since(mark).iter().map(|n| n.text.clone()).filter(|t| t.contains("given with a GeoTIFF member")).collect::<Vec<_>>()
    };
    let one = said(json!({"crs": "EPSG:4326"}));
    assert_eq!(one.len(), 1, "{one:?}");
    assert!(one[0].contains(r#""crs" given with a GeoTIFF member isn't applied to it"#), "{one:?}");
    let two = said(json!({"x": "lon", "y": "lat", "crs": " "}));
    assert!(two[0].contains(r#""x", "y" given with a GeoTIFF member aren't applied"#), "{two:?}");
    // Nothing given (or blank), nothing said.
    assert!(said(json!({"crs": "", "delimiter": null})).is_empty());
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

#[test]
fn a_class_raster_in_a_projected_system_is_the_same_after_the_project_is_saved_and_opened() {
    use rustgis_data::raster::{ColorHint, Crs, GeoTransform, Raster, geotiff};
    let dir = Dir::new("classes");
    let gt = GeoTransform { origin_x: 500_000.0, origin_y: 5_000_000.0, pixel_width: 30.0, pixel_height: -30.0 };
    let cells: Vec<f32> = (0..12).map(|i| (i % 3) as f32).collect();
    let palette = ColorHint::Palette((0..=255u8).map(|i| [i, 255 - i, 40, 255]).collect());
    let r = Raster::new("c", 4, 3, vec![cells], gt, Crs::Epsg(32633), None, palette, "UInt8").unwrap();
    let pam = br#"<PAMDataset><PAMRasterBand band="1"><Description>Cover</Description><NoDataValue>0</NoDataValue><CategoryNames><Category>none</Category><Category>wet</Category><Category>dry</Category></CategoryNames></PAMRasterBand></PAMDataset>"#;
    let zipped =
        rustgis_data::zip::write(&[("d/c.tif".to_string(), geotiff::write(&r, 0).unwrap()), ("d/c.tif.aux.xml".to_string(), pam.to_vec())])
            .unwrap();
    let mut s = world();
    let data = base64::engine::general_purpose::STANDARD.encode(zipped);
    let added = s.run("layer.addDataBytes", &json!({"fileName": "t.zip", "data": data, "layer": "d/c.tif"})).unwrap();
    let look = |s: &Session, id: u32| {
        let layer = s.map().layer(id).unwrap().raster.as_ref().unwrap();
        let r = layer.data.as_ref().unwrap().clone();
        // The colours the layer is drawn with, as the raster and its style say them.
        let drawn = format!("{:?} {:?}", r.color, layer.style);
        (
            r.transform,
            r.crs,
            r.bands[0].data.clone(),
            r.data_type.clone(),
            r.nodata,
            r.bands[0].name.clone(),
            r.bands[0].classes.clone(),
            drawn,
        )
    };
    let before = look(&s, added["layer"].as_u64().unwrap() as u32);
    assert_eq!((before.1, before.3.as_str(), before.4, before.6.len()), (Crs::Epsg(32633), "UInt8", Some(0.0), 3));
    let path = dir.0.join("p.rgis");
    s.run("project.saveAs", &json!({"path": path.display().to_string()})).unwrap();
    let mut t = Session::new(Project::default());
    t.run("project.open", &json!({"path": path.display().to_string()})).unwrap();
    let reopened = t.map().layers.iter().find(|l| l.name == "c").unwrap().id;
    assert_eq!(look(&t, reopened), before);
}
