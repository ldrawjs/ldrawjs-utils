//! Writes a [`PartMesh`] as a binary glTF 2.0 file (GLB). Positions and normals
//! are stored as small integers (`KHR_mesh_quantization`).

use std::collections::BTreeMap;

use ldraw_parser::{ColorSlot, ColorTable, Finish};
use serde_json::{json, Map, Value};

use crate::mesh::{quantize_normal, PartMesh, LDU_TO_METERS};

const GENERATOR: &str = concat!("ldraw2glb ", env!("CARGO_PKG_VERSION"));

const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_INT: u32 = 5125;
const BYTE: u32 = 5120;
const SHORT: u32 = 5122;
const MODE_POINTS: u32 = 0;
const MODE_LINES: u32 = 1;
const QUANTIZATION: &str = "KHR_mesh_quantization";
const MODE_TRIANGLES: u32 = 4;

/// Colours shown by viewers that know nothing about LDraw colour slots.
const DEFAULT_MAIN_RGB: [u8; 3] = [0xC8, 0xC8, 0xC8];
const DEFAULT_EDGE_RGB: [u8; 3] = [0x33, 0x33, 0x33];

pub struct PartInfo<'a> {
    /// Part id without extension, e.g. `3001`.
    pub id: &'a str,
    /// Original file name, e.g. `3001.dat`.
    pub file: &'a str,
    pub description: &'a str,
    pub author: Option<&'a str>,
    pub license: Option<&'a str>,
}

/// The material name is how a renderer tells the colour slots apart.
pub fn material_name(slot: ColorSlot) -> String {
    match slot {
        ColorSlot::Main => "ldraw:16".to_string(),
        ColorSlot::Edge => "ldraw:24".to_string(),
        ColorSlot::Fixed(code) => format!("ldraw:{}", color_code_name(code)),
        ColorSlot::FixedEdge(code) => format!("ldraw:{}:edge", color_code_name(code)),
    }
}

fn color_code_name(code: u32) -> String {
    if is_direct_color(code) {
        format!("0x{code:07X}")
    } else {
        code.to_string()
    }
}

/// `0x2RRGGBB` colour codes carry their RGB value themselves.
fn is_direct_color(code: u32) -> bool {
    code >> 24 == 2
}

fn direct_rgb(code: u32) -> [u8; 3] {
    [(code >> 16) as u8, (code >> 8) as u8, code as u8]
}

fn srgb_to_linear(channel: u8) -> f64 {
    let c = channel as f64 / 255.0;
    let linear = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    (linear * 1e6).round() / 1e6
}

fn material(slot: ColorSlot, colors: &ColorTable) -> Value {
    let mut rgb = DEFAULT_MAIN_RGB;
    let mut alpha = 255u8;
    let mut metallic = 0.0;
    let mut roughness = 0.5;

    match slot {
        ColorSlot::Main => {}
        ColorSlot::Edge => rgb = DEFAULT_EDGE_RGB,
        ColorSlot::Fixed(code) => {
            if let Some(color) = colors.get(code) {
                rgb = color.value;
                alpha = color.alpha.unwrap_or(255);
                (metallic, roughness) = match color.finish {
                    Finish::Chrome => (1.0, 0.1),
                    Finish::Metal => (1.0, 0.3),
                    Finish::MatteMetallic => (1.0, 0.6),
                    Finish::Pearlescent => (0.4, 0.4),
                    Finish::Rubber => (0.0, 0.9),
                    Finish::Solid | Finish::Material => (0.0, 0.5),
                };
            } else if is_direct_color(code) {
                rgb = direct_rgb(code);
            }
        }
        ColorSlot::FixedEdge(code) => {
            rgb = colors.get(code).map(|c| c.edge).unwrap_or(DEFAULT_EDGE_RGB);
        }
    }

    let mut value = json!({
        "name": material_name(slot),
        "pbrMetallicRoughness": {
            "baseColorFactor": [
                srgb_to_linear(rgb[0]),
                srgb_to_linear(rgb[1]),
                srgb_to_linear(rgb[2]),
                (alpha as f64 / 255.0 * 1e4).round() / 1e4,
            ],
            "metallicFactor": metallic,
            "roughnessFactor": roughness,
        },
    });
    if alpha < 255 {
        value["alphaMode"] = json!("BLEND");
    }
    value
}

