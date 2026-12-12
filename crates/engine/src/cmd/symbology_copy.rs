//! Layers › Copy Symbology and Paste Symbology (#4060): how one layer is drawn, onto one layer or
//! several.
//!
//! A feature layer's symbology is its renderer, labels, transparency, blend, drop shadow and glow,
//! its stacked strokes and fills (No Fill as the layer has it), symbol levels, marker rotation,
//! chart, symbol-by expressions, size field and reference scale; a raster's is its style, its
//! transparency and blend. Everything else stays on the layer it is pasted on: name, visibility,
//! scale range, definition query, display filters, mask, time, aggregation, extrusion and data.
//! The clipboard holds the symbology only (never rows or pixels) and is the session's, as the
//! layer clipboard is: it isn't saved with the project.

use rustgis_data::GeometryType;
use rustgis_data::raster::ColorHint;
use rustgis_map::effects::{Blend, DropShadow, OuterGlow};
use rustgis_map::fills::FillLayer;
use rustgis_map::symbol_by::{SizeBy, SymbolBy};
use rustgis_map::symbology::{Labeling, LineStroke, MarkerRotation};
use rustgis_map::{DiagramSettings, HiddenFills, Layer, NoFill, RasterRenderer, RasterStyle, Renderer, Stretch};
use serde_json::{Value, json};

use super::need_layer;
use crate::{CmdResult, CommandSpec as C, Session};

/// One layer's symbology, as it was when copied.
#[derive(Clone, Debug)]
pub struct SymbologyClip {
    /// The layer it was copied from, by the name it had then (for notices).
    pub source: String,
    /// That layer's identity, which a rename doesn't change ([`Layer::instance_id`]).
    source_id: u64,
    look: Look,
}

#[derive(Clone, Debug)]
enum Look {
    Features(Box<FeatureLook>),
    Raster(Box<RasterLook>),
}

/// A feature layer's symbology: the fields of [`Layer`] that say how it is drawn.
#[derive(Clone, Debug)]
struct FeatureLook {
    geometry: GeometryType,
    /// The renderer's field held numbers on the layer copied from (Graduated Colors and
    /// Proportional Symbols class by them).
    numeric: bool,
    /// The fields and expressions the shown labels read that held on the layer copied from.
    label_fields: Vec<String>,
    label_expressions: Vec<String>,
    renderer: Renderer,
    labels: Labeling,
    transparency: f32,
    blend: Blend,
    shadow: Option<DropShadow>,
    glow: Option<OuterGlow>,
    line_strokes: Vec<LineStroke>,
    fill_layers: Vec<FillLayer>,
    no_fill: Option<NoFill>,
    hidden_fills: Option<HiddenFills>,
    stroke_levels: bool,
    fill_outline_level: Option<u8>,
    marker_rotation: Option<MarkerRotation>,
    diagram: Option<DiagramSettings>,
    symbol_by: SymbolBy,
    size_by: Option<SizeBy>,
    reference_scale: Option<f64>,
}

/// A raster's symbology.
#[derive(Clone, Debug)]
struct RasterLook {
    style: RasterStyle,
    transparency: f32,
    blend: Blend,
}

impl Look {
    fn of(l: &Layer) -> Look {
        let (label_fields, label_expressions) = label_reads(l);
        match &l.raster {
            Some(r) => Look::Raster(Box::new(RasterLook { style: r.style.clone(), transparency: l.transparency, blend: l.blend })),
            None => Look::Features(Box::new(FeatureLook {
                geometry: l.geometry_type(),
                numeric: numeric_field(l, l.renderer.field()),
                label_fields,
                label_expressions,
                renderer: l.renderer.clone(),
                labels: l.labels.clone(),
                transparency: l.transparency,
                blend: l.blend,
                shadow: l.shadow,
                glow: l.glow,
                line_strokes: l.line_strokes.clone(),
                fill_layers: l.fill_layers.clone(),
                no_fill: l.no_fill,
                hidden_fills: l.hidden_fills.clone(),
                stroke_levels: l.stroke_levels,
                fill_outline_level: l.fill_outline_level,
                marker_rotation: l.marker_rotation.clone(),
                diagram: l.diagram.clone(),
                symbol_by: l.symbol_by.clone(),
                size_by: l.size_by.clone(),
                reference_scale: l.reference_scale,
            })),
        }
    }
}

