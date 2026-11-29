//! One place where a part connects to another, as the shadow library
//! describes it: a stud, the hole a stud goes into, a pin, a clip.
//!
//! Everything here is in LDraw space (LDU, -Y up), relative to the file the
//! snap was written for. A shape runs from its position along the negative Y
//! axis of its own orientation: a stud on top of a brick has the identity
//! orientation and rises from its position.

use std::collections::BTreeMap;

use ldraw_parser::{Transform, Vec3};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gender {
    /// Something that goes into something else: a stud, a pin, an axle.
    Male,
    /// What it goes into.
    Female,
}

impl Gender {
    pub fn letter(self) -> &'static str {
        match self {
            Gender::Male => "M",
            Gender::Female => "F",
        }
    }
}

/// Which ends of a cylinder are closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caps {
    None,
    /// The end the shape starts from: the bottom of a stud.
    A,
    /// The far end: the roof of the hole a stud goes into.
    B,
    Two,
}

impl Caps {
    pub fn name(self) -> &'static str {
        match self {
            Caps::None => "none",
            Caps::A => "A",
            Caps::B => "B",
            Caps::Two => "two",
        }
    }
}

/// One stretch of a cylinder: its cross-section, and how far it goes on.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    /// `R` round, `A` axle, `S` square; `_L` and `L_` are a rim that gives
    /// way, belonging to the section before or after.
    pub shape: String,
    pub radius: f64,
    pub length: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Cylinder { gender: Gender, sections: Vec<Section>, caps: Caps },
    /// A clip. It takes a bar, which is a male cylinder.
    Clip { radius: f64, length: f64 },
    /// The interlocking fingers of a hinge. `first` is the gender of the first
    /// one; the radius is that of their tips, where the shadow file gives it.
    Fingers { first: Gender, widths: Vec<f64>, radius: Option<f64> },
    /// Anything else. It fits only another of the same group; the bounding
    /// shape is kept as the shadow library writes it (`box 10 8 10`).
    Generic { gender: Gender, bounding: Vec<String> },
    Sphere { gender: Gender, radius: f64 },
}

/// When a snap written for one file still holds in a file that uses that
/// one at another size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaleRule {
    /// Not at any other size.
    None,
    /// If only its length changed.
    YOnly,
    /// If only its radius changed, the same in both directions.
    ROnly,
    /// If either of those.
    YAndR,
}

/// A snap repeated at even steps along its own X, Y and Z axes, starting at
/// its position. Most grids are rows of studs and have one layer: a count of
/// 1 along Y.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub count: [u32; 3],
    pub step: [f64; 3],
}

impl Grid {
    /// Rows along X and Z, in one layer.
    pub fn flat(count: [u32; 2], step: [f64; 2]) -> Grid {
        Grid { count: [count[0], 1, count[1]], step: [step[0], 0.0, step[1]] }
    }

    /// How far each place is from the first, in the snap's own axes.
    pub fn offsets(&self) -> impl Iterator<Item = [f64; 3]> + '_ {
        let [nx, ny, nz] = self.count;
        (0..nx).flat_map(move |i| {
            (0..ny).flat_map(move |j| {
                (0..nz).map(move |k| [i as f64 * self.step[0], j as f64 * self.step[1], k as f64 * self.step[2]])
            })
        })
    }
}

/// What becomes of a snap in a file that uses the one it was written for mirrored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MirrorRule {
    /// It is not there.
    Lost,
    /// It is there, with its own X axis turned round to make a rotation of
    /// its orientation again.
    FlipX,
    /// The same, by its Z axis. The two differ only for a shape that is not
    /// the same all the way round.
    FlipZ,
}

/// Why a snap did not come along into a file that references the one it was written for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropped {
    /// The reference changes its size in a way its rule does not allow.
    Scaled,
    /// The reference mirrors it, and it is not a shape that can be mirrored.
    Mirrored,
    /// The reference skews it: what comes out is no longer the shape.
    Sheared,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snap {
    pub shape: Shape,
    pub pos: Vec3,
    /// Row-major, as LDraw writes a matrix. Always a rotation: no scale, no mirror.
    pub ori: [f64; 9],
    pub grid: Option<Grid>,
    /// The shape lies half to each side of its position, instead of starting at it.
    pub center: bool,
    /// Parts joined here can slide along the shape.
    pub slide: bool,
    /// Fits only a snap of the same group.
    pub group: Option<String>,
    /// The names a `SNAP_CLEAR` can remove it by, in lowercase: its own, and
    /// those of the includes that brought it.
    pub ids: Vec<String>,
    pub scale: ScaleRule,
    pub mirror: MirrorRule,
    /// It came from a file this one references, and was not written for this one.
    pub inherited: bool,
    /// Properties this program does not know, kept as they were written.
    pub extra: BTreeMap<String, String>,
}