/// Positions are stored as 16-bit integers on a grid of 2^-bits LDU. The
/// finest grid is 1/128 LDU (about 3 micrometres); bigger parts use a coarser
/// power of two, so the grids of any two parts line up with each other.
const FINEST_GRID_BITS: i32 = 7;

/// Grid step, in LDU, that lets every coordinate up to `max_abs_ldu` fit in an i16.
pub fn grid_step_ldu(max_abs_ldu: f64) -> f64 {
    let mut bits = FINEST_GRID_BITS;
    while max_abs_ldu * 2f64.powi(bits) > i16::MAX as f64 {
        bits -= 1;
    }
    2f64.powi(-bits)
}

struct Builder {
    /// Size of one position unit in metres; becomes the node scale.
    step: f64,
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    materials: Vec<Value>,
    material_index: BTreeMap<ColorSlot, usize>,
}

impl Builder {
    fn view(&mut self, bytes: &[u8], target: u32, stride: Option<usize>) -> usize {
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let mut view = json!({
            "buffer": 0,
            "byteOffset": self.bin.len(),
            "byteLength": bytes.len(),
            "target": target,
        });
        if let Some(stride) = stride {
            view["byteStride"] = json!(stride);
        }
        self.views.push(view);
        self.bin.extend_from_slice(bytes);
        self.views.len() - 1
    }

    fn quantize(&self, point: &[f32; 3]) -> [i16; 3] {
        point.map(|c| (c as f64 / self.step).round() as i16)
    }