/// Whether `field` is a numeric field of `l`.
fn numeric_field(l: &Layer, field: Option<&str>) -> bool {
    field.and_then(|f| l.dataset.field_index(f)).and_then(|i| l.dataset.fields.get(i)).is_some_and(|f| f.ty.is_numeric())
}

/// The fields and expressions `l`'s shown labels read, those that hold on its own data: a layer they
/// don't hold on would label from another field, or a class would label nothing.
fn label_reads(l: &Layer) -> (Vec<String>, Vec<String>) {
    let (mut fields, mut expressions) = (Vec::new(), Vec::new());
    if !l.labels.enabled {
        return (fields, expressions);
    }
    let reads = |e: &str| rustgis_data::query::parse_fields(e, &l.dataset).is_ok();
    for c in std::iter::once(&l.labels.default).chain(&l.labels.classes).filter(|c| c.visible) {
        if c.by.text.is_none() && !c.field.is_empty() && l.dataset.field_index(&c.field).is_some() {
            fields.push(c.field.clone());
        }
        let by = &c.by;
        let texts = c.where_.iter().chain([&by.text, &by.size, &by.color, &by.angle].into_iter().flatten());
        expressions.extend(texts.filter(|t| !t.trim().is_empty() && reads(t)).cloned());
    }
    (fields, expressions)
}

pub fn commands() -> Vec<C> {
    vec![
        C::new("layer.copySymbology", "Copy Symbology", "Layers", copy).roles(&[]).effects(crate::policy::Effects::NONE).view().when(need_layer).params(
            r#"{"layer"?: name|id (default: the active layer; one layer, a feature layer or a raster)}"#,
        ),
        C::new("layer.pasteSymbology", "Paste Symbology", "Layers", paste).roles(&[]).effects(crate::policy::Effects::NONE).when(need_copied).params(
            r#"{"layer"?: name|id | [name|id, …] (default: the layer selection; feature layers of the copied layer's geometry, or rasters if a raster was copied: a layer that can't draw it, as one without a field it classes by or with too few bands, is left as it is and named)}"#,
        ),
    ]
}

fn need_copied(s: &Session) -> Option<&'static str> {
    if s.symbology_clipboard.is_some() { None } else { Some("copy a layer's symbology first (Layers › Copy Symbology)") }
}

fn copy(s: &mut Session, p: &Value) -> CmdResult {
    if p.get("layer").is_some_and(Value::is_array) {
        return Err("copy the symbology of one layer at a time".into());
    }
    let id = s.layer_id(p)?;
    let l = s.map().layer(id).ok_or("no such layer")?;
    if l.graphics {
        return Err(format!("{} is a graphics layer: each graphic has its own style, so it has no symbology to copy", l.name));
    }
    let (source, source_id, look) = (l.name.clone(), l.instance_id(), Look::of(l));
    let kind = if matches!(look, Look::Raster(_)) { "raster" } else { "features" };
    s.symbology_clipboard = Some(SymbologyClip { source: source.clone(), source_id, look });
    s.notify(format!("Copied the symbology of {source}"), false);
    Ok(json!({"copied": source, "kind": kind}))
}

