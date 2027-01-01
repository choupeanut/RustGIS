//! Compare Layers (#6395) through the public tool dispatch: what was added, removed or changed
//! between two versions of a layer or table, paired by key.
use rustgis_analysis::{Inputs, Output, ToolResult};
use rustgis_data::loss::LossCode;
use rustgis_data::{Coord, Dataset, Field, FieldType, Geometry, GeometryType, Value};
use serde_json::{Value as Json, json};

struct Versions {
    new: Dataset,
    old: Dataset,
}
impl Inputs for Versions {
    fn dataset(&self, name: &str) -> Option<&Dataset> {
        match name {
            "new" => Some(&self.new),
            "old" => Some(&self.old),
            _ => None,
        }
    }
    fn selection(&self, _: &str) -> &[usize] {
        &[]
    }
}

fn pts(r: &[(f64, f64)]) -> Vec<Coord> {
    r.iter().map(|&(x, y)| Coord::new(x, y)).collect()
}
fn polygon(parts: &[&[(f64, f64)]]) -> Geometry {
    Geometry::Polygon(parts.iter().map(|ring| vec![pts(ring)]).collect())
}
fn point(x: f64, y: f64) -> Geometry {
    Geometry::Point(Coord::new(x, y))
}
fn text(t: &str) -> Value {
    Value::Text(t.into())
}

/// A layer of `id` (Integer) and `name` (Text); a table when `ty` is `None`.
fn layer(name: &str, ty: GeometryType, rows: Vec<(Value, &str, Option<Geometry>)>) -> Dataset {
    let fields = vec![Field::new("id", FieldType::Integer), Field::new("name", FieldType::Text)];
    let mut ds = Dataset::new(name, ty, fields);
    for (id, value, g) in rows {
        ds.push_next(g, vec![id, text(value)]);
    }
    ds
}

fn run(v: &Versions, extra: Json) -> Result<ToolResult, String> {
    let mut p = json!({"input": "new", "base": "old", "key": "id"});
    if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
        p.extend(extra.clone());
    }
    rustgis_analysis::run("compareLayers", v, &p)
}
fn output(r: &ToolResult) -> &Dataset {
    match &r.output {
        Output::Layer(ds) | Output::Table(ds) => ds,
        o => panic!("{o:?}"),
    }
}
/// `(id, change, changed_fields)` of every output record.
fn changes(r: &ToolResult) -> Vec<(String, String, String)> {
    let ds = output(r);
    let at = |name: &str| ds.field_index(name).unwrap_or_else(|| panic!("no field {name}"));
    (0..ds.features.len())
        .map(|row| {
            let show = |name: &str| ds.value(row, at(name)).to_string();
            (show("id"), show("change"), show("changed_fields"))
        })
        .collect()
}
fn row(id: &str, change: &str, fields: &str) -> (String, String, String) {
    (id.into(), change.into(), fields.into())
}
fn said(r: &ToolResult) -> String {
    r.messages.iter().cloned().chain(r.losses.iter().map(|l| l.text.clone())).collect::<Vec<_>>().join("\n")
}

#[test]
fn each_record_is_added_removed_changed_or_unchanged() {
    let points = |name, rows: &[(i64, &str, f64)]| {
        layer(name, GeometryType::Point, rows.iter().map(|&(id, v, x)| (Value::Int(id), v, Some(point(x, 0.0)))).collect())
    };
    let v = Versions {
        old: points("old", &[(1, "gone", 1.0), (2, "a", 2.0), (3, "b", 3.0), (4, "c", 4.0)]),
        new: points("new", &[(2, "a2", 2.0), (3, "b", 3.5), (4, "c", 4.0), (5, "d", 5.0)]),
    };
    let r = run(&v, json!({"keepUnchanged": "Yes"})).unwrap();
    assert_eq!(
        changes(&r),
        [
            row("2", "changed", "name"),
            row("3", "changed", "geometry"),
            row("4", "unchanged", ""),
            row("5", "added", ""),
            row("1", "removed", ""),
        ]
    );
    // The removed record keeps the old values and geometry.
    let ds = output(&r);
    assert_eq!(ds.value(4, 1).to_string(), "gone");
    assert_eq!(ds.features.row(4).and_then(|f| f.geometry().map(|g| g.into_owned())), Some(point(1.0, 0.0)));
    assert!(said(&r).contains("1 added, 1 removed, 2 changed, 1 unchanged"), "{}", said(&r));
    assert!(r.losses.is_empty(), "{:?}", r.losses);
    assert_eq!(r.messages.len(), 1, "{:?}", r.messages);
    assert_eq!(changes(&run(&v, json!({})).unwrap()).len(), 4, "unchanged records are left out by default");
}

