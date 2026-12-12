//! A GrADS descriptor (`.ctl`) added by its address, with the data file it names beside it (#3888).
use super::*;

/// INPE's Hidroestimador descriptor on a 4 × 3 grid, its data file stored north first.
const RAIN: &str = "DSET ^S1.bin\nOPTIONS yrev\nUNDEF 0\nXDEF 4 LINEAR 278.00 0.5\nYDEF 3 LINEAR -44.95 0.25\n\
    ZDEF 01 LEVELS 1\nTDEF 31 LINEAR 23:59Z06Dec2026 1dy\nVARS 1\nrr 0 -1,40,2,1 Instantaneous rainfall(x10)\nENDVARS\n";

fn cells() -> Vec<u8> {
    let cells: [u16; 12] = [0, 603, 0, 1, 2, 0, 0, 9, 0, 0, 7, 0];
    cells.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn said(s: &Session, mark: u64, text: &str) -> usize {
    s.notices_since(mark).iter().filter(|n| n.text.contains(text)).count()
}

/// The descriptor, then its data file beside it (the query kept), read as by path; the grid is
/// kept in the project as a GeoTIFF, which reopens without the server.
#[test]
fn a_grads_descriptor_is_added_by_address_and_reopens() {
    let (base, asked) = serve_files(vec![("/r/S1.ctl?token=1".into(), RAIN.as_bytes().to_vec()), ("/r/S1.bin?token=1".into(), cells())]);
    let mut s = Session::new(Project::default());
    let mark = s.notice_mark();
    let result = s.run("layer.addUrl", &json!({"url": format!("{base}/r/S1.ctl?token=1"), "layer": "rr"})).unwrap();
    let layer = s.map().layer(result["layer"].as_u64().unwrap() as u32).unwrap();
    let r = layer.raster.as_ref().unwrap().data.as_ref().unwrap();
    assert_eq!((r.width, r.height, r.value(0, 1, 0)), (4, 3, Some(603.0)));
    let e = r.extent();
    assert!((e.min_x - -82.25).abs() < 1e-9 && (e.max_x - -80.25).abs() < 1e-9, "{e:?}");
    assert_eq!(*asked.lock().unwrap(), ["/r/S1.ctl?token=1", "/r/S1.bin?token=1"]);
    let notices = s.notices_since(mark);
    assert_eq!(said(&s, mark, "7 of its 12 cells are UNDEF (0), read as no data"), 1, "{notices:?}");
    assert_eq!(said(&s, mark, "TDEF gives 31 times, but the data file holds 1 time"), 1, "{notices:?}");
    assert_eq!(said(&s, mark, "read as WGS 84 longitude/latitude"), 1, "{notices:?}");
    assert_eq!(
        said(
            &s,
            mark,
            "the grid read is kept in the project as a GeoTIFF; the .ctl and its data file aren't kept, so they aren't fetched again"
        ),
        1,
        "{notices:?}"
    );
    assert!(!notices.iter().any(|n| n.text.contains("token=1")), "{notices:?}");

    // Saved and opened again, it is read from the project's copy: nothing more is asked of the server.
    let saved = serde_json::to_string(&s.project).unwrap();
    let mut t = Session::new(Project::default());
    t.run("project.openText", &json!({"text": saved})).unwrap();
    let again = t.map().layer_by_name("S1").and_then(|l| l.raster.as_ref()).and_then(|r| r.data.as_ref()).unwrap();
    assert_eq!((again.value(0, 2, 2), again.nodata), (Some(7.0), Some(0.0)));
    assert_eq!(asked.lock().unwrap().len(), 2);
}

/// An address that can't be read is refused with the reason and the address of what failed, asking
/// for no more than it needs, and a grid too large is refused before its data file is asked for.
#[test]
fn a_grads_address_that_cannot_be_read_is_refused_saying_why() {
    let huge = RAIN
        .replace("XDEF 4 LINEAR 278.00 0.5", "XDEF 1048576 LINEAR 0 0.0001")
        .replace("YDEF 3 LINEAR -44.95 0.25", "YDEF 1048576 LINEAR -50 0.00001");
    let (base, asked) = serve_files(vec![
        ("/h/S1.ctl?token=1".into(), b"<html>no such file</html>".to_vec()),
        ("/n/S1.ctl?token=1".into(), RAIN.as_bytes().to_vec()),
        ("/big/S1.ctl?token=1".into(), huge.into_bytes()),
        ("/big/S1.bin?token=1".into(), cells()),
        ("/odd/S1.ctl?token=1".into(), RAIN.replace("^S1.bin", "^S1?x=1.bin").into_bytes()),
        ("/short/S1.ctl?token=1".into(), RAIN.as_bytes().to_vec()),
        ("/short/S1.bin?token=1".into(), vec![1, 2, 3]),
    ]);
    let mut s = Session::new(Project::default());
    let mut refused = |path: &str| s.run("layer.addUrl", &json!({"url": format!("{base}{path}?token=1")})).unwrap_err().to_string();
    let e = refused("/h/S1.ctl");
    assert!(e.contains("a web page answered, not a .ctl"), "{e}");
    // The data file isn't there: its own address is named, and the descriptor's key is not.
    let e = refused("/n/S1.ctl");
    assert!(e.contains("its data file S1.bin couldn't be fetched") && e.contains("/n/S1.bin") && e.contains("404"), "{e}");
    assert!(!e.contains("token=1"), "{e}");
    let e = refused("/big/S1.ctl");
    assert!(e.contains("the grid is 1048576 × 1048576 cells, more than the"), "{e}");
    let e = refused("/odd/S1.ctl");
    assert!(e.contains("its data file name S1?x=1.bin can't be fetched by address"), "{e}");
    let e = refused("/short/S1.ctl");
    assert!(e.contains("its data file is 3 bytes, fewer than the"), "{e}");
    assert_eq!(
        *asked.lock().unwrap(),
        [
            "/h/S1.ctl?token=1",
            "/n/S1.ctl?token=1",
            "/n/S1.bin?token=1",
            "/big/S1.ctl?token=1",
            "/odd/S1.ctl?token=1",
            "/short/S1.ctl?token=1",
            "/short/S1.bin?token=1"
        ]
    );
    assert!(s.map().layers.is_empty());
}

/// A grid with nothing to say but its place says only that: the assumed system and where it is kept.
#[test]
fn a_clean_grads_address_says_only_what_it_assumed_and_keeps() {
    let ctl = "DSET ^F.bin\nOPTIONS big_endian\nUNDEF -9999\nXDEF 2 LINEAR 10 1\nYDEF 2 LINEAR 40 1\nZDEF 1 LINEAR 1 1\nTDEF 1 LINEAR 00Z01Jan2026 1dy\n\
        VARS 1\nt 0 99 temperature\nENDVARS\n";
    let data: Vec<u8> = [1.0f32, 2.0, 3.0, 4.0].iter().flat_map(|v| v.to_be_bytes()).collect();
    let (base, _) = serve_files(vec![("/f/F.ctl".into(), ctl.as_bytes().to_vec()), ("/f/F.bin".into(), data)]);
    let mut s = Session::new(Project::default());
    let mark = s.notice_mark();
    let r = s.run("layer.addUrl", &json!({"url": format!("{base}/f/F.ctl")})).unwrap();
    let layer = s.map().layer(r["layer"].as_u64().unwrap() as u32).unwrap();
    let grid = layer.raster.as_ref().unwrap().data.as_ref().unwrap();
    // The file stores south first: the raster's first row is the northern one.
    assert_eq!((grid.value(0, 0, 0), grid.value(0, 1, 1)), (Some(3.0), Some(2.0)));
    let notices = s.notices_since(mark);
    for text in ["UNDEF", "TDEF", "only t's first level", "is ignored"] {
        assert_eq!(said(&s, mark, text), 0, "{text}: {notices:?}");
    }
    assert_eq!(said(&s, mark, "read as WGS 84 longitude/latitude"), 1, "{notices:?}");
    assert_eq!(said(&s, mark, "kept in the project as a GeoTIFF"), 1, "{notices:?}");
}

/// The app's download brings the two files as one, which adds as the download lands (and a
/// descriptor's own bytes alone are still refused).
#[test]
fn the_apps_download_of_a_grads_address_is_added_from_its_bytes() {
    use base64::Engine;
    let (base, _) = serve_files(vec![("/r/S1.ctl".into(), RAIN.as_bytes().to_vec()), ("/r/S1.bin".into(), cells())]);
    let fetch = |url: String, max: usize| {
        let (tx, rx) = std::sync::mpsc::channel();
        crate::cmd::layer::download_data(&url, max, Box::new(move |r| drop(tx.send(r))));
        rx.recv_timeout(std::time::Duration::from_secs(30)).expect("the download landed")
    };
    let pack = fetch(format!("{base}/r/S1.ctl"), 1 << 20).unwrap();
    assert!(rustgis_data::raster::grads::is_pack(&pack));
    // Within the budget the two share: the descriptor and its data file are 24 bytes and RAIN's length.
    let tight = fetch(format!("{base}/r/S1.ctl"), RAIN.len() + 20).unwrap_err();
    assert!(
        tight.contains("its data file S1.bin couldn't be fetched") && tight.contains("what the .ctl left of the download limit"),
        "{tight}"
    );
    let gone = fetch(format!("{base}/x/S1.ctl"), 1 << 20).unwrap_err();
    assert!(gone.contains("/x/S1.ctl") && gone.contains("404"), "{gone}");

    let mut s = Session::new(Project::default());
    let data = base64::engine::general_purpose::STANDARD.encode(&pack);
    let r = s.run("layer.addDataBytes", &json!({"fileName": "S1.ctl", "data": data})).unwrap();
    let grid = s.map().layer(r["layer"].as_u64().unwrap() as u32).unwrap().raster.as_ref().unwrap().data.as_ref().unwrap().clone();
    assert_eq!((grid.width, grid.height, grid.value(0, 1, 0)), (4, 3, Some(603.0)));
}