/// Why `l` can't be drawn with `clip`'s symbology, if it can't.
fn refusal(l: &Layer, clip: &SymbologyClip) -> Option<String> {
    let source = &clip.source;
    let name = &l.name;
    match &clip.look {
        Look::Features(look) => {
            if l.is_raster() {
                return Some(format!("{name} is a raster; the symbology copied from {source} is for feature layers"));
            }
            if l.graphics {
                return Some(format!(
                    "{name} is a graphics layer: each graphic has its own style, so it can't take the symbology copied from {source}"
                ));
            }
            if l.geometry_type() != look.geometry {
                return Some(format!(
                    "{name} is a {} layer; the symbology copied from {source} is for {} layers",
                    l.geometry_type().label(),
                    look.geometry.label()
                ));
            }
            let diagram = look.diagram.iter().flat_map(|d| d.categories.iter().map(|c| c.field.as_str()));
            let angle = look.marker_rotation.iter().map(|r| r.field.as_str());
            let fields = look.renderer.field().into_iter().chain(look.size_by.iter().map(|z| z.field.as_str())).chain(diagram).chain(angle);
            if let Some(f) = fields.into_iter().find(|f| !f.is_empty() && l.dataset.field_index(f).is_none()) {
                return Some(format!("{name} has no field '{f}', which the symbology copied from {source} draws by"));
            }
            let classes_by_number = matches!(look.renderer, Renderer::Graduated { .. } | Renderer::Proportional { .. });
            if let Some(f) = look.renderer.field().filter(|f| classes_by_number && look.numeric && !numeric_field(l, Some(f))) {
                return Some(format!("{name}'s field '{f}' isn't numeric; the symbology copied from {source} classes by its numbers"));
            }
            if let Some(f) = look.label_fields.iter().find(|f| l.dataset.field_index(f).is_none()) {
                return Some(format!("{name} has no field '{f}', which the labels copied from {source} show"));
            }
            if let Some((e, why)) =
                look.label_expressions.iter().find_map(|e| rustgis_data::query::parse_fields(e, &l.dataset).err().map(|why| (e, why)))
            {
                let e = crate::clip(e, 80);
                return Some(format!("{name} can't read the expression '{e}' that the labels copied from {source} use: {why}"));
            }
            // Expressions read their fields as they are drawn: one the target can't read draws as if
            // it weren't set, so the target is refused, as for a field.
            let by = &look.symbol_by;
            let expressions = look
                .renderer
                .expression()
                .into_iter()
                .chain([&by.size, &by.fill, &by.stroke, &by.stroke_width, &by.angle].into_iter().filter_map(|e| e.as_deref()));
            expressions.filter_map(|e| rustgis_data::query::parse_fields(e, &l.dataset).err().map(|why| (e, why))).next().map(|(e, why)| {
                let e = crate::clip(e, 80);
                format!("{name} can't read the expression '{e}' that the symbology copied from {source} draws by: {why}")
            })
        }
        Look::Raster(look) => {
            let Some(rl) = &l.raster else {
                return Some(format!("{name} is a feature layer; the symbology copied from {source} is for rasters"));
            };
            let Some(data) = &rl.data else { return Some(format!("{name}'s pixels aren't read yet")) };
            let n = data.band_count();
            if let Some(top) = look.style.renderer.bands().into_iter().max().filter(|b| *b >= n) {
                return Some(format!("{name} has {n} band(s); the symbology copied from {source} draws band {}", top.saturating_add(1)));
            }
            if matches!(look.style.renderer, RasterRenderer::Colormap { .. }) && !matches!(data.color, ColorHint::Palette(_)) {
                return Some(format!("{name} has no colour table, which the symbology copied from {source} draws with"));
            }
            None
        }
    }
}