    /// Points as three 16-bit integers each, padded to 8 bytes as glTF requires.
    fn points(&mut self, data: &[[f32; 3]], with_bounds: bool) -> usize {
        let mut bytes = Vec::with_capacity(data.len() * 8);
        let mut min = [i16::MAX; 3];
        let mut max = [i16::MIN; 3];
        for point in data {
            let q = self.quantize(point);
            for axis in 0..3 {
                bytes.extend_from_slice(&q[axis].to_le_bytes());
                min[axis] = min[axis].min(q[axis]);
                max[axis] = max[axis].max(q[axis]);
            }
            bytes.extend_from_slice(&[0, 0]);
        }
        let view = self.view(&bytes, ARRAY_BUFFER, Some(8));
        let mut accessor = json!({
            "bufferView": view,
            "componentType": SHORT,
            "count": data.len(),
            "type": "VEC3",
        });
        if with_bounds {
            accessor["min"] = json!(min);
            accessor["max"] = json!(max);
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    /// Unit normals as three normalised signed bytes each, padded to 4 bytes.
    fn normals(&mut self, data: &[[f32; 3]]) -> usize {
        let mut bytes = Vec::with_capacity(data.len() * 4);
        for normal in data {
            let q = quantize_normal(*normal);
            bytes.extend_from_slice(&[q[0] as u8, q[1] as u8, q[2] as u8, 0]);
        }
        let view = self.view(&bytes, ARRAY_BUFFER, Some(4));
        self.accessors.push(json!({
            "bufferView": view,
            "componentType": BYTE,
            "normalized": true,
            "count": data.len(),
            "type": "VEC3",
        }));
        self.accessors.len() - 1
    }

    fn indices(&mut self, indices: &[u32], vertex_count: usize) -> usize {
        // 65535 is reserved as the primitive restart value for 16-bit indices.
        let (bytes, component): (Vec<u8>, u32) = if vertex_count <= 65535 {
            (indices.iter().flat_map(|i| (*i as u16).to_le_bytes()).collect(), UNSIGNED_SHORT)
        } else {
            (indices.iter().flat_map(|i| i.to_le_bytes()).collect(), UNSIGNED_INT)
        };
        let view = self.view(&bytes, ELEMENT_ARRAY_BUFFER, None);
        self.accessors.push(json!({
            "bufferView": view,
            "componentType": component,
            "count": indices.len(),
            "type": "SCALAR",
        }));
        self.accessors.len() - 1
    }

    fn material(&mut self, slot: ColorSlot, colors: &ColorTable) -> usize {
        if let Some(index) = self.material_index.get(&slot) {
            return *index;
        }
        self.materials.push(material(slot, colors));
        self.material_index.insert(slot, self.materials.len() - 1);
        self.materials.len() - 1
    }
}

/// Serialises the mesh. Returns `None` when there is nothing to draw.
///
/// Conditional lines are left out unless asked for: a renderer with smooth
/// shading does not need them, and they would be about a third of the file.
pub fn write_glb(
    mesh: &PartMesh,
    info: &PartInfo,
    colors: &ColorTable,
    conditional_lines: bool,
) -> Option<Vec<u8>> {
    if mesh.is_empty() {
        return None;
    }
    let max_abs_ldu = mesh.max_abs_coordinate(conditional_lines) as f64 / LDU_TO_METERS;
    let step = grid_step_ldu(max_abs_ldu) * LDU_TO_METERS;
    let mut b = Builder {
        step,
        bin: Vec::new(),
        views: Vec::new(),
        accessors: Vec::new(),
        materials: Vec::new(),
        material_index: BTreeMap::new(),
    };

    let mut primitives = Vec::new();
    for p in &mesh.triangles {
        let position = b.points(&p.positions, true);
        let normal = b.normals(&p.normals);
        let indices = b.indices(&p.indices, p.positions.len());
        primitives.push(json!({
            "attributes": { "POSITION": position, "NORMAL": normal },
            "indices": indices,
            "material": b.material(p.slot, colors),
            "mode": MODE_TRIANGLES,
        }));
    }
    for p in &mesh.lines {
        let position = b.points(&p.positions, true);
        let indices = b.indices(&p.indices, p.positions.len());
        primitives.push(json!({
            "attributes": { "POSITION": position },
            "indices": indices,
            "material": b.material(p.slot, colors),
            "mode": MODE_LINES,
        }));
    }

    // The node scale turns the integer grid back into metres.
    let scale = json!([step, step, step]);
    let mut meshes = vec![json!({ "name": info.id, "primitives": primitives })];
    let mut nodes = vec![json!({ "name": info.id, "mesh": 0, "scale": scale })];
    let mut scenes = vec![json!({ "name": info.id, "nodes": [0] })];

    // Conditional lines only make sense to a renderer that implements them, so
    // they live in a second scene that ordinary viewers do not display. Each
    // line is one point: its start, with the end and both control points as
    // extra attributes.
    if conditional_lines && !mesh.conditional_lines.is_empty() {
        let mut primitives = Vec::new();
        for (slot, p) in &mesh.conditional_lines {
            let start = b.points(&p.start, true);
            let end = b.points(&p.end, false);
            let control0 = b.points(&p.control0, false);
            let control1 = b.points(&p.control1, false);
            primitives.push(json!({
                "attributes": {
                    "POSITION": start,
                    "_END": end,
                    "_CONTROL0": control0,
                    "_CONTROL1": control1,
                },
                "material": b.material(*slot, colors),
                "mode": MODE_POINTS,
            }));
        }
        let name = format!("{}:conditional-lines", info.id);
        meshes.push(json!({ "name": name, "primitives": primitives }));
        nodes.push(json!({ "name": name, "mesh": 1, "scale": scale }));
        scenes.push(json!({ "name": "ldraw:conditional-lines", "nodes": [1] }));
    }

    let mut asset = Map::new();
    asset.insert("version".into(), json!("2.0"));
    asset.insert("generator".into(), json!(GENERATOR));
    let copyright: Vec<&str> = [info.author, info.license].into_iter().flatten().collect();
    if !copyright.is_empty() {
        asset.insert("copyright".into(), json!(copyright.join(". ")));
    }
    asset.insert(
        "extras".into(),
        json!({ "ldraw": { "file": info.file, "description": info.description } }),
    );

    while b.bin.len() % 4 != 0 {
        b.bin.push(0);
    }
    let document = json!({
        "asset": asset,
        "extensionsUsed": [QUANTIZATION],
        "extensionsRequired": [QUANTIZATION],
        "scene": 0,
        "scenes": scenes,
        "nodes": nodes,
        "meshes": meshes,
        "materials": b.materials,
        "accessors": b.accessors,
        "bufferViews": b.views,
        "buffers": [{ "byteLength": b.bin.len() }],
    });

    let mut json_bytes = serde_json::to_vec(&document).expect("glTF document serialises");
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }

    let total = 12 + 8 + json_bytes.len() + 8 + b.bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(b.bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&b.bin);
    Some(out)
}

/// Splits a GLB into its JSON document and binary chunk. Used by the tests
/// and by the pipeline's self-check.
pub fn read_glb(bytes: &[u8]) -> Result<(Value, &[u8]), String> {
    let u32_at = |offset: usize| -> Result<usize, String> {
        bytes
            .get(offset..offset + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
            .ok_or_else(|| "file is truncated".to_string())
    };
    if bytes.get(0..4) != Some(b"glTF") || u32_at(4)? != 2 {
        return Err("not a GLB version 2 file".to_string());
    }
    if u32_at(8)? != bytes.len() {
        return Err("length in header does not match the file size".to_string());
    }
    let json_length = u32_at(12)?;
    if bytes.get(16..20) != Some(b"JSON") {
        return Err("first chunk is not JSON".to_string());
    }
    let json_end = 20 + json_length;
    let json_bytes = bytes.get(20..json_end).ok_or("JSON chunk is truncated")?;
    let document: Value = serde_json::from_slice(json_bytes).map_err(|e| e.to_string())?;
    let bin_length = u32_at(json_end)?;
    if bytes.get(json_end + 4..json_end + 8) != Some(b"BIN\0") {
        return Err("second chunk is not BIN".to_string());
    }
    let bin = bytes
        .get(json_end + 8..json_end + 8 + bin_length)
        .ok_or("BIN chunk is truncated")?;
    Ok((document, bin))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::build;
    use ldraw_parser::{Geometry, Line, OptionalLine, Triangle, Vec3};

    fn sample() -> Geometry {
        let (a, b, c) = (Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0), Vec3::new(0.0, 10.0, 0.0));
        let d = Vec3::new(0.0, 0.0, 10.0);
        let mut geometry = Geometry::default();
        let tri = |slot, points| Triangle { slot, points, double_sided: false };
        geometry.triangles.push(tri(ColorSlot::Main, [a, b, c]));
        geometry.triangles.push(tri(ColorSlot::Fixed(36), [a, c, d]));
        geometry.lines.push(Line { slot: ColorSlot::Edge, points: [a, b] });
        geometry.optional_lines.push(OptionalLine {
            slot: ColorSlot::Edge,
            points: [a, c],
            controls: [b, d],
        });
        geometry
    }

    fn info() -> PartInfo<'static> {
        PartInfo {
            id: "test",
            file: "test.dat",
            description: "Test  Part",
            author: Some("Someone"),
            license: Some("Licensed under CC BY 4.0"),
        }
    }

