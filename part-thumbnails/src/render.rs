//! A small software renderer: orthographic camera, z-buffer, smooth shading,
//! edge lines, and supersampling for anti-aliasing.

use std::collections::HashMap;

use crate::glb::{Material, Part};

type V3 = [f32; 3];

/// Linear RGB of silhouette lines when the part defines no edge colour.
const DEFAULT_EDGE_COLOR: [f32; 3] = [0.033, 0.033, 0.033];

/// The LDraw unit; a stud is 20 of them apart from the next.
const LDU_IN_METRES: f32 = 0.0004;

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalize(a: V3) -> V3 {
    let length = dot(a, a).sqrt();
    if length > 0.0 {
        [a[0] / length, a[1] / length, a[2] / length]
    } else {
        a
    }
}

/// `a * x + b * y + c * z`
fn combine(a: V3, x: f32, b: V3, y: f32, c: V3, z: f32) -> V3 {
    [
        a[0] * x + b[0] * y + c[0] * z,
        a[1] * x + b[1] * y + c[1] * z,
        a[2] * x + b[2] * y + c[2] * z,
    ]
}

pub struct Options {
    /// Width and height of the image in pixels.
    pub size: usize,
    /// The scene is drawn this many times larger and scaled down.
    pub supersample: usize,
    /// Linear RGB used for the part's own colour (material `ldraw:16`).
    pub main_color: [f32; 3],
    /// Empty border, as a fraction of the image size.
    pub margin: f32,
    /// Width of edge lines, in pixels of the final image.
    pub line_width: f32,
    /// Camera position: degrees to the right of straight ahead, and above the horizon.
    pub longitude: f32,
    pub latitude: f32,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            size: 256,
            supersample: 3,
            main_color: srgb_to_linear([0xBF, 0xC4, 0xC8]),
            margin: 0.04,
            line_width: 1.1,
            longitude: 35.0,
            latitude: 30.0,
        }
    }
}

pub fn srgb_to_linear(rgb: [u8; 3]) -> [f32; 3] {
    rgb.map(|channel| {
        let c = channel as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    })
}

