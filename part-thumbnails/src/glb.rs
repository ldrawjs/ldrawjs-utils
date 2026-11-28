//! Reads the subset of GLB that `ldraw-to-glb` writes: positions as 16-bit
//! integers scaled by the node (`KHR_mesh_quantization`), normals as signed
//! bytes, 16- or 32-bit indices, and triangle and line primitives. Plain
//! float attributes are accepted too. Conditional lines, if the file has
//! them, are skipped: the renderer works silhouettes out from the triangles.

use serde_json::Value;

const BYTE: u64 = 5120;
const SHORT: u64 = 5122;
const FLOAT: u64 = 5126;
const UNSIGNED_SHORT: u64 = 5123;
const UNSIGNED_INT: u64 = 5125;
const MODE_LINES: u64 = 1;
const MODE_TRIANGLES: u64 = 4;

#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    /// e.g. `ldraw:16`; see the ldraw-to-glb project for the naming scheme.
    pub name: String,
    /// Linear RGBA.
    pub color: [f32; 4],
}

#[derive(Debug, Default)]
pub struct Triangles {
    pub material: usize,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
}

#[derive(Debug, Default)]
pub struct Lines {
    pub material: usize,
    pub positions: Vec<[f32; 3]>,
    /// Two per line.
    pub indices: Vec<u32>,
}

#[derive(Debug, Default)]
pub struct Part {
    pub materials: Vec<Material>,
    pub triangles: Vec<Triangles>,
    pub lines: Vec<Lines>,
}

pub fn load(bytes: &[u8]) -> Result<Part, String> {
    let (doc, bin) = split(bytes)?;
    let reader = Reader { doc: &doc, bin };

    let mut part = Part::default();
    for material in array(&doc["materials"]) {
        let factor = &material["pbrMetallicRoughness"]["baseColorFactor"];
        let mut color = [1.0f32; 4];
        for (i, channel) in color.iter_mut().enumerate() {
            if let Some(v) = factor[i].as_f64() {
                *channel = v as f32;
            }
        }
        part.materials.push(Material {
            name: material["name"].as_str().unwrap_or_default().to_string(),
            color,
        });
    }
    if part.materials.is_empty() {
        part.materials.push(Material { name: String::new(), color: [0.8, 0.8, 0.8, 1.0] });
    }

    // Each mesh hangs off one node, whose scale turns stored positions into metres.
    let mut mesh_scale = vec![1.0f32; array(&doc["meshes"]).len()];
    for node in array(&doc["nodes"]) {
        if let (Some(mesh), Some(scale)) = (node["mesh"].as_u64(), node["scale"][0].as_f64()) {
            if let Some(slot) = mesh_scale.get_mut(mesh as usize) {
                *slot = scale as f32;
            }
        }
    }

    for (mesh_index, mesh) in array(&doc["meshes"]).iter().enumerate() {
        let scale = mesh_scale[mesh_index];
        let points = |index: &Value| -> Result<Vec<[f32; 3]>, String> {
            Ok(reader.vec3(index)?.into_iter().map(|p| p.map(|c| c * scale)).collect())
        };
        for primitive in array(&mesh["primitives"]) {
            let attributes = &primitive["attributes"];
            if attributes.get("_CONTROL0").is_some() {
                continue;
            }
            let material = primitive["material"].as_u64().unwrap_or(0) as usize;
            if material >= part.materials.len() {
                return Err(format!("material {material} does not exist"));
            }
            let positions = points(&attributes["POSITION"])?;
            let indices = match primitive.get("indices") {
                Some(index) => reader.indices(index)?,
                None => (0..positions.len() as u32).collect(),
            };
            if indices.iter().any(|i| *i as usize >= positions.len()) {
                return Err("index out of range".to_string());
            }
            let mode = primitive["mode"].as_u64().unwrap_or(MODE_TRIANGLES);
            match mode {
                MODE_TRIANGLES => {
                    let normals = reader.vec3(&attributes["NORMAL"])?;
                    if normals.len() != positions.len() || indices.len() % 3 != 0 {
                        return Err("malformed triangle primitive".to_string());
                    }
                    part.triangles.push(Triangles { material, positions, normals, indices });
                }
                MODE_LINES => {
                    if indices.len() % 2 != 0 {
                        return Err("malformed line primitive".to_string());
                    }
                    part.lines.push(Lines { material, positions, indices });
                }
                other => return Err(format!("unsupported primitive mode {other}")),
            }
        }
    }
    Ok(part)
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// Splits a GLB into its JSON document and binary chunk.
fn split(bytes: &[u8]) -> Result<(Value, &[u8]), String> {
    let u32_at = |offset: usize| -> Result<usize, String> {
        bytes
            .get(offset..offset + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
            .ok_or_else(|| "file is truncated".to_string())
    };
    if bytes.get(0..4) != Some(b"glTF") || u32_at(4)? != 2 {
        return Err("not a GLB version 2 file".to_string());
    }
    let json_length = u32_at(12)?;
    if bytes.get(16..20) != Some(b"JSON") {
        return Err("first chunk is not JSON".to_string());
    }
    let json_end = 20 + json_length;
    let json = bytes.get(20..json_end).ok_or("JSON chunk is truncated")?;
    let doc: Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let bin_length = u32_at(json_end)?;
    let bin = bytes
        .get(json_end + 8..json_end + 8 + bin_length)
        .ok_or("BIN chunk is truncated")?;
    Ok((doc, bin))
}

struct Accessor<'a> {
    bytes: &'a [u8],
    component: u64,
    count: usize,
    stride: usize,
    normalized: bool,
}

struct Reader<'a> {
    doc: &'a Value,
    bin: &'a [u8],
}