    fn colors() -> ColorTable {
        ColorTable::parse("0 !COLOUR Trans_Red CODE 36 VALUE #C91A09 EDGE #880000 ALPHA 128")
    }

    #[test]
    fn writes_a_well_formed_glb() {
        let bytes = write_glb(&build(&sample()), &info(), &colors(), true).unwrap();
        assert_eq!(bytes.len() % 4, 0);
        let (doc, bin) = read_glb(&bytes).unwrap();

        assert_eq!(doc["asset"]["version"], "2.0");
        assert_eq!(doc["asset"]["copyright"], "Someone. Licensed under CC BY 4.0");
        assert_eq!(doc["asset"]["extras"]["ldraw"]["description"], "Test  Part");
        assert_eq!(doc["buffers"][0]["byteLength"], bin.len());

        let names: Vec<&str> =
            doc["materials"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["ldraw:16", "ldraw:36", "ldraw:24"]);
        assert_eq!(doc["materials"][1]["alphaMode"], "BLEND");
        assert!(doc["materials"][0].get("alphaMode").is_none());

        let primitives = doc["meshes"][0]["primitives"].as_array().unwrap();
        assert_eq!(primitives.len(), 3);
        assert_eq!(primitives[0]["mode"], 4);
        assert_eq!(primitives[2]["mode"], 1);
        assert_eq!(doc["extensionsRequired"], json!(["KHR_mesh_quantization"]));

        // Conditional lines sit in their own scene, away from the default one.
        assert_eq!(doc["scene"], 0);
        assert_eq!(doc["scenes"][0]["nodes"], json!([0]));
        assert_eq!(doc["scenes"][1]["nodes"], json!([1]));
        // One point per conditional line: start, end and the two control points.
        let conditional = &doc["meshes"][1]["primitives"][0];
        assert_eq!(conditional["mode"], 0);
        let attributes = &conditional["attributes"];
        assert!(attributes.get("_END").is_some() && attributes.get("_CONTROL1").is_some());
        let start = attributes["POSITION"].as_u64().unwrap() as usize;
        assert_eq!(doc["accessors"][start]["count"], 1);
    }

