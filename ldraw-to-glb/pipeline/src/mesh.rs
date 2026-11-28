//! Turns resolved LDraw geometry into GPU-ready buffers in glTF space.

use std::collections::{BTreeMap, HashMap, HashSet};

use ldraw_parser::{ColorSlot, Geometry, Vec3};

/// 1 LDU = 0.4 mm; glTF units are metres.
pub const LDU_TO_METERS: f64 = 0.0004;

/// Points closer than 1/WELD_SCALE LDU are treated as the same vertex.
const WELD_SCALE: f64 = 100.0;

/// Faces meeting at a sharper angle than this (about 65 degrees) are never
/// smoothed together, even when the part has no edge line between them.
const SMOOTH_MIN_COS: f64 = 0.42;

/// LDraw (-Y up, LDU) to glTF (+Y up, metres): a half turn about X, then scale.
pub fn to_gltf_point(p: Vec3) -> [f32; 3] {
    [
        (p.x * LDU_TO_METERS) as f32,
        (-p.y * LDU_TO_METERS) as f32,
        (-p.z * LDU_TO_METERS) as f32,
    ]
}

fn to_gltf_direction(d: Vec3) -> [f32; 3] {
    [d.x as f32, -d.y as f32, -d.z as f32]
}

/// A unit normal as normalised signed bytes, the way the GLB stores it.
pub fn quantize_normal(n: [f32; 3]) -> [i8; 3] {
    n.map(|c| (c * 127.0).round() as i8)
}

#[derive(Debug)]
pub struct TrianglePrimitive {
    pub slot: ColorSlot,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
}

#[derive(Debug)]
pub struct LinePrimitive {
    pub slot: ColorSlot,
    pub positions: Vec<[f32; 3]>,
    /// Two indices per line.
    pub indices: Vec<u32>,
}

/// One entry per line. A conditional line runs from `start` to `end` and is
/// drawn only when both control points fall on the same side of it on screen.
#[derive(Debug, Default)]
pub struct ConditionalLinePrimitive {
    pub start: Vec<[f32; 3]>,
    pub end: Vec<[f32; 3]>,
    pub control0: Vec<[f32; 3]>,
    pub control1: Vec<[f32; 3]>,
}

#[derive(Debug, Default)]
pub struct PartMesh {
    pub triangles: Vec<TrianglePrimitive>,
    pub lines: Vec<LinePrimitive>,
    pub conditional_lines: Vec<(ColorSlot, ConditionalLinePrimitive)>,
}

impl PartMesh {
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty() && self.lines.is_empty()
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.iter().map(|p| p.indices.len() / 3).sum()
    }

    pub fn vertex_count(&self) -> usize {
        self.triangles.iter().map(|p| p.positions.len()).sum()
    }

    pub fn line_count(&self) -> usize {
        self.lines.iter().map(|p| p.indices.len() / 2).sum()
    }

    pub fn conditional_line_count(&self) -> usize {
        self.conditional_lines.iter().map(|(_, p)| p.start.len()).sum()
    }

    /// Volume enclosed by the triangles, in cubic metres. Positive when the
    /// faces of a closed surface point outwards.
    pub fn signed_volume(&self) -> f64 {
        let mut six_volumes = 0.0;
        for primitive in &self.triangles {
            let p = |i: u32| {
                let v = primitive.positions[i as usize];
                Vec3::new(v[0] as f64, v[1] as f64, v[2] as f64)
            };
            for t in primitive.indices.chunks_exact(3) {
                six_volumes += p(t[0]).dot(p(t[1]).cross(p(t[2])));
            }
        }
        six_volumes / 6.0
    }

    /// Largest absolute coordinate of anything stored in the file, in metres.
    pub fn max_abs_coordinate(&self, with_conditional_lines: bool) -> f32 {
        let conditional = self
            .conditional_lines
            .iter()
            .filter(|_| with_conditional_lines)
            .flat_map(|(_, p)| [&p.start, &p.end, &p.control0, &p.control1])
            .flatten();
        self.triangles
            .iter()
            .flat_map(|p| p.positions.iter())
            .chain(self.lines.iter().flat_map(|p| p.positions.iter()))
            .chain(conditional)
            .flat_map(|p| p.iter())
            .fold(0.0f32, |max, c| max.max(c.abs()))
    }

    /// Axis-aligned bounds of the triangles and lines, in metres.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let points = self
            .triangles
            .iter()
            .flat_map(|p| p.positions.iter())
            .chain(self.lines.iter().flat_map(|p| p.positions.iter()));
        bounds_of(points)
    }
}

