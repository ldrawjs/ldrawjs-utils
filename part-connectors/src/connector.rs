//! Turns the snaps gathered for a part into what is published for it: a
//! short list, the same whichever way the part happened to be put together.
//!
//! The same eight studs can reach a part as eight references to one stud, as
//! two groups of four, or as one line with a grid. Here every repetition is
//! laid out as a point, points that are the same are counted once, and what
//! is left is gathered into grids again: a whole rectangle where there is
//! one, rows where there is not.

use std::collections::BTreeMap;

use ldraw_parser::Vec3;
use serde_json::{json, Map, Value};

use crate::snap::{axes, Caps, Gender, Shape, Snap, IDENTITY};

/// A connector repeated in rows: so many along its own X axis and so many
/// along its own Z, `step` apart, starting at its position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rows {
    pub count: [u32; 2],
    pub step: [f64; 2],
}

/// One line of a part's published list: a shape, where it is, and how often.
#[derive(Clone, Debug, PartialEq)]
pub struct Connector {
    /// Everything but the place: shape, orientation, flags. As JSON, without `pos` and `grid`.
    pub what: Value,
    pub pos: Vec3,
    pub grid: Option<Rows>,
}

impl Connector {
    /// How many places the connector stands for.
    pub fn places(&self) -> usize {
        self.grid.map_or(1, |grid| (grid.count[0] * grid.count[1]) as usize)
    }

    pub fn kind(&self) -> &str {
        self.what["kind"].as_str().unwrap_or_default()
    }

    /// Whether it is the hole inside a tube under a part. See [`TUBE_HOLE`].
    pub fn is_tube(&self) -> bool {
        self.what["tube"] == true
    }

    pub fn to_json(&self) -> Value {
        let mut object = self.what.as_object().cloned().unwrap_or_default();
        object.insert("pos".into(), json!([number(self.pos.x, 4), number(self.pos.y, 4), number(self.pos.z, 4)]));
        if let Some(grid) = self.grid {
            object.insert(
                "grid".into(),
                json!([grid.count[0], grid.count[1], number(grid.step[0], 4), number(grid.step[1], 4)]),
            );
        }
        Value::Object(object)
    }
}

/// A number as it is written to the file: rounded, whole where it is whole,
/// and never "minus zero".
fn number(value: f64, decimals: i32) -> Value {
    let scale = 10f64.powi(decimals);
    let rounded = (value * scale).round() / scale;
    if rounded == rounded.trunc() && rounded.abs() < 1e15 {
        json!(rounded as i64)
    } else {
        json!(rounded)
    }
}

/// The name the shadow library gives the hole inside a tube under a brick,
/// in lowercase. A stud fits in such a hole, and the brick then sits half a
/// stud off from where its ordinary holes would put it. Whoever reads the
/// list has to be able to tell the two kinds of hole apart, and the name is
/// the one thing that does: the shape is that of any other hole for a stud.
pub const TUBE_HOLE: &str = "astud";

/// Places closer than this, in LDU, are the same place.
const GRAIN: f64 = 1e-3;

fn grain(value: f64) -> i64 {
    (value / GRAIN).round() as i64
}

/// The axes a snap is written with. They are its own, except for a shape
/// that is round all along: that is the same however it is turned about its
/// own axis, and LDraw files turn studs every which way. Such a shape is
/// given the one orientation that goes with the way it points, so that studs
/// side by side are seen to be alike, and their rows run along the part.
fn written_axes(snap: &Snap) -> [Vec3; 3] {
    let [x, y, z] = axes(&snap.ori);
    let round = match &snap.shape {
        Shape::Cylinder { sections, .. } => sections.iter().all(|s| s.shape != "A" && s.shape != "S"),
        _ => false,
    };
    if !round {
        return [x, y, z];
    }
    // Across the shape, as near as can be to the part's X; to its Z for a shape that lies along X.
    let towards = if y.x.abs() < 0.9 { Vec3::new(1.0, 0.0, 0.0) } else { Vec3::new(0.0, 0.0, 1.0) };
    let x = (towards - y * towards.dot(y)).normalized();
    [x, y, x.cross(y)]
}

