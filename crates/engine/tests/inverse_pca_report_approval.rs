//! Inverse PCA's `pca_report` is text that may name the report table it reads, so an approval
//! binds that table as it binds a layer (#5394). Its own process: the tool list given here is
//! process-wide.
#![cfg(feature = "geolibre")]
#![allow(clippy::unwrap_used, clippy::panic, reason = "a test")]

use std::sync::Arc;

use rustgis_data::{Dataset, GeometryType};
use rustgis_engine::Session;
use rustgis_engine::policy::{Call, Effects, Outcome, Revocation, Scope};
use rustgis_engine::project::Project;
use serde_json::json;

struct Live;
impl Revocation for Live {
    fn allows(&self, _: Effects) -> bool {
        true
    }
}

fn table(name: &str) -> Dataset {
    Dataset::new(name, GeometryType::None, Vec::new())
}

#[test]
fn an_approved_inverse_pca_is_refused_when_its_report_table_is_another_one() {
    let manifests = json!([{"id": "inverse_pca", "display_name": "Inverse PCA", "category": "Raster", "params": [
        {"name": "inputs", "io_role": "input", "data_kind": "raster", "required": true, "schema": {"cardinality": "multiple"}},
        {"name": "pca_report", "io_role": "input", "data_kind": "json", "required": true,
         "schema": {"kind": "input", "mode": "existing", "dataset": {"kind": "json"}, "cardinality": "single"}},
        {"name": "output", "io_role": "output", "data_kind": "raster", "schema": {"kind": "output"}},
    ]}]);
    let mut s = Session::new(Project::default());
    rustgis_geolibre::set_manifests(&manifests.to_string()).unwrap();
    let call = Call::command("gp.run", json!({"tool": "geolibre:inverse_pca", "params": {"inputs": "a;b", "pca_report": "PC report"}}));
    // Whether the table was there when asked, or the name only turns up afterwards. Renaming
    // makes no new table, so only the name's binding tells the two apart.
    for there in [true, false] {
        s.project.tables.clear();
        let first = s.project.add_table(table(if there { "PC report" } else { "first" }));
        let second = s.project.add_table(table("second"));
        let scope = Scope::assistant(5394, Arc::new(Live));
        let permit = match s.review(&scope, &call) {
            Outcome::NeedsApproval(p) => p.allow(),
            Outcome::Allowed => panic!("a GeoLibre tool asks"),
            Outcome::Refused(e) => panic!("{e}"),
        };
        for t in &mut s.project.tables {
            t.dataset.name = match t.id {
                id if id == second => "PC report".into(),
                id if id == first => "first".into(),
                _ => continue,
            };
        }
        let refused = s.run_permitted(scope, permit, &call).unwrap_err().to_string();
        assert!(refused.contains("changed since you approved it"), "{there}: {refused}");
    }
}