#[test]
fn a_ring_started_elsewhere_and_parts_reordered_are_unchanged() {
    let a: &[(f64, f64)] = &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.0, 0.0)];
    let turned: &[(f64, f64)] = &[(1.0, 1.0), (1.0, 0.0), (0.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
    let b: &[(f64, f64)] = &[(5.0, 5.0), (6.0, 5.0), (6.0, 6.0), (5.0, 5.0)];
    let v = Versions {
        old: layer("old", GeometryType::Polygon, vec![(Value::Int(1), "x", Some(polygon(&[a, b])))]),
        new: layer("new", GeometryType::Polygon, vec![(Value::Int(1), "x", Some(polygon(&[b, turned])))]),
    };
    for tolerance in [0.0, 1.0] {
        assert_eq!(changes(&run(&v, json!({"tolerance": tolerance})).unwrap()), []);
    }
}

#[test]
fn a_vertex_moved_half_a_metre_is_within_a_tolerance_of_one() {
    // 0.5 m of latitude is about 4.52e-6 degrees.
    let old: &[(f64, f64)] = &[(0.0, 0.0), (0.001, 0.0), (0.001, 0.001), (0.0, 0.0)];
    let moved: &[(f64, f64)] = &[(0.0, 0.0), (0.001, 0.0), (0.001, 0.001_004_52), (0.0, 0.0)];
    let v = Versions {
        old: layer("old", GeometryType::Polygon, vec![(Value::Int(1), "x", Some(polygon(&[old])))]),
        new: layer("new", GeometryType::Polygon, vec![(Value::Int(1), "x", Some(polygon(&[moved])))]),
    };
    assert_eq!(changes(&run(&v, json!({})).unwrap()), [row("1", "changed", "geometry")]);
    assert_eq!(changes(&run(&v, json!({"tolerance": 1})).unwrap()), []);
    for bad in [json!(-1), json!("1e400"), json!("near")] {
        assert!(run(&v, json!({"tolerance": bad})).is_err(), "{bad}");
    }
}

#[test]
fn repeated_keys_are_refused_and_null_keys_counted() {
    let table = |name, ids: &[Value]| layer(name, GeometryType::None, ids.iter().map(|id| (id.clone(), "x", None)).collect());
    let repeated = Versions { old: table("old", &[Value::Int(7), Value::Int(7), Value::Int(8)]), new: table("new", &[Value::Int(7)]) };
    let err = run(&repeated, json!({})).unwrap_err();
    assert!(err.contains("'old'") && err.contains("1 key on more than one record") && err.contains('7'), "{err}");

    let nulls =
        Versions { old: table("old", &[Value::Null, Value::Int(1)]), new: table("new", &[Value::Int(1), Value::Null, Value::Null]) };
    let r = run(&nulls, json!({})).unwrap();
    assert!(matches!(r.output, Output::Table(_)), "two tables give a table");
    assert_eq!(changes(&r), [], "a table against itself has no changes");
    let text = said(&r);
    assert!(text.contains("2 records of 'new' have a null key"), "{text}");
    assert!(text.contains("1 record of 'old' has a null key"), "{text}");
}

#[test]
fn a_changed_type_and_a_field_of_one_version_only_are_said() {
    let old = {
        let fields = vec![Field::new("id", FieldType::Integer), Field::new("code", FieldType::Text), Field::new("note", FieldType::Text)];
        let mut ds = Dataset::new("old", GeometryType::None, fields);
        ds.push_next(None, vec![Value::Int(1), text("5"), text("n")]);
        ds.push_next(None, vec![Value::Int(2), text("A"), text("kept")]);
        ds
    };
    let new = {
        let fields = vec![Field::new("ID", FieldType::Integer), Field::new("code", FieldType::Integer)];
        let mut ds = Dataset::new("new", GeometryType::None, fields);
        ds.push_next(None, vec![Value::Int(1), Value::Int(5)]);
        ds
    };
    let r = run(&Versions { old, new }, json!({})).unwrap();
    let ds = output(&r);
    // 5 and "5" differ, and the removed record's "A" widens the column to hold it.
    assert_eq!(ds.fields.get(1).map(|f| f.ty), Some(FieldType::Text));
    assert_eq!((ds.value(0, 1).to_string(), ds.value(1, 1).to_string()), ("5".into(), "A".into()));
    let said = said(&r);
    assert!(said.contains("Field 'code' changed type from Text to Long"), "{said}");
    assert!(said.contains("'code' was made Text"), "{said}");
    assert!(r.losses.iter().any(|l| l.code == LossCode::DroppedColumn && l.text.contains("'note'")), "{:?}", r.losses);
}