pub const IDENTITY: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// Sizes within this of each other are the same size. Rotations in LDraw
/// files are often written to three decimals, which leaves an axis up to
/// half a percent off its length; sizes that are meant differ by far more.
const SAME_SIZE: f64 = 1e-2;
/// Axes whose directions agree by less than this are square to each other.
/// The same rounding puts them a few thousandths off; a reference that
/// really skews its file is off by tenths.
const SQUARE: f64 = 2e-2;

/// The three axes of an orientation: its columns.
pub fn axes(ori: &[f64; 9]) -> [Vec3; 3] {
    [
        Vec3::new(ori[0], ori[3], ori[6]),
        Vec3::new(ori[1], ori[4], ori[7]),
        Vec3::new(ori[2], ori[5], ori[8]),
    ]
}

fn from_axes(a: Vec3, b: Vec3, c: Vec3) -> [f64; 9] {
    [a.x, b.x, c.x, a.y, b.y, c.y, a.z, b.z, c.z]
}

impl Snap {
    /// The position of each repetition of the snap; one, without a grid.
    pub fn points(&self) -> Vec<Vec3> {
        let Some(grid) = &self.grid else { return vec![self.pos] };
        let [x, y, z] = axes(&self.ori);
        grid.offsets().map(|[dx, dy, dz]| self.pos + x * dx + y * dy + z * dz).collect()
    }

    /// The snap as it is in a file that references this one through
    /// `transform`, or the reason it is not there.
    pub fn transformed(&self, transform: &Transform) -> Result<Snap, Dropped> {
        let moved = Transform { m: transform.m, t: Vec3::ZERO };
        let [x, y, z] = axes(&self.ori).map(|axis| moved.apply(axis));
        let (sx, sy, sz) = (x.length(), y.length(), z.length());
        if sx < 1e-9 || sy < 1e-9 || sz < 1e-9 {
            return Err(Dropped::Sheared);
        }
        let (mut x, y, mut z) = (x * (1.0 / sx), y * (1.0 / sy), z * (1.0 / sz));
        if x.dot(y).abs() > SQUARE || y.dot(z).abs() > SQUARE || x.dot(z).abs() > SQUARE {
            return Err(Dropped::Sheared);
        }
        // Exactly square from here on, about the axis the shape runs along:
        // what is passed on to the next file up must not drift further.
        let handed = if x.cross(y).dot(z) < 0.0 { -1.0 } else { 1.0 };
        x = (x - y * x.dot(y)).normalized();
        z = x.cross(y) * handed;

        let same = |a: f64, b: f64| (a - b).abs() <= SAME_SIZE * a.max(b);
        let longer = !same(sy, 1.0);
        let wider = !same(sx, 1.0) || !same(sz, 1.0);
        let round = same(sx, sz);
        let allowed = match self.scale {
            ScaleRule::None => !longer && !wider,
            ScaleRule::YOnly => !wider,
            ScaleRule::ROnly => !longer && round,
            ScaleRule::YAndR => round,
        };
        if !allowed {
            return Err(Dropped::Scaled);
        }

        let mut snap = self.clone();
        if longer || wider {
            // An exact 1 where nothing changed, so that no rounding creeps in.
            let along = if longer { sy } else { 1.0 };
            let across = if wider { sx } else { 1.0 };
            snap.shape = resize(&self.shape, across, along).ok_or(Dropped::Scaled)?;
            if let Some(grid) = &mut snap.grid {
                grid.step[0] *= if wider { sx } else { 1.0 };
                grid.step[1] *= along;
                grid.step[2] *= if wider { sz } else { 1.0 };
            }
        }

        // A mirror leaves the three axes left-handed, which no rotation is.
        // Turning one of the axes across the shape round makes a rotation of
        // them again. A cylinder is the same either way round its own axis; a
        // grid is not, and counts the other way to stay where it is.
        if x.cross(y).dot(z) < 0.0 {
            let flipped = match self.mirror {
                MirrorRule::Lost => return Err(Dropped::Mirrored),
                MirrorRule::FlipX => {
                    x = x * -1.0;
                    0
                }
                MirrorRule::FlipZ => {
                    z = z * -1.0;
                    2
                }
            };
            if let Some(grid) = &mut snap.grid {
                grid.step[flipped] = -grid.step[flipped];
            }
        }

        snap.pos = transform.apply(self.pos);
        snap.ori = from_axes(x, y, z);
        Ok(snap)
    }
}