    #[test]
    fn buffer_views_stay_inside_the_buffer_and_are_aligned() {
        let bytes = write_glb(&build(&sample()), &info(), &colors(), true).unwrap();
        let (doc, bin) = read_glb(&bytes).unwrap();
        let views = doc["bufferViews"].as_array().unwrap();
        for accessor in doc["accessors"].as_array().unwrap() {
            let view = &views[accessor["bufferView"].as_u64().unwrap() as usize];
            let offset = view["byteOffset"].as_u64().unwrap() as usize;
            let length = view["byteLength"].as_u64().unwrap() as usize;
            assert_eq!(offset % 4, 0);
            assert!(offset + length <= bin.len());
            // Bytes per element, including the padding glTF requires for vertex data.
            let element = match (accessor["type"].as_str().unwrap(), accessor["componentType"].as_u64().unwrap()) {
                ("VEC3", 5122) => 8,
                ("VEC3", 5120) => 4,
                ("SCALAR", 5123) => 2,
                ("SCALAR", 5125) => 4,
                other => panic!("unexpected accessor {other:?}"),
            };
            assert_eq!(accessor["count"].as_u64().unwrap() as usize * element, length);
            if accessor["type"] == "VEC3" {
                assert_eq!(view["byteStride"].as_u64().unwrap() as usize, element);
            }
        }
    }

    #[test]
    fn positions_decode_to_metres_with_y_up() {
        let bytes = write_glb(&build(&sample()), &info(), &colors(), true).unwrap();
        let (doc, bin) = read_glb(&bytes).unwrap();
        // A small part uses the finest grid: 1/128 LDU.
        let scale = doc["nodes"][0]["scale"][0].as_f64().unwrap();
        assert!((scale - 0.0004 / 128.0).abs() < 1e-15);
        assert_eq!(doc["nodes"][1]["scale"], doc["nodes"][0]["scale"]);

        let position = doc["meshes"][0]["primitives"][0]["attributes"]["POSITION"].as_u64().unwrap();
        let accessor = &doc["accessors"][position as usize];
        // LDraw (0..10, 0..10, 0) becomes (0..0.004, -0.004..0, 0) metres.
        let bound = |key: &str, axis: usize| accessor[key][axis].as_i64().unwrap() as f64 * scale;
        assert!((bound("min", 1) + 0.004).abs() < 1e-9 && bound("max", 1).abs() < 1e-9);
        assert!((bound("max", 0) - 0.004).abs() < 1e-9);

        // The stored integers match the declared bounds.
        let view = &doc["bufferViews"][accessor["bufferView"].as_u64().unwrap() as usize];
        let offset = view["byteOffset"].as_u64().unwrap() as usize;
        let xs: Vec<i16> = (0..accessor["count"].as_u64().unwrap() as usize)
            .map(|i| i16::from_le_bytes(bin[offset + i * 8..offset + i * 8 + 2].try_into().unwrap()))
            .collect();
        assert_eq!(*xs.iter().max().unwrap() as i64, accessor["max"][0].as_i64().unwrap());
        assert_eq!(*xs.iter().max().unwrap(), 1280);
    }

    #[test]
    fn conditional_lines_are_left_out_unless_asked_for() {
        let bytes = write_glb(&build(&sample()), &info(), &colors(), false).unwrap();
        let (doc, _) = read_glb(&bytes).unwrap();
        assert_eq!(doc["scenes"].as_array().unwrap().len(), 1);
        assert_eq!(doc["meshes"].as_array().unwrap().len(), 1);
        assert_eq!(doc["nodes"].as_array().unwrap().len(), 1);
        let with = write_glb(&build(&sample()), &info(), &colors(), true).unwrap();
        assert!(bytes.len() < with.len());
    }

    #[test]
    fn grid_gets_coarser_only_when_the_part_needs_it() {
        assert_eq!(grid_step_ldu(40.0), 1.0 / 128.0);
        assert_eq!(grid_step_ldu(255.0), 1.0 / 128.0);
        assert_eq!(grid_step_ldu(257.0), 1.0 / 64.0);
        assert_eq!(grid_step_ldu(1060.0), 1.0 / 16.0);
        assert_eq!(grid_step_ldu(40000.0), 2.0);
    }

    #[test]
    fn empty_mesh_writes_nothing() {
        assert!(write_glb(&build(&Geometry::default()), &info(), &colors(), false).is_none());
    }

    #[test]
    fn names_direct_colours_by_their_hex_code() {
        assert_eq!(material_name(ColorSlot::Fixed(0x2FF8000)), "ldraw:0x2FF8000");
        assert_eq!(material_name(ColorSlot::FixedEdge(4)), "ldraw:4:edge");
    }
}