fn linear_to_srgb(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

/// Orthographic camera looking at the origin. glTF space: +Y up, +Z front.
struct Camera {
    right: V3,
    up: V3,
    /// Unit vector from the scene towards the camera; depth grows along it.
    toward: V3,
}

impl Camera {
    fn new(longitude: f32, latitude: f32) -> Camera {
        let (lon, lat) = (longitude.to_radians(), latitude.to_radians());
        let toward = [lon.sin() * lat.cos(), lat.sin(), lon.cos() * lat.cos()];
        let right = normalize(cross([0.0, 1.0, 0.0], toward));
        let up = cross(toward, right);
        Camera { right, up, toward }
    }

    /// (horizontal, vertical, depth); larger depth is nearer the camera.
    fn project(&self, p: V3) -> V3 {
        [dot(p, self.right), dot(p, self.up), dot(p, self.toward)]
    }
}

struct Lights {
    key: V3,
    fill: V3,
}

impl Lights {
    /// Fixed relative to the camera: the key light comes from the upper left.
    fn new(camera: &Camera) -> Lights {
        Lights {
            key: normalize(combine(camera.right, -0.6, camera.up, 0.6, camera.toward, 0.55)),
            fill: normalize(combine(camera.right, 0.8, camera.up, 0.1, camera.toward, 0.5)),
        }
    }

    fn shade(&self, normal: V3) -> f32 {
        0.40 + 0.62 * dot(normal, self.key).max(0.0) + 0.12 * dot(normal, self.fill).max(0.0)
    }
}

struct Canvas {
    size: usize,
    depth: Vec<f32>,
    /// Linear RGB and coverage.
    color: Vec<[f32; 4]>,
    /// Edge lines are collected here and laid over the picture in one go, so
    /// that overlapping segments do not darken each other.
    line_layer: Vec<Option<[f32; 3]>>,
}

/// Signed area of the parallelogram spanned by `b - a` and `c - a`.
fn edge(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

impl Canvas {
    fn new(size: usize) -> Canvas {
        Canvas {
            size,
            depth: vec![f32::NEG_INFINITY; size * size],
            color: vec![[0.0; 4]; size * size],
            line_layer: vec![None; size * size],
        }
    }

    /// Calls `pixel(index, depth, barycentric)` for every pixel centre inside
    /// the triangle. Points are (x, y, depth) in canvas pixels.
    fn rasterize(&mut self, p: [V3; 3], mut pixel: impl FnMut(&mut Canvas, usize, f32, [f32; 3])) {
        let xy = |i: usize| [p[i][0], p[i][1]];
        let area = edge(xy(0), xy(1), xy(2));
        if area.abs() < 1e-9 {
            return;
        }
        let limit = self.size as f32 - 1.0;
        let min_x = p.iter().map(|v| v[0]).fold(f32::INFINITY, f32::min).floor().max(0.0);
        let max_x = p.iter().map(|v| v[0]).fold(f32::NEG_INFINITY, f32::max).ceil().min(limit);
        let min_y = p.iter().map(|v| v[1]).fold(f32::INFINITY, f32::min).floor().max(0.0);
        let max_y = p.iter().map(|v| v[1]).fold(f32::NEG_INFINITY, f32::max).ceil().min(limit);
        if min_x > max_x || min_y > max_y {
            return;
        }
        for y in min_y as usize..=max_y as usize {
            for x in min_x as usize..=max_x as usize {
                let c = [x as f32 + 0.5, y as f32 + 0.5];
                let b = [
                    edge(xy(1), xy(2), c) / area,
                    edge(xy(2), xy(0), c) / area,
                    edge(xy(0), xy(1), c) / area,
                ];
                if b[0] < 0.0 || b[1] < 0.0 || b[2] < 0.0 {
                    continue;
                }
                let depth = b[0] * p[0][2] + b[1] * p[1][2] + b[2] * p[2][2];
                pixel(self, y * self.size + x, depth, b);
            }
        }
    }

    /// A line drawn as a thin rectangle that sits just in front of the surface it lies on.
    fn line(&mut self, a: V3, b: V3, half_width: f32, bias: f32, color: [f32; 3]) {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = (dx * dx + dy * dy).sqrt();
        // A line seen end-on still marks a point.
        let (ux, uy) = if length > 1e-6 { (dx / length, dy / length) } else { (1.0, 0.0) };
        let (nx, ny) = (-uy * half_width, ux * half_width);
        // Square caps, so consecutive segments join without gaps.
        let (cx, cy) = (ux * half_width, uy * half_width);
        let corners = [
            [a[0] - cx + nx, a[1] - cy + ny, a[2]],
            [a[0] - cx - nx, a[1] - cy - ny, a[2]],
            [b[0] + cx - nx, b[1] + cy - ny, b[2]],
            [b[0] + cx + nx, b[1] + cy + ny, b[2]],
        ];
        for triangle in [[0, 1, 2], [0, 2, 3]] {
            self.rasterize(triangle.map(|i| corners[i]), |canvas, index, depth, _| {
                if depth + bias >= canvas.depth[index] {
                    canvas.line_layer[index] = Some(color);
                }
            });
        }
    }

    /// Blends the collected lines over the picture with the given opacity.
    fn composite_lines(&mut self, opacity: f32) {
        for (pixel, line) in self.color.iter_mut().zip(&self.line_layer) {
            if let Some(line) = line {
                let under = pixel[3] * (1.0 - opacity);
                let coverage = opacity + under;
                for i in 0..3 {
                    pixel[i] = (line[i] * opacity + pixel[i] * under) / coverage;
                }
                pixel[3] = coverage;
            }
        }
    }

    /// Averages `factor` x `factor` blocks into sRGB RGBA bytes.
    fn downsample(&self, factor: usize) -> Vec<u8> {
        let out_size = self.size / factor;
        let samples = (factor * factor) as f32;
        let mut out = Vec::with_capacity(out_size * out_size * 4);
        for y in 0..out_size {
            for x in 0..out_size {
                let mut sum = [0.0f32; 4];
                for sy in 0..factor {
                    let row = (y * factor + sy) * self.size + x * factor;
                    for c in &self.color[row..row + factor] {
                        sum[0] += c[0] * c[3];
                        sum[1] += c[1] * c[3];
                        sum[2] += c[2] * c[3];
                        sum[3] += c[3];
                    }
                }
                if sum[3] > 0.0 {
                    out.extend_from_slice(&[
                        linear_to_srgb(sum[0] / sum[3]),
                        linear_to_srgb(sum[1] / sum[3]),
                        linear_to_srgb(sum[2] / sum[3]),
                        (sum[3] / samples * 255.0).round() as u8,
                    ]);
                } else {
                    out.extend_from_slice(&[0, 0, 0, 0]);
                }
            }
        }
        out
    }
}

/// Edges where a surface turns away from the camera: the outline of a
/// cylinder, the rim of a dome. `points` are the corners of every triangle in
/// canvas space, three per triangle.
///
/// An edge shared by two triangles is on the silhouette when, on screen, both
/// triangles lie on the same side of it, meaning the surface folds back behind
/// itself there. This is the test LDraw's conditional lines encode, worked
/// out from the mesh instead of read from the file.
fn silhouette_edges(points: &[V3]) -> Vec<(V3, V3)> {
    // Edge (as two exact positions) -> the vertices opposite it, up to two.
    type Key = ([u32; 3], [u32; 3]);
    let bits = |p: V3| p.map(f32::to_bits);
    let mut edges: HashMap<Key, (V3, V3, Vec<V3>)> = HashMap::new();
    for triangle in points.chunks_exact(3) {
        for corner in 0..3 {
            let (a, b) = (triangle[corner], triangle[(corner + 1) % 3]);
            let opposite = triangle[(corner + 2) % 3];
            let key = if bits(a) <= bits(b) { (bits(a), bits(b)) } else { (bits(b), bits(a)) };
            let entry = edges.entry(key).or_insert_with(|| (a, b, Vec::new()));
            // Double-sided surfaces list every triangle twice; count each once.
            if !entry.2.iter().any(|seen| bits(*seen) == bits(opposite)) {
                entry.2.push(opposite);
            }
        }
    }
    let xy = |p: V3| [p[0], p[1]];
    let mut found: Vec<(V3, V3)> = edges
        .into_values()
        .filter(|(a, b, opposite)| {
            opposite.len() == 2
                && edge(xy(*a), xy(*b), xy(opposite[0])) * edge(xy(*a), xy(*b), xy(opposite[1])) > 0.0
        })
        .map(|(a, b, _)| (a, b))
        .collect();
    // Keep the output independent of hash order.
    found.sort_by(|p, q| (bits(p.0), bits(p.1)).cmp(&(bits(q.0), bits(q.1))));
    found
}

/// Renders the part as `size` x `size` RGBA (sRGB, straight alpha) with a
/// transparent background. Returns `None` if the part has nothing to draw.
pub fn render(part: &Part, options: &Options) -> Option<Vec<u8>> {
    let camera = Camera::new(options.longitude, options.latitude);
    let lights = Lights::new(&camera);

    // Fit everything that will be drawn into the image.
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    let drawn = part
        .triangles
        .iter()
        .flat_map(|t| t.positions.iter())
        .chain(part.lines.iter().flat_map(|l| l.positions.iter()));
    for position in drawn {
        let p = camera.project(*position);
        for axis in 0..2 {
            min[axis] = min[axis].min(p[axis]);
            max[axis] = max[axis].max(p[axis]);
        }
    }
    if min[0] > max[0] {
        return None;
    }

    let canvas_size = options.size * options.supersample;
    let extent = (max[0] - min[0]).max(max[1] - min[1]).max(1e-6);
    let scale = canvas_size as f32 * (1.0 - 2.0 * options.margin) / extent;
    let centre = [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0];
    let half = canvas_size as f32 / 2.0;
    let to_canvas = |position: V3| -> V3 {
        let p = camera.project(position);
        [(p[0] - centre[0]) * scale + half, half - (p[1] - centre[1]) * scale, p[2]]
    };

    let color_of = |material: &Material| -> [f32; 4] {
        if material.name == "ldraw:16" {
            let c = options.main_color;
            [c[0], c[1], c[2], 1.0]
        } else {
            material.color
        }
    };

    let mut canvas = Canvas::new(canvas_size);

    // Opaque surfaces first, then translucent ones blended over them.
    for translucent_pass in [false, true] {
        for triangles in &part.triangles {
            let base = color_of(&part.materials[triangles.material]);
            if (base[3] < 0.999) != translucent_pass {
                continue;
            }
            for t in triangles.indices.chunks_exact(3) {
                let corner = |i: usize| t[i] as usize;
                let points = [0, 1, 2].map(|i| to_canvas(triangles.positions[corner(i)]));
                let normals = [0, 1, 2].map(|i| triangles.normals[corner(i)]);
                canvas.rasterize(points, |canvas, index, depth, b| {
                    if depth <= canvas.depth[index] {
                        return;
                    }
                    let mut normal = normalize(combine(normals[0], b[0], normals[1], b[1], normals[2], b[2]));
                    // Surfaces seen from behind (open parts) are lit like their front.
                    if dot(normal, camera.toward) < 0.0 {
                        normal = normal.map(|c| -c);
                    }
                    let light = lights.shade(normal);
                    let lit = [base[0] * light, base[1] * light, base[2] * light];
                    if translucent_pass {
                        let under = canvas.color[index];
                        let alpha = base[3];
                        let coverage = alpha + under[3] * (1.0 - alpha);
                        let mix = |i: usize| {
                            (lit[i] * alpha + under[i] * under[3] * (1.0 - alpha)) / coverage.max(1e-6)
                        };
                        canvas.color[index] = [mix(0), mix(1), mix(2), coverage];
                    } else {
                        canvas.depth[index] = depth;
                        canvas.color[index] = [lit[0], lit[1], lit[2], 1.0];
                    }
                });
            }
        }
    }

    // Lines must win against the surface they lie on, but not against
    // surfaces clearly in front of them.
    let half_width = options.line_width * options.supersample as f32 / 2.0;
    let bias = 2.5 / scale + 0.00004;

    for lines in &part.lines {
        let color = color_of(&part.materials[lines.material]);
        for segment in lines.indices.chunks_exact(2) {
            let a = to_canvas(lines.positions[segment[0] as usize]);
            let b = to_canvas(lines.positions[segment[1] as usize]);
            canvas.line(a, b, half_width, bias, [color[0], color[1], color[2]]);
        }
    }
    // Silhouettes of curved surfaces, in the part's edge colour.
    let outline = part
        .materials
        .iter()
        .find(|m| m.name == "ldraw:24")
        .map(|m| [m.color[0], m.color[1], m.color[2]])
        .unwrap_or(DEFAULT_EDGE_COLOR);
    let corners: Vec<V3> = part
        .triangles
        .iter()
        .flat_map(|t| t.indices.iter().map(|i| to_canvas(t.positions[*i as usize])))
        .collect();
    for (a, b) in silhouette_edges(&corners) {
        canvas.line(a, b, half_width, bias, outline);
    }

    // On big parts the lines of every stud would merge into a dark smear,
    // so lines fade as the part's details shrink below a few pixels.
    let pixels_per_ldu = scale / options.supersample as f32 * LDU_IN_METRES;
    canvas.composite_lines((pixels_per_ldu / 1.2).clamp(0.2, 1.0));

    Some(canvas.downsample(options.supersample))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glb::{Lines, Triangles};

    fn front_camera() -> Options {
        Options { size: 32, supersample: 2, longitude: 0.0, latitude: 0.0, ..Options::default() }
    }

    fn material(name: &str, color: [f32; 4]) -> Material {
        Material { name: name.to_string(), color }
    }

    /// A square in the XY plane at depth `z`, facing the front camera.
    fn square(material: usize, half: f32, z: f32) -> Triangles {
        Triangles {
            material,
            positions: vec![[-half, -half, z], [half, -half, z], [half, half, z], [-half, half, z]],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
        }
    }

    fn pixel(image: &[u8], size: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * size + x) * 4;
        [image[i], image[i + 1], image[i + 2], image[i + 3]]
    }

    #[test]
    fn camera_axes_are_orthonormal_and_default_view_is_from_the_front() {
        let front = Camera::new(0.0, 0.0);
        assert_eq!(front.project([1.0, 2.0, 3.0]), [1.0, 2.0, 3.0]);
        let tilted = Camera::new(35.0, 30.0);
        assert!(dot(tilted.right, tilted.up).abs() < 1e-6);
        assert!(dot(tilted.right, tilted.toward).abs() < 1e-6);
        assert!((dot(tilted.up, tilted.up) - 1.0).abs() < 1e-6);
        // The camera sits in front of, to the right of and above the part.
        assert!(tilted.toward.iter().all(|c| *c > 0.0));
    }

    #[test]
    fn part_fills_the_image_inside_the_margin() {
        let part = Part {
            materials: vec![material("ldraw:16", [1.0; 4])],
            triangles: vec![square(0, 0.01, 0.0)],
            ..Part::default()
        };
        let image = render(&part, &front_camera()).unwrap();
        assert_eq!(image.len(), 32 * 32 * 4);
        assert_eq!(pixel(&image, 32, 16, 16)[3], 255);
        assert_eq!(pixel(&image, 32, 3, 16)[3], 255);
        // The 4% margin stays transparent.
        assert_eq!(pixel(&image, 32, 0, 16)[3], 0);
        assert_eq!(pixel(&image, 32, 16, 31)[3], 0);
    }

    #[test]
    fn main_colour_comes_from_the_options_and_fixed_colours_from_the_file() {
        let options = Options { main_color: [1.0, 0.0, 0.0], ..front_camera() };
        let part = Part {
            materials: vec![material("ldraw:16", [0.0, 0.0, 1.0, 1.0]), material("ldraw:2", [0.0, 1.0, 0.0, 1.0])],
            triangles: vec![square(0, 0.01, 0.0), square(1, 0.004, 0.001)],
            ..Part::default()
        };
        let image = render(&part, &options).unwrap();
        let outer = pixel(&image, 32, 4, 4);
        assert!(outer[0] > 100 && outer[1] == 0 && outer[2] == 0, "{outer:?}");
        // The smaller green square is nearer the camera and hides the red one.
        let inner = pixel(&image, 32, 16, 16);
        assert!(inner[1] > 100 && inner[0] == 0, "{inner:?}");
    }

    #[test]
    fn nearer_surface_wins_regardless_of_drawing_order() {
        let materials = vec![material("a", [1.0, 0.0, 0.0, 1.0]), material("b", [0.0, 1.0, 0.0, 1.0])];
        for order in [[0, 1], [1, 0]] {
            let squares = [square(0, 0.01, 0.0), square(1, 0.01, 0.002)];
            let mut triangles: Vec<Triangles> = squares.into_iter().collect();
            if order == [1, 0] {
                triangles.reverse();
            }
            let part = Part { materials: materials.clone(), triangles, ..Part::default() };
            let image = render(&part, &front_camera()).unwrap();
            let centre = pixel(&image, 32, 16, 16);
            assert!(centre[1] > 100 && centre[0] == 0, "{centre:?}");
        }
    }

    #[test]
    fn translucent_surface_blends_with_what_is_behind_it() {
        let part = Part {
            materials: vec![material("back", [1.0, 0.0, 0.0, 1.0]), material("glass", [0.0, 0.0, 1.0, 0.5])],
            triangles: vec![square(1, 0.01, 0.002), square(0, 0.01, 0.0)],
            ..Part::default()
        };
        let image = render(&part, &front_camera()).unwrap();
        let centre = pixel(&image, 32, 16, 16);
        assert!(centre[0] > 50 && centre[2] > 50 && centre[3] == 255, "{centre:?}");
    }

    #[test]
    fn edge_lines_show_on_their_surface_but_not_through_nearer_ones() {
        // A part this small is drawn large enough for lines at full strength.
        let line = |z: f32| Lines {
            material: 1,
            positions: vec![[-0.002, 0.0, z], [0.002, 0.0, z]],
            indices: vec![0, 1],
        };
        let materials = vec![material("ldraw:16", [1.0; 4]), material("ldraw:24", [0.0, 0.0, 0.0, 1.0])];
        let on_surface = Part {
            materials: materials.clone(),
            triangles: vec![square(0, 0.002, 0.0)],
            lines: vec![line(0.0)],
            ..Part::default()
        };
        let image = render(&on_surface, &front_camera()).unwrap();
        // The line straddles two pixel rows, so each is about half covered.
        let (on_line, off_line) = (pixel(&image, 32, 16, 16)[0], pixel(&image, 32, 16, 8)[0]);
        assert!(off_line > 150 && on_line + 30 < off_line, "{on_line} vs {off_line}");

        let behind = Part {
            materials,
            triangles: vec![square(0, 0.002, 0.0)],
            lines: vec![line(-0.001)],
            ..Part::default()
        };
        let image = render(&behind, &front_camera()).unwrap();
        assert_eq!(pixel(&image, 32, 16, 16)[0], off_line);
    }

    #[test]
    fn silhouette_is_where_two_triangles_fold_onto_the_same_side() {
        let (a, b) = ([0.0, 0.0, 0.0], [0.0, 10.0, 0.0]);
        let (left, right, behind) = ([-5.0, 5.0, 0.0], [5.0, 5.0, 0.0], [3.0, 5.0, -4.0]);
        // A flat pair: the shared edge is inside the surface.
        assert!(silhouette_edges(&[a, b, left, b, a, right]).is_empty());
        // The second triangle folds back behind the first: the edge is an outline.
        assert_eq!(silhouette_edges(&[a, b, right, b, a, behind]), vec![(a, b)]);
        // An edge with a single triangle is a border, not a fold.
        assert!(silhouette_edges(&[a, b, right]).is_empty());
        // The same triangle listed twice (double-sided) is still one triangle.
        assert!(silhouette_edges(&[a, b, right, right, b, a]).is_empty());
    }

    #[test]
    fn curved_surface_gets_an_outline_without_conditional_lines() {
        // A half cylinder of 8 facets around the Y axis, bulging towards the camera.
        let (radius, height, facets) = (0.004f32, 0.004f32, 8);
        let mut triangles = Triangles::default();
        for i in 0..=facets {
            // Offset a little so that no facet is seen exactly edge-on.
            let angle = std::f32::consts::PI * (i as f32 / facets as f32 - 0.5) * 1.6 + 0.1;
            let (x, z) = (radius * angle.sin(), radius * angle.cos());
            let normal = [angle.sin(), 0.0, angle.cos()];
            triangles.positions.extend([[x, -height, z], [x, height, z]]);
            triangles.normals.extend([normal, normal]);
        }
        for i in 0..facets as u32 {
            let k = i * 2;
            triangles.indices.extend([k, k + 2, k + 1, k + 1, k + 2, k + 3]);
        }
        let part = Part {
            materials: vec![material("ldraw:16", [1.0; 4])],
            triangles: vec![triangles],
            ..Part::default()
        };
        // 1.6 * 90 = 144 degrees each way: the surface wraps past the sides.
        let image = render(&part, &Options { size: 64, ..front_camera() }).unwrap();
        let row: Vec<u8> = (0..64).map(|x| pixel(&image, 64, x, 32)[0]).collect();
        let centre = row[32];
        let darkest_left = *row[..20].iter().filter(|v| **v > 0).min().unwrap();
        assert!(centre > 150 && darkest_left + 60 < centre, "{row:?}");
    }

    #[test]
    fn empty_part_renders_nothing() {
        assert!(render(&Part::default(), &Options::default()).is_none());
    }

    #[test]
    fn colour_conversion_round_trips() {
        for value in [0u8, 1, 64, 128, 200, 255] {
            assert_eq!(linear_to_srgb(srgb_to_linear([value; 3])[0]), value);
        }
    }
}