/// The shape at another size: `across` times as wide, `along` times as long.
/// None for a shape whose size is not a radius and a length.
fn resize(shape: &Shape, across: f64, along: f64) -> Option<Shape> {
    Some(match shape {
        Shape::Cylinder { gender, sections, caps } => Shape::Cylinder {
            gender: *gender,
            caps: *caps,
            sections: sections
                .iter()
                .map(|s| Section { shape: s.shape.clone(), radius: s.radius * across, length: s.length * along })
                .collect(),
        },
        Shape::Clip { radius, length } => Shape::Clip { radius: radius * across, length: length * along },
        Shape::Fingers { first, widths, radius } => Shape::Fingers {
            first: *first,
            widths: widths.iter().map(|w| w * along).collect(),
            radius: radius.map(|radius| radius * across),
        },
        Shape::Sphere { gender, radius } if along == 1.0 => {
            Shape::Sphere { gender: *gender, radius: radius * across }
        }
        Shape::Sphere { .. } | Shape::Generic { .. } => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn stud() -> Snap {
        Snap {
            shape: Shape::Cylinder {
                gender: Gender::Male,
                sections: vec![Section { shape: "R".into(), radius: 6.0, length: 4.0 }],
                caps: Caps::A,
            },
            pos: Vec3::ZERO,
            ori: IDENTITY,
            grid: None,
            center: false,
            slide: false,
            group: None,
            ids: vec![],
            scale: ScaleRule::None,
            mirror: MirrorRule::FlipX,
            inherited: false,
            extra: BTreeMap::new(),
        }
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-9
    }

    #[test]
    fn a_reference_moves_and_turns_a_snap() {
        // A quarter turn about Z, which lays the stud on its side, and a move.
        let turn = Transform { m: [0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0], t: Vec3::new(10.0, 20.0, 30.0) };
        let moved = Snap { pos: Vec3::new(1.0, 0.0, 0.0), ..stud() }.transformed(&turn).unwrap();
        assert!(close(moved.pos, Vec3::new(10.0, 21.0, 30.0)));
        // The stud's axis, which was Y, now lies along -X.
        assert!(close(axes(&moved.ori)[1], Vec3::new(-1.0, 0.0, 0.0)));
        assert_eq!(moved.shape, stud().shape);
    }

    #[test]
    fn a_snap_keeps_to_its_rule_when_the_reference_changes_its_size() {
        let longer = Transform { m: [1.0, 0.0, 0.0, 0.0, 5.0, 0.0, 0.0, 0.0, 1.0], t: Vec3::ZERO };
        let wider = Transform { m: [2.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 2.0], t: Vec3::ZERO };
        let oval = Transform { m: [2.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 3.0], t: Vec3::ZERO };
        let with = |scale| Snap { scale, ..stud() };
        let sizes = |snap: Snap| match snap.shape {
            Shape::Cylinder { sections, .. } => (sections[0].radius, sections[0].length),
            other => panic!("unexpected {other:?}"),
        };

        assert_eq!(with(ScaleRule::None).transformed(&longer), Err(Dropped::Scaled));
        assert_eq!(with(ScaleRule::None).transformed(&wider), Err(Dropped::Scaled));

        assert_eq!(sizes(with(ScaleRule::YOnly).transformed(&longer).unwrap()), (6.0, 20.0));
        assert_eq!(with(ScaleRule::YOnly).transformed(&wider), Err(Dropped::Scaled));

        assert_eq!(sizes(with(ScaleRule::ROnly).transformed(&wider).unwrap()), (12.0, 4.0));
        assert_eq!(with(ScaleRule::ROnly).transformed(&longer), Err(Dropped::Scaled));

        assert_eq!(sizes(with(ScaleRule::YAndR).transformed(&longer).unwrap()), (6.0, 20.0));
        assert_eq!(sizes(with(ScaleRule::YAndR).transformed(&wider).unwrap()), (12.0, 4.0));
        // Wider one way than the other is no cylinder under any rule.
        assert_eq!(with(ScaleRule::YAndR).transformed(&oval), Err(Dropped::Scaled));
    }

    #[test]
    fn a_position_is_scaled_with_the_file_even_where_the_shape_is_only_lengthened() {
        // The axle primitive is one unit long and starts at y = 1.
        let axle = Snap { pos: Vec3::new(0.0, 1.0, 0.0), scale: ScaleRule::YOnly, ..stud() };
        let stretched = Transform { m: [1.0, 0.0, 0.0, 0.0, 20.0, 0.0, 0.0, 0.0, 1.0], t: Vec3::ZERO };
        assert!(close(axle.transformed(&stretched).unwrap().pos, Vec3::new(0.0, 20.0, 0.0)));
    }

    #[test]
    fn a_mirrored_reference_keeps_a_cylinder_as_a_rotation_and_its_grid_in_place() {
        let mirror = Transform { m: [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], t: Vec3::ZERO };
        let row = Snap { pos: Vec3::new(10.0, 0.0, 0.0), grid: Some(Grid::flat([3, 1], [20.0, 0.0])), ..stud() };
        let mirrored = row.transformed(&mirror).unwrap();

        let [x, y, z] = axes(&mirrored.ori);
        assert!(x.cross(y).dot(z) > 0.0, "the orientation is a rotation again");
        // The studs at x = 10, 30, 50 are now at -10, -30, -50.
        let xs: Vec<f64> = mirrored.points().iter().map(|p| p.x).collect();
        assert_eq!(xs, vec![-10.0, -30.0, -50.0]);

        let clip = Snap { shape: Shape::Clip { radius: 4.0, length: 8.0 }, mirror: MirrorRule::Lost, ..stud() };
        assert_eq!(clip.transformed(&mirror), Err(Dropped::Mirrored));

        // By its Z axis instead: the X axis is left as the mirror made it.
        let by_z = Snap { mirror: MirrorRule::FlipZ, ..row }.transformed(&mirror).unwrap();
        let [x, y, z] = axes(&by_z.ori);
        assert!(x.cross(y).dot(z) > 0.0 && close(x, Vec3::new(-1.0, 0.0, 0.0)) && close(z, Vec3::new(0.0, 0.0, -1.0)));
        assert_eq!(by_z.points().iter().map(|p| p.x).collect::<Vec<_>>(), vec![-10.0, -30.0, -50.0]);
    }

    #[test]
    fn a_grid_is_stretched_with_the_file_it_is_in() {
        // Layers along the shape as well as rows across it.
        let stack = Snap { scale: ScaleRule::YAndR, grid: Some(Grid { count: [2, 2, 1], step: [10.0, 5.0, 0.0] }), ..stud() };
        let bigger = Transform { m: [2.0, 0.0, 0.0, 0.0, 3.0, 0.0, 0.0, 0.0, 2.0], t: Vec3::ZERO };
        let grid = stack.transformed(&bigger).unwrap().grid.unwrap();
        assert_eq!(grid.step, [20.0, 15.0, 0.0]);
    }

    #[test]
    fn a_stud_turned_upside_down_by_a_negative_scale_points_down() {
        let flip = Transform { m: [1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0], t: Vec3::ZERO };
        let flipped = stud().transformed(&flip).unwrap();
        assert!(close(axes(&flipped.ori)[1], Vec3::new(0.0, -1.0, 0.0)));
    }

    // The numbers are the library's own, short of exact on purpose.
    #[allow(clippy::approx_constant)]
    #[test]
    fn a_rotation_written_to_three_decimals_is_a_rotation() {
        // From the library: a minifig hand on its arm. The axes are a little
        // short and a little off square, and nothing more is meant by it.
        let hand = Transform {
            m: [0.985, -0.12, 0.12, 0.17, 0.696, -0.696, 0.0, 0.707, 0.707],
            t: Vec3::new(-23.69, 26.774, -9.898),
        };
        let held = stud().transformed(&hand).unwrap();
        assert_eq!(held.shape, stud().shape, "the stud is the size it was");
        let [x, y, z] = axes(&held.ori);
        for (a, b) in [(x, y), (y, z), (x, z)] {
            assert!(a.dot(b).abs() < 1e-12, "the axes are square to each other");
        }
        assert!((x.length() - 1.0).abs() < 1e-12 && (y.length() - 1.0).abs() < 1e-12 && (z.length() - 1.0).abs() < 1e-12);
        assert!(x.cross(y).dot(z) > 0.0);
    }

    #[test]
    fn a_skewed_reference_loses_the_snap() {
        let skew = Transform { m: [1.0, 0.5, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], t: Vec3::ZERO };
        assert_eq!(stud().transformed(&skew), Err(Dropped::Sheared));
    }

    #[test]
    fn a_grid_lists_every_repetition() {
        let grid = Snap { grid: Some(Grid::flat([2, 2], [20.0, 20.0])), ..stud() };
        assert_eq!(
            grid.points(),
            vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 20.0),
                Vec3::new(20.0, 0.0, 0.0),
                Vec3::new(20.0, 0.0, 20.0)
            ]
        );
    }
}
