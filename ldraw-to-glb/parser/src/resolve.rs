use crate::library::FileSource;
use crate::math::{Transform, Vec3};
use crate::parse::{Command, LdrawFile, Winding, EDGE_COLOR, MAIN_COLOR};

/// Which colour a piece of geometry takes once the part is placed in a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ColorSlot {
    /// Colour 16: whatever colour the part is given.
    Main,
    /// Colour 24: the edge colour that belongs to the part's colour.
    Edge,
    /// A colour hard-coded in the part (prints, multi-colour parts).
    Fixed(u32),
    /// The edge colour that belongs to a hard-coded colour.
    FixedEdge(u32),
}

impl ColorSlot {
    fn from_code(code: u32, current: ColorSlot) -> ColorSlot {
        match code {
            MAIN_COLOR => current,
            EDGE_COLOR => current.edge(),
            other => ColorSlot::Fixed(other),
        }
    }

    fn edge(self) -> ColorSlot {
        match self {
            ColorSlot::Main | ColorSlot::Edge => ColorSlot::Edge,
            ColorSlot::Fixed(c) | ColorSlot::FixedEdge(c) => ColorSlot::FixedEdge(c),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Triangle {
    pub slot: ColorSlot,
    /// Counter-clockwise when seen from the outside, unless `double_sided`.
    pub points: [Vec3; 3],
    /// The winding is not trustworthy (the file, or a file on the way to it,
    /// is not BFC certified), so both faces must be drawn.
    pub double_sided: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub slot: ColorSlot,
    pub points: [Vec3; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OptionalLine {
    pub slot: ColorSlot,
    pub points: [Vec3; 2],
    pub controls: [Vec3; 2],
}

/// A file with every sub-file reference expanded, in LDraw coordinates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    pub triangles: Vec<Triangle>,
    pub lines: Vec<Line>,
    pub optional_lines: Vec<OptionalLine>,
    /// Referenced files that could not be found (deduplicated).
    pub missing: Vec<String>,
}

/// Sub-file nesting deeper than this is treated as a reference cycle.
const MAX_DEPTH: u32 = 64;

struct Context {
    transform: Transform,
    color: ColorSlot,
    /// Accumulated winding inversion: INVERTNEXT and mirroring transforms.
    invert: bool,
    /// False once any file on the way down could not vouch for its winding.
    cull: bool,
    depth: u32,
}

/// Flattens `file` and everything it references into plain geometry.
pub fn resolve(file: &LdrawFile, source: &dyn FileSource) -> Geometry {
    let mut out = Geometry::default();
    let root = Context {
        transform: Transform::IDENTITY,
        color: ColorSlot::Main,
        invert: false,
        cull: true,
        depth: 0,
    };
    walk(file, source, &root, &mut out);
    out.missing.sort();
    out.missing.dedup();
    out
}

fn walk(file: &LdrawFile, source: &dyn FileSource, ctx: &Context, out: &mut Geometry) {
    // BFC state local to this file.
    let mut certified: Option<bool> = None;
    let mut winding = Winding::Ccw;
    let mut clip = true;
    let mut invert_next = false;

    for command in &file.commands {
        if let Command::Bfc(bfc) = command {
            match bfc.certify {
                Some(value) => {
                    certified.get_or_insert(value);
                }
                // Any other BFC statement before a NOCERTIFY implies certification.
                None => {
                    certified.get_or_insert(true);
                }
            }
            if let Some(w) = bfc.winding {
                winding = w;
            }
            if let Some(c) = bfc.clip {
                clip = c;
            }
            invert_next |= bfc.invert_next;
            continue;
        }

        // Geometry before any BFC statement means the file is not certified.
        let certified = *certified.get_or_insert(false);
        let cull = ctx.cull && certified && clip;
        let flip = (winding == Winding::Cw) ^ ctx.invert;
        let at = |p: &Vec3| ctx.transform.apply(*p);

        match command {
            Command::Bfc(_) => unreachable!(),
            Command::SubFile { color, transform, file: name } => {
                let invert = ctx.invert ^ invert_next ^ (transform.determinant() < 0.0);
                invert_next = false;
                if ctx.depth >= MAX_DEPTH {
                    out.missing.push(format!("{name} (nesting too deep)"));
                    continue;
                }
                let Some(child) = source.load(name) else {
                    out.missing.push(name.clone());
                    continue;
                };
                let child_ctx = Context {
                    transform: ctx.transform.compose(transform),
                    color: ColorSlot::from_code(*color, ctx.color),
                    invert,
                    cull,
                    depth: ctx.depth + 1,
                };
                walk(&child, source, &child_ctx, out);
            }
            Command::Line { color, points } => out.lines.push(Line {
                slot: ColorSlot::from_code(*color, ctx.color),
                points: [at(&points[0]), at(&points[1])],
            }),
            Command::OptionalLine { color, points, controls } => {
                out.optional_lines.push(OptionalLine {
                    slot: ColorSlot::from_code(*color, ctx.color),
                    points: [at(&points[0]), at(&points[1])],
                    controls: [at(&controls[0]), at(&controls[1])],
                })
            }
            Command::Triangle { color, points } => {
                let slot = ColorSlot::from_code(*color, ctx.color);
                let p = [at(&points[0]), at(&points[1]), at(&points[2])];
                push_triangle(out, slot, p, flip, !cull);
            }
            Command::Quad { color, points } => {
                let slot = ColorSlot::from_code(*color, ctx.color);
                let p = [at(&points[0]), at(&points[1]), at(&points[2]), at(&points[3])];
                push_triangle(out, slot, [p[0], p[1], p[2]], flip, !cull);
                push_triangle(out, slot, [p[0], p[2], p[3]], flip, !cull);
            }
        }
    }
}

fn push_triangle(out: &mut Geometry, slot: ColorSlot, p: [Vec3; 3], flip: bool, double_sided: bool) {
    let points = if flip { [p[2], p[1], p[0]] } else { p };
    out.triangles.push(Triangle { slot, points, double_sided });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;
    use std::collections::HashMap;
    use std::sync::Arc;

    struct Files(HashMap<String, Arc<LdrawFile>>);

    impl Files {
        fn new(files: &[(&str, &str)]) -> Files {
            Files(files.iter().map(|(n, t)| (n.to_string(), Arc::new(parse(t)))).collect())
        }
    }

    impl FileSource for Files {
        fn load(&self, reference: &str) -> Option<Arc<LdrawFile>> {
            self.0.get(reference).cloned()
        }
    }

    /// A triangle in the XY plane, counter-clockwise when seen from +Z.
    const TRI: &str = "3 16 0 0 0 1 0 0 0 1 0";

    fn normal_z(t: &Triangle) -> f64 {
        (t.points[1] - t.points[0]).cross(t.points[2] - t.points[0]).z
    }

    fn resolve_text(text: &str, files: &Files) -> Geometry {
        resolve(&parse(text), files)
    }

    #[test]
    fn certified_ccw_triangle_keeps_its_winding() {
        let g = resolve_text(&format!("0 BFC CERTIFY CCW\n{TRI}"), &Files::new(&[]));
        assert_eq!(g.triangles.len(), 1);
        assert!(normal_z(&g.triangles[0]) > 0.0);
        assert!(!g.triangles[0].double_sided);
    }

    #[test]
    fn cw_file_is_flipped_to_ccw() {
        let g = resolve_text(&format!("0 BFC CERTIFY CW\n{TRI}"), &Files::new(&[]));
        assert!(normal_z(&g.triangles[0]) < 0.0);
    }

    #[test]
    fn uncertified_geometry_is_double_sided() {
        let g = resolve_text(TRI, &Files::new(&[]));
        assert!(g.triangles[0].double_sided);
        // ...and so is certified geometry reached through an uncertified file.
        let files = Files::new(&[("child.dat", &format!("0 BFC CERTIFY CCW\n{TRI}"))]);
        let g = resolve_text("1 16 0 0 0 1 0 0 0 1 0 0 0 1 child.dat", &files);
        assert!(g.triangles[0].double_sided);
    }

    #[test]
    fn noclip_section_is_double_sided() {
        let text = format!("0 BFC CERTIFY CCW\n0 BFC NOCLIP\n{TRI}\n0 BFC CLIP\n{TRI}");
        let g = resolve_text(&text, &Files::new(&[]));
        assert!(g.triangles[0].double_sided);
        assert!(!g.triangles[1].double_sided);
    }

    #[test]
    fn invertnext_flips_only_the_next_reference() {
        let files = Files::new(&[("child.dat", &format!("0 BFC CERTIFY CCW\n{TRI}"))]);
        let reference = "1 16 0 0 0 1 0 0 0 1 0 0 0 1 child.dat";
        let text = format!("0 BFC CERTIFY CCW\n0 BFC INVERTNEXT\n{reference}\n{reference}");
        let g = resolve_text(&text, &files);
        assert!(normal_z(&g.triangles[0]) < 0.0);
        assert!(normal_z(&g.triangles[1]) > 0.0);
    }

    #[test]
    fn mirroring_transform_keeps_faces_pointing_outwards() {
        let files = Files::new(&[("child.dat", &format!("0 BFC CERTIFY CCW\n{TRI}"))]);
        // Mirror in X: the triangle stays in the XY plane and must still face +Z.
        let g = resolve_text("0 BFC CERTIFY CCW\n1 16 0 0 0 -1 0 0 0 1 0 0 0 1 child.dat", &files);
        assert!(normal_z(&g.triangles[0]) > 0.0);
        assert_eq!(g.triangles[0].points.iter().map(|p| p.x).fold(0.0, f64::min), -1.0);
        // Mirror in Z flips the face, so its normal must follow to -Z.
        let g = resolve_text("0 BFC CERTIFY CCW\n1 16 0 0 0 1 0 0 0 1 0 0 0 -1 child.dat", &files);
        assert!(normal_z(&g.triangles[0]) < 0.0);
    }

    #[test]
    fn two_mirrors_and_an_invertnext_combine() {
        let files = Files::new(&[
            ("leaf.dat", &format!("0 BFC CERTIFY CCW\n{TRI}")),
            ("mid.dat", "0 BFC CERTIFY CCW\n1 16 0 0 0 -1 0 0 0 1 0 0 0 1 leaf.dat"),
        ]);
        let text = "0 BFC CERTIFY CCW\n0 BFC INVERTNEXT\n1 16 0 0 0 -1 0 0 0 1 0 0 0 1 mid.dat";
        let g = resolve_text(text, &files);
        assert!(normal_z(&g.triangles[0]) < 0.0);
    }

    #[test]
    fn transforms_accumulate() {
        let files = Files::new(&[
            ("leaf.dat", "0 BFC CERTIFY CCW\n2 24 1 0 0 2 0 0"),
            ("mid.dat", "0 BFC CERTIFY CCW\n1 16 0 10 0 1 0 0 0 1 0 0 0 1 leaf.dat"),
        ]);
        let g = resolve_text("1 16 100 0 0 2 0 0 0 2 0 0 0 2 mid.dat", &files);
        assert_eq!(g.lines[0].points[0], Vec3::new(102.0, 20.0, 0.0));
        assert_eq!(g.lines[0].points[1], Vec3::new(104.0, 20.0, 0.0));
    }

    #[test]
    fn colours_are_inherited() {
        let leaf = format!("0 BFC CERTIFY CCW\n{TRI}\n2 24 0 0 0 1 0 0\n3 4 0 0 0 1 0 0 0 1 0");
        let files = Files::new(&[("leaf.dat", &leaf)]);
        let text = "0 BFC CERTIFY CCW\n\
                    1 16 0 0 0 1 0 0 0 1 0 0 0 1 leaf.dat\n\
                    1 15 0 0 0 1 0 0 0 1 0 0 0 1 leaf.dat";
        let g = resolve_text(text, &files);
        let slots: Vec<ColorSlot> = g.triangles.iter().map(|t| t.slot).collect();
        assert_eq!(
            slots,
            vec![ColorSlot::Main, ColorSlot::Fixed(4), ColorSlot::Fixed(15), ColorSlot::Fixed(4)]
        );
        assert_eq!(g.lines[0].slot, ColorSlot::Edge);
        assert_eq!(g.lines[1].slot, ColorSlot::FixedEdge(15));
    }

    #[test]
    fn quads_become_two_triangles_with_the_same_facing() {
        let g = resolve_text("0 BFC CERTIFY CW\n4 16 0 0 0 1 0 0 1 1 0 0 1 0", &Files::new(&[]));
        assert_eq!(g.triangles.len(), 2);
        assert!(g.triangles.iter().all(|t| normal_z(t) < 0.0));
    }

    #[test]
    fn missing_files_are_reported_once() {
        let reference = "1 16 0 0 0 1 0 0 0 1 0 0 0 1 nope.dat";
        let g = resolve_text(&format!("{reference}\n{reference}"), &Files::new(&[]));
        assert_eq!(g.missing, vec!["nope.dat".to_string()]);
    }

    #[test]
    fn reference_cycles_terminate() {
        let files = Files::new(&[("loop.dat", "1 16 0 0 0 1 0 0 0 1 0 0 0 1 loop.dat")]);
        let g = resolve_text("1 16 0 0 0 1 0 0 0 1 0 0 0 1 loop.dat", &files);
        assert_eq!(g.missing.len(), 1);
    }
}
