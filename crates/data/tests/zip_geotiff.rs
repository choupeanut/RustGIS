//! GeoTIFFs in a zip (#3886): named when a zip's reader leaves them out.

use rustgis_data::io::{CsvOptions, read_zip_layers};
use rustgis_data::loss::LossCode;
use rustgis_data::raster::{ColorHint, Crs, GeoTransform, Raster, geotiff};

fn tiff(fill: f32) -> Vec<u8> {
    let transform = GeoTransform { origin_x: 10.0, origin_y: 20.0, pixel_width: 0.5, pixel_height: -0.5 };
    let r = Raster::new("m", 4, 3, vec![vec![fill; 12]], transform, Crs::LonLat, None, ColorHint::Gray, "Float32").unwrap();
    geotiff::write(&r, 0).unwrap()
}

fn zip(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let entries: Vec<(String, Vec<u8>)> = entries.iter().map(|(n, b)| (n.to_string(), b.clone())).collect();
    rustgis_data::zip::write(&entries).unwrap()
}

#[test]
fn a_zip_with_only_geotiffs_names_them() {
    let bytes = zip(&[("a/x.tif", tiff(1.0)), ("a/y.tif", tiff(2.0)), ("legend.txt", b"a legend".to_vec())]);
    let e = read_zip_layers("t.zip", &bytes, &CsvOptions::default()).map(|_| ()).unwrap_err().to_string();
    assert!(e.contains("2 GeoTIFF members not added (a/x.tif, a/y.tif)"), "{e}");
    assert!(e.contains(r#"name one with "layer", such as a/x.tif"#), "{e}");
}

#[test]
fn a_geotiff_left_out_beside_layers_is_a_loss_and_a_zip_without_one_says_nothing() {
    let csv = b"id,x,y\n1,1,2\n".to_vec();
    let with = zip(&[("p.csv", csv.clone()), ("d/m.tif", tiff(1.0))]);
    let layers = read_zip_layers("t.zip", &with, &CsvOptions { x: Some("x".into()), y: Some("y".into()), ..Default::default() }).unwrap();
    let note = layers[0].report.messages.iter().find(|n| n.loss == Some(LossCode::DroppedFeature)).unwrap();
    assert!(note.text.contains("1 GeoTIFF member not added (d/m.tif)"), "{}", note.text);
    let clean = zip(&[("p.csv", csv)]);
    let layers = read_zip_layers("t.zip", &clean, &CsvOptions { x: Some("x".into()), y: Some("y".into()), ..Default::default() }).unwrap();
    assert!(layers[0].report.messages.iter().all(|n| !n.text.contains("GeoTIFF")));
}

use rustgis_data::io::read_zip_geotiff;

/// Noise does not deflate, so `zip::write` keeps that member stored; a constant one is deflated.
fn noisy() -> Vec<u8> {
    let mut x = 12345u32;
    let cells: Vec<f32> = (0..64 * 64)
        .map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 8) as f32
        })
        .collect();
    let transform = GeoTransform { origin_x: 0.0, origin_y: 1.0, pixel_width: 0.01, pixel_height: -0.01 };
    let r = Raster::new("n", 64, 64, vec![cells], transform, Crs::LonLat, None, ColorHint::Gray, "Float32").unwrap();
    geotiff::write(&r, 0).unwrap()
}

#[test]
fn a_stored_and_a_deflated_member_read_like_the_unzipped_file() {
    let (flat, rough) = (tiff(7.0), noisy());
    let bytes = zip(&[("d/flat.tif", flat.clone()), ("d/rough.tif", rough.clone())]);
    for (want, file) in [("d/flat.tif", flat), ("d/rough.tif", rough)] {
        let m = read_zip_geotiff("t.zip", &bytes, want).unwrap();
        let direct = geotiff::read(std::io::Cursor::new(&file), "x").unwrap();
        assert_eq!((m.raster.width, m.raster.height, m.raster.transform), (direct.width, direct.height, direct.transform));
        assert_eq!(m.raster.bands[0].data, direct.bands[0].data);
        assert_eq!(m.raster.source.as_deref(), Some(format!("t.zip/{want}").as_str()));
        assert_eq!(m.bytes.as_slice(), file.as_slice());
    }
}

#[test]
fn an_aux_xml_in_the_zip_is_applied_as_a_sidecar_is() {
    let pam =
        br#"<PAMDataset><PAMRasterBand band="1"><Description>Mean</Description><NoDataValue>7</NoDataValue></PAMRasterBand></PAMDataset>"#;
    let bytes = zip(&[("d/m.tif", tiff(7.0)), ("d/m.tif.aux.xml", pam.to_vec())]);
    let m = read_zip_geotiff("t.zip", &bytes, "d/m.tif").unwrap();
    assert_eq!(m.raster.nodata, Some(7.0));
    assert_eq!(m.raster.bands[0].name, "Mean");
    // A project keeps the file, not the sidecar: what it said is in the file kept.
    let kept = geotiff::read(std::io::Cursor::new(m.bytes.as_slice()), "m").unwrap();
    assert_eq!((kept.nodata, kept.bands[0].name.as_str()), (Some(7.0), "Mean"));
    // No sidecar, nothing said.
    let plain = read_zip_geotiff("t.zip", &zip(&[("d/m.tif", tiff(7.0))]), "d/m.tif").unwrap();
    assert_eq!(plain.raster.nodata, None);
    assert!(plain.raster.lost.is_empty());
}