fn is_tube(snap: &Snap) -> bool {
    snap.ids.iter().any(|id| id == TUBE_HOLE)
}

/// As wide as a stud, in LDU, from its middle.
const STUD_RADIUS: f64 = 6.0;

/// Openings this near each other, in LDU, are one opening. Wider than
/// [`GRAIN`]: a hole written by hand in a part's shadow file and a tube that
/// came through a tilted reference do not agree to the last decimal.
const SAME_OPENING: f64 = 0.05;

/// Where a stud can go into the hole that is at `point`: each end of the
/// hole that is open and as wide as a stud there. None for anything that is
/// not a hole.
fn openings(snap: &Snap, point: Vec3) -> Vec<Vec3> {
    let Shape::Cylinder { gender: Gender::Female, sections, caps } = &snap.shape else { return Vec::new() };
    let (Some(first), Some(last)) = (sections.first(), sections.last()) else { return Vec::new() };
    // The shape runs along its own -Y: from its position, or half to each side of it.
    let along = axes(&snap.ori)[1] * -1.0;
    let length: f64 = sections.iter().map(|s| s.length).sum();
    let start = if snap.center { point - along * (length / 2.0) } else { point };
    let fits = |radius: f64| (radius - STUD_RADIUS).abs() < 0.01;
    let mut found = Vec::new();
    if !matches!(caps, Caps::A | Caps::Two) && fits(first.radius) {
        found.push(start);
    }
    if !matches!(caps, Caps::B | Caps::Two) && fits(last.radius) {
        found.push(start + along * length);
    }
    found
}

fn from_axes([a, b, c]: [Vec3; 3]) -> [f64; 9] {
    [a.x, b.x, c.x, a.y, b.y, c.y, a.z, b.z, c.z]
}

/// The snap without its place: what makes two snaps the same kind of thing
/// in the same orientation.
fn describe(snap: &Snap, own: [Vec3; 3]) -> Value {
    let mut object = Map::new();
    let mut put = |key: &str, value: Value| {
        object.insert(key.to_string(), value);
    };
    match &snap.shape {
        Shape::Cylinder { gender, sections, caps } => {
            put("kind", json!("cyl"));
            put("gender", json!(gender.letter()));
            put("caps", json!(caps.name()));
            let sections: Vec<Value> =
                sections.iter().map(|s| json!([s.shape, number(s.radius, 4), number(s.length, 4)])).collect();
            put("secs", json!(sections));
        }
        Shape::Clip { radius, length } => {
            put("kind", json!("clp"));
            put("radius", number(*radius, 4));
            put("length", number(*length, 4));
        }
        Shape::Fingers { first, widths, radius } => {
            put("kind", json!("fgr"));
            put("genderOfs", json!(first.letter()));
            put("seq", json!(widths.iter().map(|w| number(*w, 4)).collect::<Vec<_>>()));
            if let Some(radius) = radius {
                put("radius", number(*radius, 4));
            }
        }
        Shape::Generic { gender, bounding } => {
            put("kind", json!("gen"));
            put("gender", json!(gender.letter()));
            // `box 10 8 10`: a word, then numbers.
            let bounding: Vec<Value> =
                bounding.iter().map(|token| token.parse::<f64>().map_or(json!(token), |n| number(n, 4))).collect();
            put("bounding", json!(bounding));
        }
        Shape::Sphere { gender, radius } => {
            put("kind", json!("sph"));
            put("gender", json!(gender.letter()));
            put("radius", number(*radius, 4));
        }
    }
    let ori: Vec<Value> = from_axes(own).iter().map(|v| number(*v, 6)).collect();
    if ori != IDENTITY.iter().map(|v| number(*v, 6)).collect::<Vec<_>>() {
        put("ori", json!(ori));
    }
    if snap.center {
        put("center", json!(true));
    }
    if snap.slide {
        put("slide", json!(true));
    }
    if is_tube(snap) {
        put("tube", json!(true));
    }
    if let Some(group) = &snap.group {
        put("group", json!(group));
    }
    if !snap.extra.is_empty() {
        put("extra", json!(snap.extra));
    }
    Value::Object(object)
}