impl Reader<'_> {
    /// Returns the accessor's bytes, component type, element count, the
    /// distance in bytes between elements, and whether integers are normalised.
    fn accessor(&self, index: &Value, kind: &str, components: usize) -> Result<Accessor<'_>, String> {
        let index = index.as_u64().ok_or("missing accessor")? as usize;
        let accessor = self.doc["accessors"].get(index).ok_or("accessor does not exist")?;
        if accessor["type"].as_str() != Some(kind) {
            return Err(format!("accessor {index} is not {kind}"));
        }
        let view = accessor["bufferView"].as_u64().ok_or("accessor has no buffer view")? as usize;
        let view = self.doc["bufferViews"].get(view).ok_or("buffer view does not exist")?;
        let component = accessor["componentType"].as_u64().ok_or("missing component type")?;
        let width = match component {
            FLOAT | UNSIGNED_INT => 4,
            SHORT | UNSIGNED_SHORT => 2,
            BYTE => 1,
            other => return Err(format!("unsupported component type {other}")),
        };
        let element = components * width;
        let stride = view["byteStride"].as_u64().map(|s| s as usize).unwrap_or(element);
        if stride < element {
            return Err("byte stride is smaller than the element".to_string());
        }
        let count = accessor["count"].as_u64().ok_or("missing count")? as usize;
        let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize
            + accessor["byteOffset"].as_u64().unwrap_or(0) as usize;
        let length = if count == 0 { 0 } else { (count - 1) * stride + element };
        let bytes = self.bin.get(offset..offset + length).ok_or("accessor reaches outside the buffer")?;
        Ok(Accessor {
            bytes,
            component,
            count,
            stride,
            normalized: accessor["normalized"].as_bool().unwrap_or(false),
        })
    }

    fn vec3(&self, index: &Value) -> Result<Vec<[f32; 3]>, String> {
        let a = self.accessor(index, "VEC3", 3)?;
        let component = |bytes: &[u8], i: usize| -> f32 {
            match a.component {
                FLOAT => f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()),
                SHORT => {
                    let v = i16::from_le_bytes(bytes[i * 2..i * 2 + 2].try_into().unwrap()) as f32;
                    if a.normalized { (v / 32767.0).max(-1.0) } else { v }
                }
                _ => {
                    let v = bytes[i] as i8 as f32;
                    if a.normalized { (v / 127.0).max(-1.0) } else { v }
                }
            }
        };
        if !matches!(a.component, FLOAT | SHORT | BYTE) {
            return Err("unsupported vector component type".to_string());
        }
        Ok((0..a.count)
            .map(|n| {
                let element = &a.bytes[n * a.stride..];
                [component(element, 0), component(element, 1), component(element, 2)]
            })
            .collect())
    }

    fn indices(&self, index: &Value) -> Result<Vec<u32>, String> {
        let a = self.accessor(index, "SCALAR", 1)?;
        let bytes = &a.bytes[..a.count * a.stride];
        Ok(match a.component {
            UNSIGNED_SHORT => bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes(b.try_into().unwrap()) as u32)
                .collect(),
            UNSIGNED_INT => bytes
                .chunks_exact(4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
                .collect(),
            _ => return Err("indices must be unsigned integers".to_string()),
        })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    /// Builds a small GLB the way ldraw-to-glb does with `--conditional-lines`:
    /// one triangle, one edge line and one conditional line, with positions
    /// as 16-bit integers.
    pub fn sample_glb() -> Vec<u8> {
        const SCALE: f64 = 0.0001;
        let mut bin: Vec<u8> = Vec::new();
        let mut views = Vec::new();
        let mut accessors = Vec::new();
        let mut points = |data: &[[i16; 3]]| {
            let offset = bin.len();
            for v in data {
                for c in v {
                    bin.extend_from_slice(&c.to_le_bytes());
                }
                bin.extend_from_slice(&[0, 0]);
            }
            views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": data.len() * 8, "byteStride": 8 }));
            accessors.push(json!({
                "bufferView": views.len() - 1, "componentType": 5122, "count": data.len(), "type": "VEC3"
            }));
            accessors.len() - 1
        };
        let position = points(&[[0, 0, 0], [100, 0, 0], [0, 100, 0]]);
        let line = points(&[[0, 0, 0], [100, 0, 0]]);
        let start = points(&[[0, 0, 0]]);
        let end = points(&[[0, 100, 0]]);
        let control0 = points(&[[100, 0, 0]]);
        let control1 = points(&[[-100, 0, 0]]);

        let offset = bin.len();
        for _ in 0..3 {
            bin.extend_from_slice(&[0, 0, 127, 0]);
        }
        views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": 12, "byteStride": 4 }));
        let normal = accessors.len();
        accessors.push(json!({
            "bufferView": views.len() - 1, "componentType": 5120, "normalized": true, "count": 3, "type": "VEC3"
        }));

        let offset = bin.len();
        for i in [0u16, 1, 2, 0, 1] {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        bin.extend_from_slice(&[0, 0]);
        views.push(json!({ "buffer": 0, "byteOffset": offset, "byteLength": 6 }));
        views.push(json!({ "buffer": 0, "byteOffset": offset + 6, "byteLength": 4 }));
        let triangle_indices = accessors.len();
        accessors.push(json!({ "bufferView": views.len() - 2, "componentType": 5123, "count": 3, "type": "SCALAR" }));
        accessors.push(json!({ "bufferView": views.len() - 1, "componentType": 5123, "count": 2, "type": "SCALAR" }));

        let doc = json!({
            "asset": { "version": "2.0" },
            "extensionsUsed": ["KHR_mesh_quantization"],
            "extensionsRequired": ["KHR_mesh_quantization"],
            "scene": 0,
            "scenes": [{ "nodes": [0] }, { "nodes": [1] }],
            "nodes": [
                { "mesh": 0, "scale": [SCALE, SCALE, SCALE] },
                { "mesh": 1, "scale": [SCALE, SCALE, SCALE] },
            ],
            "materials": [
                { "name": "ldraw:16", "pbrMetallicRoughness": { "baseColorFactor": [0.5, 0.5, 0.5, 1.0] } },
                { "name": "ldraw:24", "pbrMetallicRoughness": { "baseColorFactor": [0.0, 0.0, 0.0, 1.0] } },
            ],
            "meshes": [
                { "primitives": [
                    { "attributes": { "POSITION": position, "NORMAL": normal }, "indices": triangle_indices, "material": 0, "mode": 4 },
                    { "attributes": { "POSITION": line }, "indices": triangle_indices + 1, "material": 1, "mode": 1 },
                ] },
                { "primitives": [
                    { "attributes": { "POSITION": start, "_END": end, "_CONTROL0": control0, "_CONTROL1": control1 }, "material": 1, "mode": 0 },
                ] },
            ],
            "accessors": accessors,
            "bufferViews": views,
            "buffers": [{ "byteLength": bin.len() }],
        });
        let mut json_bytes = serde_json::to_vec(&doc).unwrap();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut out = Vec::new();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&bin);
        out
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-7)
    }

    #[test]
    fn reads_triangles_and_lines_and_skips_conditional_lines() {
        let part = load(&sample_glb()).unwrap();
        assert_eq!(part.materials.len(), 2);
        assert_eq!(part.materials[0].name, "ldraw:16");
        assert_eq!(part.triangles.len(), 1);
        assert_eq!(part.triangles[0].indices, vec![0, 1, 2]);
        // Integer positions come back in metres, normals as unit vectors.
        assert!(close(part.triangles[0].positions[1], [0.01, 0.0, 0.0]));
        assert!(close(part.triangles[0].normals[0], [0.0, 0.0, 1.0]));
        assert_eq!(part.lines.len(), 1);
        assert_eq!(part.lines[0].indices, vec![0, 1]);
        // The conditional line in the file is skipped, not misread as geometry.
        assert!(close(part.lines[0].positions[1], [0.01, 0.0, 0.0]));
    }

    #[test]
    fn rejects_files_that_are_not_glb() {
        assert!(load(b"not a glb file at all").is_err());
        let mut truncated = sample_glb();
        truncated.truncate(truncated.len() - 20);
        assert!(load(&truncated).is_err());
    }
}