#[test]
fn an_ovr_and_a_world_file_in_the_zip_are_named_not_read() {
    let bytes = zip(&[("d/m.tif", tiff(1.0)), ("d/m.tif.ovr", vec![1, 2, 3]), ("d/m.tfw", b"1\n0\n0\n-1\n0\n0\n".to_vec())]);
    let m = read_zip_geotiff("t.zip", &bytes, "d/m.tif").unwrap();
    let note = m.raster.lost.iter().find(|n| n.loss == Some(LossCode::DroppedFeature)).unwrap();
    assert!(note.text.contains("d/m.tif.ovr") && note.text.contains("d/m.tfw") && note.text.contains("not read"), "{}", note.text);
}

#[test]
fn a_member_is_found_by_its_file_name_only_when_that_is_unique() {
    let bytes = zip(&[("a/m.tif", tiff(1.0)), ("b/m.tif", tiff(2.0)), ("b/n.tif", tiff(3.0)), ("__MACOSX/b/._n.tif", vec![0])]);
    assert_eq!(read_zip_geotiff("t.zip", &bytes, "N.tif").unwrap().raster.bands[0].data[0], 3.0);
    let e = read_zip_geotiff("t.zip", &bytes, "m.tif").map(|_| ()).unwrap_err().to_string();
    assert!(e.contains("'m.tif' is in 2 places in the archive; give its path: a/m.tif, b/m.tif"), "{e}");
    let e = read_zip_geotiff("t.zip", &bytes, "z.tif").map(|_| ()).unwrap_err().to_string();
    assert!(e.contains("no GeoTIFF member 'z.tif' (GeoTIFF members: a/m.tif, b/m.tif, b/n.tif)"), "{e}");
}

#[test]
fn damaged_and_hostile_archives_are_errors_not_panics() {
    let bytes = zip(&[("d/m.tif", tiff(1.0))]);
    for n in 0..bytes.len() {
        let _ = read_zip_geotiff("t.zip", &bytes[..n], "d/m.tif");
    }
    assert!(read_zip_geotiff("t.zip", b"not a zip", "m.tif").is_err());
    assert!(read_zip_geotiff("t.zip", &bytes, "").is_err());
    // A member that isn't a GeoTIFF is refused by the reader, naming nothing else.
    let junk = zip(&[("d/m.tif", vec![0; 64])]);
    assert!(read_zip_geotiff("t.zip", &junk, "d/m.tif").is_err());
    // A central directory that says the member is larger than the budget allows is refused
    // before anything is inflated: the uncompressed size field sits at offset 24 of its record.
    let mut lying = bytes.clone();
    let at = lying.windows(4).position(|w| w == [0x50, 0x4B, 0x01, 0x02]).unwrap();
    lying[at + 24..at + 28].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
    let e = read_zip_geotiff("t.zip", &lying, "d/m.tif").map(|_| ()).unwrap_err().to_string();
    assert!(e.contains("too large"), "{e}");
}

#[test]
fn member_names_in_notices_are_bounded_and_clean() {
    let long = format!("{}.tif", "n".repeat(300));
    let control = "a\u{1b}[31mb\nc.tif";
    let bytes = zip(&[(long.as_str(), tiff(1.0)), (control, tiff(2.0))]);
    let e = read_zip_layers("t.zip", &bytes, &CsvOptions::default()).map(|_| ()).unwrap_err().to_string();
    assert!(!e.chars().any(char::is_control), "{e:?}");
    assert!(e.contains(&format!("{}…", "n".repeat(80))) && !e.contains(&"n".repeat(81)), "{e}");
    assert!(e.contains("a[31mbc.tif"), "{e}");
    // The name asked for is bounded too, and more than 20 members are counted.
    let e = read_zip_geotiff("t.zip", &bytes, &format!("{}.tif", "q".repeat(300))).map(|_| ()).unwrap_err().to_string();
    assert!(e.contains(&format!("'{}…'", "q".repeat(80))), "{e}");
    let many: Vec<(String, Vec<u8>)> = (0..25).map(|i| (format!("m{i:02}.tif"), vec![0])).collect();
    let many = rustgis_data::zip::write(&many).unwrap();
    let e = read_zip_layers("t.zip", &many, &CsvOptions::default()).map(|_| ()).unwrap_err().to_string();
    assert!(e.contains("25 GeoTIFF members not added (m00.tif") && e.contains("m19.tif, and 5 more)"), "{e}");
}