/// The published list for a part. In a set order, so that the same part
/// gives the same file every time.
pub fn connectors(snaps: &[Snap]) -> Vec<Connector> {
    // By description, as text: that is the order of the list. The axes are
    // those of the first snap of each description; the rest have the same
    // ones to six decimals.
    let mut kinds: BTreeMap<String, (Value, [Vec3; 3], Vec<Vec3>)> = BTreeMap::new();
    // A tube that a part's own shadow file has a hole for is that hole, and
    // is not said a second time as a tube: a round plate has its one hole in
    // the middle from its own file, and its one tube from the primitive.
    let has_tubes = snaps.iter().any(is_tube);
    let ordinary: Vec<Vec3> = snaps
        .iter()
        .filter(|snap| has_tubes && !is_tube(snap))
        .flat_map(|snap| snap.points().into_iter().flat_map(|point| openings(snap, point)))
        .collect();
    let covered = |at: Vec3| ordinary.iter().any(|other| (*other - at).length() < SAME_OPENING);
    for snap in snaps {
        let own = written_axes(snap);
        let what = describe(snap, own);
        let mut points = snap.points();
        if is_tube(snap) {
            points.retain(|point| !openings(snap, *point).into_iter().any(covered));
            if points.is_empty() {
                continue;
            }
        }
        let entry = kinds.entry(what.to_string()).or_insert_with(|| (what, own, Vec::new()));
        entry.2.extend(points);
    }

    let mut list = Vec::new();
    for (what, [x, y, z], points) in kinds.into_values() {
        // In the snap's own axes a grid is rows along X, in layers of one height.
        let mut layers: BTreeMap<i64, BTreeMap<i64, Vec<i64>>> = BTreeMap::new();
        for point in points {
            layers.entry(grain(point.dot(y))).or_default().entry(grain(point.dot(z))).or_default().push(grain(point.dot(x)));
        }
        for (height, mut rows) in layers {
            for row in rows.values_mut() {
                row.sort_unstable();
                row.dedup();
            }
            let place = |along: i64, across: i64| (x * along as f64 + y * height as f64 + z * across as f64) * GRAIN;
            let mut add = |along: i64, across: i64, count: [usize; 2], step: [i64; 2]| {
                let grid = (count != [1, 1]).then(|| Rows {
                    count: [count[0] as u32, count[1] as u32],
                    step: [step[0] as f64 * GRAIN, step[1] as f64 * GRAIN],
                });
                list.push(Connector { what: what.clone(), pos: place(along, across), grid });
            };

            if let Some((count, step)) = rectangle(&rows) {
                let across = *rows.keys().next().unwrap();
                add(rows[&across][0], across, count, step);
                continue;
            }
            for (across, row) in &rows {
                for (start, count, step) in runs(row) {
                    add(start, *across, [count, 1], [step, 0]);
                }
            }
        }
    }
    list
}

/// The step between values that are evenly spaced; zero for a single one.
fn even_step(values: &[i64]) -> Option<i64> {
    match values {
        [] => None,
        [_] => Some(0),
        [first, second, ..] => {
            let step = second - first;
            values.windows(2).all(|pair| pair[1] - pair[0] == step).then_some(step)
        }
    }
}

/// If the rows make up one whole rectangle of evenly spaced places: its counts and steps.
fn rectangle(rows: &BTreeMap<i64, Vec<i64>>) -> Option<([usize; 2], [i64; 2])> {
    let first = rows.values().next()?;
    if !rows.values().all(|row| row == first) {
        return None;
    }
    let across: Vec<i64> = rows.keys().copied().collect();
    Some(([first.len(), across.len()], [even_step(first)?, even_step(&across)?]))
}