fn paste(s: &mut Session, p: &Value) -> CmdResult {
    let clip = s.symbology_clipboard.clone().ok_or("no symbology has been copied")?;
    let ids = super::layer::layer_ids(s, p)?;
    // Every layer is checked before one is changed: a paste that is refused changes nothing.
    let (mut pasting, mut refused) = (Vec::new(), Vec::new());
    for id in ids {
        let Some(l) = s.map().layer(id) else { continue };
        match refusal(l, &clip) {
            None => pasting.push(id),
            Some(why) => refused.push(why),
        }
    }
    if pasting.is_empty() {
        return Err(if refused.is_empty() { "no layer to paste the symbology on".into() } else { crate::listed(&refused) });
    }
    let what = format!("the symbology copied from {}", clip.source);
    let (mut names, mut in_units, mut labels) = (Vec::new(), Vec::new(), super::items::LabelsPut::default());
    // The fills No Fill hid on a layer, which Restore Fill would have put back: the pasted
    // symbology takes their place.
    let (mut hidden_fills, mut hid) = (0usize, Vec::new());
    let units = match &clip.look {
        Look::Raster(look) => units_of(&look.style),
        Look::Features(_) => Vec::new(),
    };
    for id in &pasting {
        let Some(l) = s.map_mut().layer_mut(*id) else { continue };
        names.push(l.name.clone());
        match &clip.look {
            Look::Features(look) => {
                // Compared by what is hidden, not by layer: the layer copied from may have hidden
                // other fills since.
                let n = super::layer::hidden_fill_count(l);
                if n > 0 && l.hidden_fills != look.hidden_fills {
                    hidden_fills = hidden_fills.saturating_add(n);
                    hid.push(l.name.clone());
                }
                let itself = l.instance_id() == clip.source_id;
                let put = put_features(l, look);
                labels.add(if itself { put.on_its_own_layer() } else { put });
            }
            Look::Raster(look) => {
                let own = l.instance_id() == clip.source_id;
                if let Some(rl) = &mut l.raster {
                    // Values the style names are kept: they are in the copied layer's units.
                    if !units.is_empty() && !own {
                        in_units.push(l.name.clone());
                    }
                    rl.style = look.style.clone();
                }
                l.transparency = look.transparency;
                l.blend = look.blend;
            }
        }
    }
    // Said once for all the layers, with the counts.
    labels.say(s, &what, "the layer it was copied from");
    if let Some(notice) = super::design::display_area_messages(pasting.iter().filter_map(|id| s.map().layer(*id))) {
        s.notify(notice, false);
    }
    s.notify(
        match names.as_slice() {
            [one] => format!("Pasted the symbology of {} onto {one}", clip.source),
            many => format!("Pasted the symbology of {} onto {} layers", clip.source, many.len()),
        },
        false,
    );
    if !refused.is_empty() {
        s.notify(format!("Paste Symbology: {}", crate::listed(&refused)), false);
    }
    if hidden_fills > 0 {
        s.notify(
            format!(
                "Paste Symbology: {hidden_fills} fill(s) hidden by No Fill on {}, which Restore Fill would have put back, are replaced by the pasted symbology",
                super::layer::first_names(&hid)
            ),
            false,
        );
    }
    if !in_units.is_empty() {
        s.notify(
            format!(
                "Paste Symbology: the copied {} are in the units of {} and are kept as set on {}",
                units.join(", "),
                clip.source,
                super::layer::first_names(&in_units)
            ),
            false,
        );
    }
    Ok(json!({"layers": pasting, "skipped": refused.len()}))
}

/// What a raster style names in its layer's own units (values, not shares): said when it is pasted on
/// another layer, whose values may differ.
fn units_of(style: &RasterStyle) -> Vec<&'static str> {
    let mut named = Vec::new();
    if matches!(style.stretch, Stretch::Custom { .. }) {
        named.push("stretch limits");
    }
    match style.renderer {
        RasterRenderer::Classify { .. } => named.push("class breaks"),
        RasterRenderer::UniqueValues { .. } => named.push("class values"),
        _ => {}
    }
    if !style.mask.is_empty() {
        named.push("hidden values");
    }
    named
}

/// Draws `l` as the copied layer was drawn; what the labels' saved moves and fields need said is
/// returned.
fn put_features(l: &mut Layer, look: &FeatureLook) -> super::items::LabelsPut {
    l.renderer = look.renderer.clone();
    l.transparency = look.transparency;
    l.blend = look.blend;
    l.shadow = look.shadow;
    l.glow = look.glow;
    l.line_strokes.clone_from(&look.line_strokes);
    l.fill_layers.clone_from(&look.fill_layers);
    l.no_fill = look.no_fill;
    l.hidden_fills.clone_from(&look.hidden_fills);
    l.stroke_levels = look.stroke_levels;
    l.fill_outline_level = look.fill_outline_level;
    l.marker_rotation.clone_from(&look.marker_rotation);
    l.diagram.clone_from(&look.diagram);
    l.symbol_by.clone_from(&look.symbol_by);
    l.size_by.clone_from(&look.size_by);
    l.reference_scale = look.reference_scale;
    super::items::put_labels(l, look.labels.clone())
}