pub fn bounds_of<'a>(points: impl Iterator<Item = &'a [f32; 3]>) -> Option<([f32; 3], [f32; 3])> {
    let mut bounds: Option<([f32; 3], [f32; 3])> = None;
    for p in points {
        let (min, max) = bounds.get_or_insert((*p, *p));
        for axis in 0..3 {
            min[axis] = min[axis].min(p[axis]);
            max[axis] = max[axis].max(p[axis]);
        }
    }
    bounds
}

/// Maps nearby points to a shared id.
#[derive(Default)]
struct Welder {
    ids: HashMap<[i64; 3], u32>,
    points: Vec<Vec3>,
}

impl Welder {
    fn id(&mut self, p: Vec3) -> u32 {
        let key = [
            (p.x * WELD_SCALE).round() as i64,
            (p.y * WELD_SCALE).round() as i64,
            (p.z * WELD_SCALE).round() as i64,
        ];
        let next = self.points.len() as u32;
        let id = *self.ids.entry(key).or_insert(next);
        if id == next {
            self.points.push(p);
        }
        id
    }
}

fn edge_key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

struct Face {
    slot: ColorSlot,
    ids: [u32; 3],
    normal: Vec3,
    /// Interior angle at each corner, used to weight the smoothed normals.
    angles: [f64; 3],
}

pub fn build(geometry: &Geometry) -> PartMesh {
    let mut welder = Welder::default();

    // Hard edges: wherever the part draws an edge line, shading must not be smoothed.
    let mut hard_edges: HashSet<(u32, u32)> = HashSet::new();
    let mut lines: BTreeMap<ColorSlot, LineBuilder> = BTreeMap::new();
    for line in &geometry.lines {
        let a = welder.id(line.points[0]);
        let b = welder.id(line.points[1]);
        if a == b {
            continue;
        }
        if hard_edges.insert(edge_key(a, b)) {
            lines.entry(line.slot).or_default().push(a, b, &welder);
        }
    }

    let faces = collect_faces(geometry, &mut welder);
    let corner_normals = smooth_normals(&faces, &hard_edges);

    let mut triangles: BTreeMap<ColorSlot, TriangleBuilder> = BTreeMap::new();
    for (face, normals) in faces.iter().zip(&corner_normals) {
        let builder = triangles.entry(face.slot).or_default();
        for corner in 0..3 {
            builder.push(face.ids[corner], normals[corner], &welder);
        }
    }

    let mut conditional: BTreeMap<ColorSlot, ConditionalLinePrimitive> = BTreeMap::new();
    let mut seen_conditional: HashSet<(u32, u32)> = HashSet::new();
    for line in &geometry.optional_lines {
        let a = welder.id(line.points[0]);
        let b = welder.id(line.points[1]);
        let key = edge_key(a, b);
        // A real edge line on the same edge is always drawn, so it wins.
        if a == b || hard_edges.contains(&key) || !seen_conditional.insert(key) {
            continue;
        }
        let primitive = conditional.entry(line.slot).or_default();
        primitive.start.push(to_gltf_point(line.points[0]));
        primitive.end.push(to_gltf_point(line.points[1]));
        primitive.control0.push(to_gltf_point(line.controls[0]));
        primitive.control1.push(to_gltf_point(line.controls[1]));
    }

    PartMesh {
        triangles: triangles
            .into_iter()
            .map(|(slot, b)| TrianglePrimitive {
                slot,
                positions: b.positions,
                normals: b.normals,
                indices: b.indices,
            })
            .collect(),
        lines: lines
            .into_iter()
            .map(|(slot, b)| LinePrimitive { slot, positions: b.positions, indices: b.indices })
            .collect(),
        conditional_lines: conditional.into_iter().collect(),
    }
}