/// Splits a sorted row into stretches of evenly spaced places: where each
/// starts, how many it has, and the step.
fn runs(row: &[i64]) -> Vec<(i64, usize, i64)> {
    let mut found = Vec::new();
    let mut start = 0;
    while start < row.len() {
        let mut end = start + 1;
        let mut step = 0;
        if end < row.len() {
            step = row[end] - row[start];
            end += 1;
            while end < row.len() && row[end] - row[end - 1] == step {
                end += 1;
            }
        }
        found.push((row[start], end - start, step));
        start = end;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::{scan, Entry};
    use ldraw_parser::Transform;

    fn snaps(text: &str) -> Vec<Snap> {
        scan(text)
            .entries
            .into_iter()
            .map(|entry| match entry {
                Entry::Snap(snap) => snap,
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    }

    fn json(snaps: &[Snap]) -> String {
        Value::Array(connectors(snaps).iter().map(Connector::to_json).collect()).to_string()
    }

    const STUD: &str = "0 !LDCAD SNAP_CYL [gender=M] [caps=one] [secs=R 6 4]";
    /// The sine and cosine of an eighth of a turn.
    const EIGHTH: f64 = std::f64::consts::FRAC_1_SQRT_2;

    #[test]
    fn a_single_stud_is_written_without_what_goes_without_saying() {
        assert_eq!(
            json(&snaps(STUD)),
            r#"[{"caps":"A","gender":"M","kind":"cyl","pos":[0,0,0],"secs":[["R",6,4]]}]"#
        );
    }

    #[test]
    fn the_hole_inside_a_tube_is_marked_and_kept_apart_from_ordinary_holes() {
        // Two holes of the same shape side by side at the roof of a part, one of them a tube's.
        let text = "0 !LDCAD SNAP_CYL [id=aStud] [gender=F] [caps=A] [secs=R 6 4] [pos=0 4 0] [ori=1 0 0 0 -1 0 0 0 -1]\n\
                    0 !LDCAD SNAP_CYL [gender=F] [caps=A] [secs=R 6 4] [pos=20 4 0] [ori=1 0 0 0 -1 0 0 0 -1]";
        let list = connectors(&snaps(text));
        assert_eq!(list.len(), 2, "not one grid of two");
        let tubes: Vec<&Connector> = list.iter().filter(|connector| connector.is_tube()).collect();
        assert_eq!((tubes.len(), tubes[0].pos), (1, Vec3::new(0.0, 4.0, 0.0)));
        assert_eq!(tubes[0].to_json()["tube"], true);
        assert!(list.iter().find(|connector| !connector.is_tube()).unwrap().to_json().get("tube").is_none());
    }

    #[test]
    fn a_tube_that_the_part_has_a_hole_of_its_own_for_is_not_said_twice() {
        // The tube is closed at 4 and opens 4 further down, at 8. The part's own
        // hole is written from the other end: it opens at 8 and reaches up.
        let tube = "0 !LDCAD SNAP_CYL [id=aStud] [gender=F] [caps=A] [secs=R 6 4] [pos=0 4 0] [ori=1 0 0 0 -1 0 0 0 -1]";
        let own = "0 !LDCAD SNAP_CYL [gender=F] [caps=one] [secs=R 6 4] [pos=0 8 0]";
        assert_eq!(
            json(&snaps(&format!("{tube}\n{own}"))),
            r#"[{"caps":"B","gender":"F","kind":"cyl","pos":[0,8,0],"secs":[["R",6,4]]}]"#
        );
        // Written by hand, it may be a few hundredths off.
        let nearly = "0 !LDCAD SNAP_CYL [gender=F] [caps=one] [secs=R 6 4] [pos=0.02 8.01 0]";
        assert_eq!(connectors(&snaps(&format!("{tube}\n{nearly}"))).len(), 1);
        // A hole open at both ends covers a tube at either of them, and one that lies about its position too.
        let through = "0 !LDCAD SNAP_CYL [gender=F] [caps=none] [secs=R 6 8] [center=true] [pos=0 4 0]";
        assert_eq!(connectors(&snaps(&format!("{tube}\n{through}"))).len(), 1);
        // A narrower hole at the same place does not: a stud does not fit it.
        let narrow = "0 !LDCAD SNAP_CYL [gender=F] [caps=one] [secs=R 4 4] [pos=0 8 0]";
        assert_eq!(connectors(&snaps(&format!("{tube}\n{narrow}"))).len(), 2);
        // Nor a hole beside it. Of two tubes, only the one that is covered goes.
        let list = connectors(&snaps(&format!("{tube} [grid=2 1 20 0]\n{own}")));
        assert_eq!(list.iter().filter(|connector| connector.is_tube()).map(Connector::places).sum::<usize>(), 1);
    }

    #[test]
    fn eight_studs_placed_one_by_one_become_one_grid() {
        let stud = &snaps(STUD)[0];
        let mut studs = Vec::new();
        // In no particular order, as a part file may have them.
        for (x, z) in [(30, 10), (-30, -10), (10, -10), (-10, 10), (30, -10), (-30, 10), (10, 10), (-10, -10)] {
            studs.push(Snap { pos: Vec3::new(x as f64, 0.0, z as f64), ..stud.clone() });
        }
        let list = connectors(&studs);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].pos, Vec3::new(-30.0, 0.0, -10.0));
        assert_eq!(list[0].grid, Some(Rows { count: [4, 2], step: [20.0, 20.0] }));
        assert_eq!(list[0].places(), 8);
    }

    #[test]
    fn the_same_place_reached_twice_is_one_place() {
        let twice = format!("{STUD} [pos=0 0 0]\n{STUD} [pos=0 0 0.0001]\n{STUD} [grid=C 1 C 1 20 20]\n");
        assert_eq!(connectors(&snaps(&twice)).iter().map(Connector::places).sum::<usize>(), 1);
    }

    #[test]
    fn a_grid_and_single_studs_that_complete_it_are_one_grid() {
        let text = format!("{STUD} [pos=-10 0 0] [grid=2 1 20 0]\n{STUD} [pos=30 0 0]\n");
        let list = connectors(&snaps(&text));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].grid, Some(Rows { count: [3, 1], step: [20.0, 0.0] }));
    }

    #[test]
    fn places_that_make_no_rectangle_are_written_row_by_row() {
        // An L: three in one row, one in the next.
        let text = format!("{STUD} [pos=0 0 0] [grid=3 1 20 0]\n{STUD} [pos=0 0 20]\n");
        let list = connectors(&snaps(&text));
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].pos, list[0].places()), (Vec3::new(0.0, 0.0, 0.0), 3));
        assert_eq!((list[1].pos, list[1].grid), (Vec3::new(0.0, 0.0, 20.0), None));

        // A gap in a row ends one stretch and starts another.
        assert_eq!(runs(&[0, 20, 40, 100, 120, 500]), vec![(0, 3, 20), (100, 2, 20), (500, 1, 0)]);
    }

    #[test]
    fn studs_at_different_heights_or_of_different_kinds_stay_apart() {
        let text = format!(
            "{STUD} [pos=0 0 0]\n{STUD} [pos=20 0 0]\n{STUD} [pos=40 -8 0]\n\
             0 !LDCAD SNAP_CYL [gender=F] [caps=one] [secs=R 6 4] [pos=60 0 0]\n"
        );
        let list = connectors(&snaps(&text));
        // The studs first, the higher one before the two below it; then the hole.
        assert_eq!(list.iter().map(Connector::places).collect::<Vec<_>>(), vec![1, 2, 1]);
        assert_eq!(list.iter().map(|c| c.what["gender"].as_str().unwrap()).collect::<Vec<_>>(), vec!["M", "M", "F"]);
    }

    #[test]
    fn a_grid_of_turned_holes_runs_along_their_own_axes() {
        // Square holes in the side of a part, in a row that runs along the part's Y.
        let side = Transform { m: [0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0], t: Vec3::new(10.0, 0.0, 0.0) };
        let row: Vec<Snap> = snaps("0 !LDCAD SNAP_CYL [gender=F] [secs=S 6 4] [grid=3 1 20 0]")
            .iter()
            .map(|snap| snap.transformed(&side).unwrap())
            .collect();
        let list = connectors(&row);
        assert_eq!(list.len(), 1);
        let written = list[0].to_json();
        assert_eq!(written["grid"], json!([3, 1, 20, 0]));
        assert_eq!(written["ori"], json!([0, 1, 0, -1, 0, 0, 0, 0, 1]));
        // The three places are 20 apart along the snap's own X, which is the part's -Y.
        assert_eq!(written["pos"], json!([10, 0, 0]));
    }

    #[test]
    fn round_shapes_that_point_the_same_way_are_alike_however_they_are_turned() {
        let stud = &snaps(STUD)[0];
        // Four studs in a row, each turned about its own axis by a different quarter or eighth.
        let turns: [[f64; 9]; 4] = [
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, -1.0],
            [EIGHTH, 0.0, EIGHTH, 0.0, 1.0, 0.0, -EIGHTH, 0.0, EIGHTH],
        ];
        let studs: Vec<Snap> = turns
            .iter()
            .enumerate()
            .map(|(i, m)| stud.transformed(&Transform { m: *m, t: Vec3::new(20.0 * i as f64, 0.0, 0.0) }).unwrap())
            .collect();
        let list = connectors(&studs);
        assert_eq!(list.len(), 1);
        let written = list[0].to_json();
        // Upright, so with no orientation to write; and the row runs along the part's X.
        assert_eq!(written.get("ori"), None);
        assert_eq!((&written["pos"], &written["grid"]), (&json!([0, 0, 0]), &json!([4, 1, 20, 0])));
    }

    #[test]
    fn a_round_shape_is_written_the_way_it_points() {
        let stud = &snaps(STUD)[0];
        let written = |m: [f64; 9]| {
            let turned = stud.transformed(&Transform { m, t: Vec3::ZERO }).unwrap();
            connectors(&[turned])[0].to_json()["ori"].clone()
        };
        // Upside down: half a turn about X, whatever turn the file made of it.
        assert_eq!(written([-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0]), json!([1, 0, 0, 0, -1, 0, 0, 0, -1]));
        // Rising towards -Z, on the front of a part.
        assert_eq!(written([0.0, 0.0, -1.0, -1.0, 0.0, 0.0, 0.0, 1.0, 0.0]), json!([1, 0, 0, 0, 0, -1, 0, 1, 0]));
        // Lying along the part's X: it cannot have its own X there too, and has it along the part's Z.
        assert_eq!(written([0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0]), json!([0, 1, 0, 0, 0, 1, 1, 0, 0]));
    }

    // What is expected is the number as the file has it, to six decimals.
    #[allow(clippy::approx_constant)]
    #[test]
    fn an_axle_keeps_the_turn_it_was_given() {
        // A cross is not the same at every turn.
        let axle = &snaps("0 !LDCAD SNAP_CYL [gender=M] [caps=none] [secs=A 6 20]")[0];
        let eighth = Transform { m: [EIGHTH, 0.0, EIGHTH, 0.0, 1.0, 0.0, -EIGHTH, 0.0, EIGHTH], t: Vec3::ZERO };
        let written = connectors(&[axle.transformed(&eighth).unwrap()])[0].to_json();
        assert_eq!(written["ori"], json!([0.707107, 0, 0.707107, 0, 1, 0, -0.707107, 0, 0.707107]));
    }

    #[test]
    fn writes_the_other_shapes_and_what_is_not_usual() {
        let text = "0 !LDCAD SNAP_CLP [radius=4] [length=8] [center=true] [pos=0 4 -20]\n\
                    0 !LDCAD SNAP_FGR [group=lckHng] [genderOfs=M] [seq=4.5 8 4.5] [radius=6] [pos=1.23456 0 0]\n\
                    0 !LDCAD SNAP_GEN [gender=F] [bounding=box 12.5 16.5 8] [placement=free]\n\
                    0 !LDCAD SNAP_SPH [gender=M] [radius=8] [slide=true]\n";
        assert_eq!(
            json(&snaps(text)),
            concat!(
                r#"[{"bounding":["box",12.5,16.5,8],"extra":{"placement":"free"},"gender":"F","kind":"gen","pos":[0,0,0]},"#,
                r#"{"center":true,"kind":"clp","length":8,"pos":[0,4,-20],"radius":4},"#,
                r#"{"gender":"M","kind":"sph","pos":[0,0,0],"radius":8,"slide":true},"#,
                r#"{"genderOfs":"M","group":"lckHng","kind":"fgr","pos":[1.235,0,0],"radius":6,"seq":[4.5,8,4.5]}]"#
            )
        );
    }

    #[test]
    fn nothing_gives_an_empty_list() {
        assert!(connectors(&[]).is_empty());
    }
}