#[test]
fn a_member_named_like_a_path_out_of_the_folder_is_never_used_as_a_path() {
    let bytes = zip(&[("../x.tif", tiff(4.0)), ("a\\b.tif", tiff(5.0))]);
    let m = read_zip_geotiff("t.zip", &bytes, "../x.tif").unwrap();
    assert_eq!((m.raster.bands[0].data[0], m.file_name.as_str()), (4.0, "x.tif"));
    assert_eq!(m.raster.source.as_deref(), Some("t.zip/../x.tif"));
    let m = read_zip_geotiff("t.zip", &bytes, "a\\b.tif").unwrap();
    assert_eq!(m.raster.bands[0].data[0], 5.0);
    // Nothing was written beside the test or above it.
    assert!(!std::path::Path::new("../x.tif").exists() && !std::path::Path::new("x.tif").exists());
}

#[test]
fn a_member_that_inflates_past_what_its_directory_says_is_refused() {
    // 8 MiB of zeros deflate to a few KiB; the central directory says the member holds 1,000.
    let mut bytes = zip(&[("d/m.tif", vec![0; 8 << 20])]);
    let at = bytes.windows(4).position(|w| w == [0x50, 0x4B, 0x01, 0x02]).unwrap();
    assert!(bytes.len() < 1 << 20);
    bytes[at + 24..at + 28].copy_from_slice(&1000u32.to_le_bytes());
    let e = read_zip_geotiff("t.zip", &bytes, "d/m.tif").map(|_| ()).unwrap_err().to_string();
    assert!(e.contains("is damaged"), "{e}");
}

const NODATA: &[u8] = br#"<PAMDataset><PAMRasterBand band="1"><NoDataValue>-1</NoDataValue></PAMRasterBand></PAMDataset>"#;

/// A 2 × 2 TIFF of `C` samples, placed at (10, 50) in 0.5° cells, with the GeoTIFF `keys` given.
fn placed<C: tiff::encoder::colortype::ColorType>(data: &[C::Inner], keys: &[u16]) -> Vec<u8>
where
    [C::Inner]: tiff::encoder::TiffValue,
{
    use tiff::encoder::TiffEncoder;
    use tiff::tags::Tag;
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut enc = TiffEncoder::new(&mut out).unwrap();
        let mut img = enc.new_image::<C>(2, 2).unwrap();
        let e = img.encoder();
        e.write_tag(Tag::ModelPixelScaleTag, &[0.5f64, 0.5, 0.0][..]).unwrap();
        e.write_tag(Tag::ModelTiepointTag, &[0.0f64, 0.0, 0.0, 10.0, 50.0, 0.0][..]).unwrap();
        e.write_tag(Tag::GeoKeyDirectoryTag, keys).unwrap();
        img.write_data(data).unwrap();
    }
    out.into_inner()
}

/// What a project keeps of a member (the file) read again: the pieces it must give as the layer added.
fn kept(m: &rustgis_data::io::ZipGeoTiff) -> Raster {
    geotiff::read(std::io::Cursor::new(m.bytes.as_slice()), "m").unwrap()
}

const WGS84: [u16; 12] = [1, 1, 0, 2, 1024, 0, 1, 2, 2048, 0, 1, 4326];

fn session_only(m: &rustgis_data::io::ZipGeoTiff) -> bool {
    m.raster.lost.iter().any(|n| n.text.contains("settings apply to this session only"))
}

#[test]
fn a_member_that_would_change_type_when_written_again_is_kept_as_it_is() {
    use tiff::encoder::colortype::GrayI16;
    // Read as Int16; written again it would be Float32.
    let zipped = zip(&[("m.tif", placed::<GrayI16>(&[1, 2, 3, 4], &WGS84)), ("m.tif.aux.xml", NODATA.to_vec())]);
    let m = read_zip_geotiff("t.zip", &zipped, "m.tif").unwrap();
    assert_eq!((m.raster.data_type.as_str(), m.raster.nodata), ("Int16", Some(-1.0)));
    assert_eq!(kept(&m).data_type, "Int16");
    assert!(session_only(&m), "{:?}", m.raster.lost);
}

#[test]
fn a_member_whose_system_is_assumed_stays_assumed_in_the_file_kept() {
    use tiff::encoder::colortype::Gray32Float;
    // The file names no system: WGS 84 is assumed, and said; written again it would declare it.
    let unnamed = [1u16, 1, 0, 1, 1025, 0, 1, 1];
    let zipped = zip(&[("m.tif", placed::<Gray32Float>(&[1.0, 2.0, 3.0, 4.0], &unnamed)), ("m.tif.aux.xml", NODATA.to_vec())]);
    let m = read_zip_geotiff("t.zip", &zipped, "m.tif").unwrap();
    assert!(m.raster.crs_assumed);
    assert!(kept(&m).crs_assumed);
    assert!(session_only(&m), "{:?}", m.raster.lost);
}

#[test]
fn a_float_member_that_names_its_system_is_written_again_with_the_sidecar_and_says_nothing() {
    use tiff::encoder::colortype::Gray32Float;
    let zipped = zip(&[("m.tif", placed::<Gray32Float>(&[1.0, 2.0, 3.0, 4.0], &WGS84)), ("m.tif.aux.xml", NODATA.to_vec())]);
    let m = read_zip_geotiff("t.zip", &zipped, "m.tif").unwrap();
    assert_eq!((kept(&m).nodata, kept(&m).crs_assumed), (Some(-1.0), false));
    assert!(!session_only(&m), "{:?}", m.raster.lost);
}