fn collect_faces(geometry: &Geometry, welder: &mut Welder) -> Vec<Face> {
    let mut faces = Vec::with_capacity(geometry.triangles.len());
    for triangle in &geometry.triangles {
        let p = triangle.points;
        let ids = [welder.id(p[0]), welder.id(p[1]), welder.id(p[2])];
        if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
            continue;
        }
        let cross = (p[1] - p[0]).cross(p[2] - p[0]);
        if cross.length() < 1e-9 {
            continue;
        }
        let normal = cross.normalized();
        let angle = |at: usize| {
            let u = (p[(at + 1) % 3] - p[at]).normalized();
            let v = (p[(at + 2) % 3] - p[at]).normalized();
            u.dot(v).clamp(-1.0, 1.0).acos()
        };
        let angles = [angle(0), angle(1), angle(2)];
        faces.push(Face { slot: triangle.slot, ids, normal, angles });
        if triangle.double_sided {
            // Winding unknown: add the back face so the surface shows from both sides.
            faces.push(Face {
                slot: triangle.slot,
                ids: [ids[2], ids[1], ids[0]],
                normal: normal * -1.0,
                angles: [angles[2], angles[1], angles[0]],
            });
        }
    }
    faces
}

/// For every corner of every face, the average normal of the faces around
/// that vertex that the corner's face connects to through soft edges.
fn smooth_normals(faces: &[Face], hard_edges: &HashSet<(u32, u32)>) -> Vec<[Vec3; 3]> {
    let mut normals: Vec<[Vec3; 3]> = faces.iter().map(|f| [f.normal; 3]).collect();

    // (vertex id, face index, corner index), grouped by vertex.
    let mut corners: Vec<(u32, u32, u8)> = Vec::with_capacity(faces.len() * 3);
    for (index, face) in faces.iter().enumerate() {
        for corner in 0..3 {
            corners.push((face.ids[corner], index as u32, corner as u8));
        }
    }
    corners.sort_unstable();

    let mut parent: Vec<usize> = Vec::new();
    let mut sums: Vec<Vec3> = Vec::new();
    for group in corners.chunk_by(|a, b| a.0 == b.0) {
        if group.len() == 1 {
            continue;
        }
        let vertex = group[0].0;
        parent.clear();
        parent.extend(0..group.len());

        for i in 0..group.len() {
            let fi = &faces[group[i].1 as usize];
            let ci = group[i].2 as usize;
            let neighbours_i = [fi.ids[(ci + 1) % 3], fi.ids[(ci + 2) % 3]];
            for j in (i + 1)..group.len() {
                let fj = &faces[group[j].1 as usize];
                let cj = group[j].2 as usize;
                let neighbours_j = [fj.ids[(cj + 1) % 3], fj.ids[(cj + 2) % 3]];
                let shares_soft_edge = neighbours_i.iter().any(|w| {
                    neighbours_j.contains(w) && !hard_edges.contains(&edge_key(vertex, *w))
                });
                if shares_soft_edge && fi.normal.dot(fj.normal) > SMOOTH_MIN_COS {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    parent[a] = b;
                }
            }
        }

        sums.clear();
        sums.resize(group.len(), Vec3::ZERO);
        for i in 0..group.len() {
            let face = &faces[group[i].1 as usize];
            let root = find(&mut parent, i);
            sums[root] = sums[root] + face.normal * face.angles[group[i].2 as usize];
        }
        for i in 0..group.len() {
            let root = find(&mut parent, i);
            let normal = sums[root].normalized();
            if normal != Vec3::ZERO {
                normals[group[i].1 as usize][group[i].2 as usize] = normal;
            }
        }
    }
    normals
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

#[derive(Default)]
struct TriangleBuilder {
    vertices: HashMap<(u32, [i8; 3]), u32>,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    indices: Vec<u32>,
}

impl TriangleBuilder {
    fn push(&mut self, id: u32, normal: Vec3, welder: &Welder) {
        // Normals are stored as signed bytes, so anything finer is the same vertex.
        let quantized = quantize_normal(to_gltf_direction(normal));
        let next = self.positions.len() as u32;
        let index = *self.vertices.entry((id, quantized)).or_insert(next);
        if index == next {
            self.positions.push(to_gltf_point(welder.points[id as usize]));
            self.normals.push(to_gltf_direction(normal));
        }
        self.indices.push(index);
    }
}

#[derive(Default)]
struct LineBuilder {
    vertices: HashMap<u32, u32>,
    positions: Vec<[f32; 3]>,
    indices: Vec<u32>,
}

impl LineBuilder {
    fn push(&mut self, a: u32, b: u32, welder: &Welder) {
        for id in [a, b] {
            let next = self.positions.len() as u32;
            let index = *self.vertices.entry(id).or_insert(next);
            if index == next {
                self.positions.push(to_gltf_point(welder.points[id as usize]));
            }
            self.indices.push(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ldraw_parser::{Line, OptionalLine, Triangle};

    fn v(x: f64, y: f64, z: f64) -> Vec3 {
        Vec3::new(x, y, z)
    }

    fn tri(a: Vec3, b: Vec3, c: Vec3) -> Triangle {
        Triangle { slot: ColorSlot::Main, points: [a, b, c], double_sided: false }
    }

    /// Two faces of a roof meeting along the X axis at 90 degrees... flattened to 40.
    fn roof(with_ridge_line: bool) -> Geometry {
        let (a, b) = (v(0.0, 0.0, 0.0), v(10.0, 0.0, 0.0));
        let left = v(0.0, 3.0, -10.0);
        let right = v(0.0, 3.0, 10.0);
        let mut geometry = Geometry::default();
        // In LDraw -Y is up, so the outside of the roof faces -Y.
        geometry.triangles.push(tri(a, left, b));
        geometry.triangles.push(tri(a, b, right));
        if with_ridge_line {
            geometry.lines.push(Line { slot: ColorSlot::Edge, points: [a, b] });
        }
        geometry
    }

    #[test]
    fn converts_axes_and_units() {
        assert_eq!(to_gltf_point(v(10.0, -20.0, 30.0)), [0.004, 0.008, -0.012]);
    }

    #[test]
    fn soft_edge_shares_vertices_and_normals() {
        let mesh = build(&roof(false));
        let primitive = &mesh.triangles[0];
        assert_eq!(primitive.indices.len(), 6);
        // The two ridge vertices are shared; each face adds one more.
        assert_eq!(primitive.positions.len(), 4);
        // The ridge normal points straight up in glTF space.
        let ridge = primitive.normals[primitive.indices[0] as usize];
        assert!(ridge[1] > 0.99, "{ridge:?}");
    }

    #[test]
    fn edge_line_makes_the_edge_hard() {
        let mesh = build(&roof(true));
        let primitive = &mesh.triangles[0];
        assert_eq!(primitive.positions.len(), 6);
        assert_eq!(mesh.line_count(), 1);
    }

    #[test]
    fn sharp_corner_without_edge_line_stays_hard() {
        let (a, b) = (v(0.0, 0.0, 0.0), v(10.0, 0.0, 0.0));
        let mut geometry = Geometry::default();
        geometry.triangles.push(tri(a, v(0.0, 0.0, -10.0), b));
        geometry.triangles.push(tri(a, b, v(0.0, 10.0, 0.0)));
        let mesh = build(&geometry);
        assert_eq!(mesh.triangles[0].positions.len(), 6);
    }

    #[test]
    fn nearby_points_are_welded() {
        let (a, b) = (v(0.0, 0.0, 0.0), v(10.0, 0.0, 0.0));
        let mut geometry = Geometry::default();
        geometry.triangles.push(tri(a, v(0.0, 0.0, -10.0), b));
        geometry.triangles.push(tri(v(0.001, 0.0, 0.0), v(10.001, 0.0, 0.0), v(0.0, 0.0, 10.0)));
        let mesh = build(&geometry);
        assert_eq!(mesh.triangles[0].positions.len(), 4);
    }

    #[test]
    fn degenerate_triangles_are_dropped() {
        let mut geometry = Geometry::default();
        geometry.triangles.push(tri(v(0.0, 0.0, 0.0), v(1.0, 0.0, 0.0), v(2.0, 0.0, 0.0)));
        geometry.triangles.push(tri(v(0.0, 0.0, 0.0), v(0.0, 0.0, 0.0), v(2.0, 5.0, 0.0)));
        assert!(build(&geometry).is_empty());
    }

    #[test]
    fn double_sided_triangles_get_a_back_face() {
        let mut geometry = Geometry::default();
        let mut t = tri(v(0.0, 0.0, 0.0), v(1.0, 0.0, 0.0), v(0.0, 1.0, 0.0));
        t.double_sided = true;
        geometry.triangles.push(t);
        let mesh = build(&geometry);
        assert_eq!(mesh.triangle_count(), 2);
        let normals = &mesh.triangles[0].normals;
        assert!(normals.iter().any(|n| n[2] > 0.9) && normals.iter().any(|n| n[2] < -0.9));
    }

    #[test]
    fn primitives_are_split_by_colour_slot() {
        let mut geometry = roof(true);
        geometry.triangles[1].slot = ColorSlot::Fixed(4);
        let mesh = build(&geometry);
        let slots: Vec<ColorSlot> = mesh.triangles.iter().map(|p| p.slot).collect();
        assert_eq!(slots, vec![ColorSlot::Main, ColorSlot::Fixed(4)]);
        assert_eq!(mesh.lines[0].slot, ColorSlot::Edge);
    }

    #[test]
    fn duplicate_lines_are_merged_and_conditional_lines_yield_to_edges() {
        let (a, b, c) = (v(0.0, 0.0, 0.0), v(10.0, 0.0, 0.0), v(0.0, 10.0, 0.0));
        let mut geometry = Geometry::default();
        geometry.lines.push(Line { slot: ColorSlot::Edge, points: [a, b] });
        geometry.lines.push(Line { slot: ColorSlot::Edge, points: [b, a] });
        let controls = [v(0.0, 0.0, 5.0), v(0.0, 0.0, -5.0)];
        let optional = |p, q| OptionalLine { slot: ColorSlot::Edge, points: [p, q], controls };
        geometry.optional_lines.push(optional(a, b));
        geometry.optional_lines.push(optional(a, c));
        geometry.optional_lines.push(optional(c, a));
        let mesh = build(&geometry);
        assert_eq!(mesh.line_count(), 1);
        assert_eq!(mesh.conditional_line_count(), 1);
        let conditional = &mesh.conditional_lines[0].1;
        assert_eq!(conditional.start, vec![[0.0, 0.0, 0.0]]);
        assert_eq!(conditional.end, vec![[0.0, -0.004, 0.0]]);
        assert_eq!(conditional.control0, vec![[0.0, 0.0, -0.002]]);
    }

    #[test]
    fn outward_facing_cube_has_positive_volume() {
        // A 10 LDU cube built from the same quads a certified LDraw file would give.
        let p = |x: i32, y: i32, z: i32| v(x as f64 * 10.0, y as f64 * 10.0, z as f64 * 10.0);
        let quads = [
            [p(0, 0, 0), p(0, 1, 0), p(1, 1, 0), p(1, 0, 0)], // z = 0, facing -z
            [p(0, 0, 1), p(1, 0, 1), p(1, 1, 1), p(0, 1, 1)], // z = 1, facing +z
            [p(0, 0, 0), p(1, 0, 0), p(1, 0, 1), p(0, 0, 1)], // y = 0, facing -y
            [p(0, 1, 0), p(0, 1, 1), p(1, 1, 1), p(1, 1, 0)], // y = 1, facing +y
            [p(0, 0, 0), p(0, 0, 1), p(0, 1, 1), p(0, 1, 0)], // x = 0, facing -x
            [p(1, 0, 0), p(1, 1, 0), p(1, 1, 1), p(1, 0, 1)], // x = 1, facing +x
        ];
        let mut geometry = Geometry::default();
        for q in quads {
            geometry.triangles.push(tri(q[0], q[1], q[2]));
            geometry.triangles.push(tri(q[0], q[2], q[3]));
        }
        let mesh = build(&geometry);
        let expected = (10.0 * LDU_TO_METERS).powi(3);
        assert!((mesh.signed_volume() - expected).abs() < expected * 1e-4);
        // No edge lines, but every corner is 90 degrees: nothing is smoothed.
        assert_eq!(mesh.vertex_count(), 24);
    }
}
