//! Reads what matters here out of the text of a file: the references to
//! other files, and the `0 !LDCAD SNAP_...` lines of the shadow library.
//!
//! A shadow line is a name followed by properties in square brackets:
//!
//! ```text
//! 0 !LDCAD SNAP_CYL [gender=F] [caps=one] [secs=R 6 4] [pos=0 8 0] [grid=C 4 C 2 20 20]
//! ```
//!
//! The format is described at <https://www.melkert.net/LDCad/tech/meta>. That
//! page is older than the library: what it does not mention is kept as it was
//! written and counted, so that a run shows what this program does not know.

use std::collections::BTreeMap;

use ldraw_parser::{Transform, Vec3};

use crate::snap::{axes, Caps, Gender, Grid, MirrorRule, ScaleRule, Section, Shape, Snap, IDENTITY};

/// One thing a file says that bears on where the part connects.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    /// Line type 1: another file, placed in this one.
    Reference { transform: Transform, file: String },
    /// `SNAP_CLEAR`: forget the snaps gathered so far; with a name, only those of that name.
    Clear(Option<String>),
    /// `SNAP_INCL`: the snaps of another shadow file, placed in this one.
    Include(Include),
    Snap(Snap),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Include {
    pub reference: String,
    /// A name for what it brings, in lowercase, for a later `SNAP_CLEAR`.
    pub id: Option<String>,
    /// Where each copy goes: one, or one for every place of the include's grid.
    pub placements: Vec<Transform>,
}

/// What a file's shadow lines held that this program could not use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notes {
    /// `!LDCAD` lines that are not about snapping, by name.
    pub ignored: BTreeMap<String, usize>,
    /// Properties and values that the format's description does not have, e.g. `SNAP_GEN placement`.
    pub unknown: BTreeMap<String, usize>,
    /// Lines that could not be read, with their line number.
    pub malformed: Vec<String>,
}

impl Notes {
    /// Takes in the notes of lines that count as part of the same file.
    pub fn merge(&mut self, other: Notes) {
        for (name, count) in other.ignored {
            *self.ignored.entry(name).or_default() += count;
        }
        for (name, count) in other.unknown {
            *self.unknown.entry(name).or_default() += count;
        }
        self.malformed.extend(other.malformed);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scanned {
    /// The first line of the file, e.g. `Brick  2 x  4`.
    pub description: String,
    /// The library release the file belongs to, from its `!LDRAW_ORG` line: year and number.
    pub update: Option<(u32, u32)>,
    pub entries: Vec<Entry>,
    pub notes: Notes,
}

/// Reads a file. Never fails: a line that cannot be read is noted and skipped.
pub fn scan(text: &str) -> Scanned {
    let mut scanned = Scanned::default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut first = true;

    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let is_first = std::mem::replace(&mut first, false);
        let (kind, rest) = split_token(line);
        let result = match kind {
            "0" => {
                let (word, value) = split_token(rest);
                match word {
                    "!LDCAD" => meta(value, &mut scanned),
                    "!LDRAW_ORG" => {
                        scanned.update = update(value);
                        Ok(())
                    }
                    _ => {
                        if is_first {
                            scanned.description = rest.to_string();
                        }
                        Ok(())
                    }
                }
            }
            "1" => reference(rest).map(|entry| scanned.entries.push(entry)),
            _ => Ok(()),
        };
        if let Err(message) = result {
            scanned.notes.malformed.push(format!("line {}: {message}", index + 1));
        }
    }
    scanned
}

/// Splits off the first whitespace-delimited token; returns it and the trimmed remainder.
fn split_token(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    match s.find(char::is_whitespace) {
        Some(end) => (&s[..end], s[end..].trim_start()),
        None => (s, ""),
    }
}

/// `Part UPDATE 2004-03` -> (2004, 3).
fn update(value: &str) -> Option<(u32, u32)> {
    let mut words = value.split_whitespace().skip_while(|word| *word != "UPDATE");
    let (year, number) = words.nth(1)?.split_once('-')?;
    Some((year.parse().ok()?, number.parse().ok()?))
}

fn reference(rest: &str) -> Result<Entry, String> {
    // The colour comes first, and does not matter here.
    let (_, mut rest) = split_token(rest);
    let mut v = [0.0; 12];
    for value in v.iter_mut() {
        let (token, tail) = split_token(rest);
        *value = number(token)?;
        rest = tail;
    }
    // The file name is everything after the matrix; it may contain spaces.
    if rest.is_empty() {
        return Err("a reference without a file name".to_string());
    }
    Ok(Entry::Reference {
        transform: Transform { t: Vec3::new(v[0], v[1], v[2]), m: [v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10], v[11]] },
        file: rest.to_string(),
    })
}

fn number(token: &str) -> Result<f64, String> {
    match token.parse::<f64>() {
        Ok(value) if value.is_finite() => Ok(value),
        _ => Err(format!("`{token}` is not a number")),
    }
}

fn numbers(text: &str) -> Result<Vec<f64>, String> {
    text.split_whitespace().map(number).collect()
}

fn vector(text: &str, what: &str) -> Result<Vec3, String> {
    match numbers(text)?[..] {
        [x, y, z] => Ok(Vec3::new(x, y, z)),
        _ => Err(format!("{what} needs three numbers, got `{text}`")),
    }
}

fn matrix(text: &str) -> Result<[f64; 9], String> {
    numbers(text)?.try_into().map_err(|_| format!("ori needs nine numbers, got `{text}`"))
}

fn boolean(text: &str) -> Result<bool, String> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "yes" | "1" => Ok(true),
        "false" | "no" | "0" => Ok(false),
        _ => Err(format!("`{text}` is neither true nor false")),
    }
}

fn gender(text: &str) -> Result<Gender, String> {
    match text.chars().next().map(|c| c.to_ascii_lowercase()) {
        Some('m') => Ok(Gender::Male),
        Some('f') => Ok(Gender::Female),
        _ => Err(format!("`{text}` is not a gender")),
    }
}

/// The properties of a line, by name in lowercase: `[gender=F] [secs=R 6 4]`.
struct Properties(BTreeMap<String, String>);

impl Properties {
    fn parse(text: &str) -> Result<Properties, String> {
        let mut properties = BTreeMap::new();
        let mut rest = text;
        while let Some(open) = rest.find('[') {
            let close = rest[open..].find(']').ok_or("a `[` without its `]`")? + open;
            let inside = &rest[open + 1..close];
            let (name, value) = inside.split_once('=').unwrap_or((inside, ""));
            properties.insert(name.trim().to_lowercase(), value.trim().to_string());
            rest = &rest[close + 1..];
        }
        Ok(Properties(properties))
    }

    fn take(&mut self, name: &str) -> Option<String> {
        self.0.remove(name)
    }

    /// A name, in lowercase: names are compared without regard to case. None if empty.
    fn take_name(&mut self, name: &str) -> Option<String> {
        self.take(name).filter(|value| !value.is_empty()).map(|value| value.to_lowercase())
    }
}

/// `C 4 C 2 20 20`: counts along X and Z, each centred if a `C` comes before
/// it, then the steps. With three counts and three steps (`1 C 2 C 2 0 80
/// 60`) they are along X, Y and Z: that form is in the library, though not in
/// the description of the format. Returns the grid, and how far its first
/// place is from the position it was given at, in the snap's own axes.
fn grid(text: &str) -> Result<(Grid, [f64; 3]), String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let numbers = tokens.iter().filter(|token| !token.eq_ignore_ascii_case("c")).count();
    let along: &[usize] = match numbers {
        4 => &[0, 2],
        6 => &[0, 1, 2],
        _ => return Err(format!("a grid has two counts and two steps, or three and three: `{text}`")),
    };
    let mut tokens = tokens.into_iter().peekable();
    let mut grid = Grid { count: [1; 3], step: [0.0; 3] };
    let mut centred = [false; 3];
    for &axis in along {
        if tokens.peek().is_some_and(|token| token.eq_ignore_ascii_case("c")) {
            centred[axis] = true;
            tokens.next();
        }
        let token = tokens.next().ok_or(format!("grid is short: `{text}`"))?;
        grid.count[axis] = token.parse().map_err(|_| format!("`{token}` is not a count"))?;
        if grid.count[axis] == 0 {
            return Err(format!("a grid of nothing: `{text}`"));
        }
    }
    for &axis in along {
        grid.step[axis] = number(tokens.next().ok_or(format!("grid is short: `{text}`"))?)?;
    }
    let mut first = [0.0; 3];
    for axis in 0..3 {
        if centred[axis] {
            first[axis] = -((grid.count[axis] - 1) as f64) / 2.0 * grid.step[axis];
        }
    }
    Ok((grid, first))
}

// `is_multiple_of` is newer than the Rust the README asks for.
#[allow(clippy::manual_is_multiple_of)]
fn sections(text: &str, notes: &mut Notes) -> Result<Vec<Section>, String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.is_empty() || tokens.len() % 3 != 0 {
        return Err(format!("secs needs a shape, a radius and a length for each section, got `{text}`"));
    }
    tokens
        .chunks(3)
        .map(|chunk| {
            let shape = chunk[0].to_uppercase();
            if !["R", "A", "S", "_L", "L_"].contains(&shape.as_str()) {
                *notes.unknown.entry(format!("SNAP_CYL secs shape {shape}")).or_default() += 1;
            }
            Ok(Section { shape, radius: number(chunk[1])?, length: number(chunk[2])? })
        })
        .collect()
}

fn meta(value: &str, scanned: &mut Scanned) -> Result<(), String> {
    let (name, rest) = split_token(value);
    let name = name.to_ascii_uppercase();
    if !name.starts_with("SNAP_") {
        *scanned.notes.ignored.entry(name).or_default() += 1;
        return Ok(());
    }
    let mut properties = Properties::parse(rest).map_err(|message| format!("{name}: {message}"))?;
    let entry = match name.as_str() {
        "SNAP_CLEAR" => Entry::Clear(properties.take_name("id")),
        "SNAP_INCL" => Entry::Include(include(&mut properties).map_err(|message| format!("{name}: {message}"))?),
        "SNAP_CYL" | "SNAP_CLP" | "SNAP_FGR" | "SNAP_GEN" | "SNAP_SPH" => Entry::Snap(
            snap(&name, &mut properties, &mut scanned.notes).map_err(|message| format!("{name}: {message}"))?,
        ),
        _ => {
            *scanned.notes.unknown.entry(name).or_default() += 1;
            return Ok(());
        }
    };
    // What is left is what nothing asked for.
    if !matches!(entry, Entry::Snap(_)) {
        for property in properties.0.keys() {
            *scanned.notes.unknown.entry(format!("{name} {property}")).or_default() += 1;
        }
    }
    scanned.entries.push(entry);
    Ok(())
}

/// Where a line puts its shape, and how often: `pos`, `ori` and `grid`.
/// A centred grid is turned into one that starts at the position, by moving
/// the position to the grid's first place.
fn placement(properties: &mut Properties) -> Result<(Vec3, [f64; 9], Option<Grid>), String> {
    let mut pos = properties.take("pos").map(|text| vector(&text, "pos")).transpose()?.unwrap_or(Vec3::ZERO);
    let ori = properties.take("ori").map(|text| matrix(&text)).transpose()?.unwrap_or(IDENTITY);
    let mut repeated = None;
    if let Some(text) = properties.take("grid") {
        let (grid, first) = grid(&text)?;
        let [x, y, z] = axes(&ori);
        pos = pos + x * first[0] + y * first[1] + z * first[2];
        // One place is no grid.
        if grid.count != [1, 1, 1] {
            repeated = Some(grid);
        }
    }
    Ok((pos, ori, repeated))
}

fn include(properties: &mut Properties) -> Result<Include, String> {
    let reference = properties.take("ref").filter(|r| !r.is_empty()).ok_or("no ref")?;
    let id = properties.take_name("id");
    let scale = match properties.take("scale") {
        Some(text) => vector(&text, "scale")?,
        None => Vec3::new(1.0, 1.0, 1.0),
    };
    let (pos, ori, grid) = placement(properties)?;
    // The scale is applied first, then the turn.
    let mut m = ori;
    for row in 0..3 {
        m[row * 3] *= scale.x;
        m[row * 3 + 1] *= scale.y;
        m[row * 3 + 2] *= scale.z;
    }
    let [x, y, z] = axes(&ori);
    let grid = grid.unwrap_or(Grid { count: [1; 3], step: [0.0; 3] });
    let placements = grid.offsets().map(|[dx, dy, dz]| Transform { m, t: pos + x * dx + y * dy + z * dz }).collect();
    Ok(Include { reference, id, placements })
}

fn snap(name: &str, properties: &mut Properties, notes: &mut Notes) -> Result<Snap, String> {
    let ids: Vec<String> = properties.take_name("id").into_iter().collect();
    let group = properties.take("group").filter(|group| !group.is_empty());
    let (pos, ori, grid) = placement(properties)?;
    let center = properties.take("center").map(|text| boolean(&text)).transpose()?.unwrap_or(false);
    let slide = properties.take("slide").map(|text| boolean(&text)).transpose()?.unwrap_or(false);
    let scale = match properties.take("scale").map(|text| text.to_ascii_lowercase()).as_deref() {
        None | Some("none") => ScaleRule::None,
        Some("yonly") => ScaleRule::YOnly,
        Some("ronly") => ScaleRule::ROnly,
        Some("yandr") => ScaleRule::YAndR,
        Some(other) => return Err(format!("`{other}` is not a scale rule")),
    };
    // A cylinder is the same when mirrored, and is kept unless it says otherwise. The rest are
    // lost unless they say so. `corZ` is in the library, though not in the description of the format.
    let mirror = match properties.take("mirror").map(|text| text.to_ascii_lowercase()).as_deref() {
        None if name == "SNAP_CYL" => MirrorRule::FlipX,
        None | Some("none") => MirrorRule::Lost,
        Some("cor") | Some("corx") => MirrorRule::FlipX,
        Some("corz") => MirrorRule::FlipZ,
        Some(other) => return Err(format!("`{other}` is not a mirror rule")),
    };
    let take_gender = |properties: &mut Properties, key: &str| {
        properties.take(key).map(|text| gender(&text)).transpose().map(|g| g.unwrap_or(Gender::Male))
    };
    let take_number = |properties: &mut Properties, key: &str, default: f64| {
        properties.take(key).map(|text| number(&text)).transpose().map(|n| n.unwrap_or(default))
    };

    let shape = match name {
        "SNAP_CYL" => {
            let gender = take_gender(properties, "gender")?;
            let sections = sections(&properties.take("secs").ok_or("no secs")?, notes)?;
            let caps = match properties.take("caps").map(|text| text.to_ascii_lowercase()).as_deref() {
                // One closed end: the one the shape starts from for a male, the far one for a female.
                None | Some("one") => match gender {
                    Gender::Male => Caps::A,
                    Gender::Female => Caps::B,
                },
                Some("none") => Caps::None,
                Some("two") => Caps::Two,
                Some("a") => Caps::A,
                Some("b") => Caps::B,
                Some(other) => return Err(format!("`{other}` is not a way to cap a cylinder")),
            };
            Shape::Cylinder { gender, sections, caps }
        }
        "SNAP_CLP" => Shape::Clip {
            radius: take_number(properties, "radius", 4.0)?,
            length: take_number(properties, "length", 8.0)?,
        },
        "SNAP_FGR" => Shape::Fingers {
            first: take_gender(properties, "genderofs")?,
            widths: numbers(&properties.take("seq").ok_or("no seq")?)?,
            radius: properties.take("radius").map(|text| number(&text)).transpose()?,
        },
        "SNAP_GEN" => Shape::Generic {
            gender: take_gender(properties, "gender")?,
            bounding: properties.take("bounding").unwrap_or_default().split_whitespace().map(str::to_string).collect(),
        },
        _ => Shape::Sphere {
            gender: take_gender(properties, "gender")?,
            radius: take_number(properties, "radius", 0.0)?,
        },
    };

    let extra = std::mem::take(&mut properties.0);
    for property in extra.keys() {
        *notes.unknown.entry(format!("{name} {property}")).or_default() += 1;
    }
    Ok(Snap { shape, pos, ori, grid, center, slide, group, ids, scale, mirror, inherited: false, extra })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only_snap(text: &str) -> Snap {
        let scanned = scan(text);
        assert_eq!(scanned.notes.malformed, Vec::<String>::new());
        match &scanned.entries[..] {
            [Entry::Snap(snap)] => snap.clone(),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn reads_the_stud_of_the_shadow_library() {
        let stud = only_snap("0 !LDCAD SNAP_CYL [ID=studC] [gender=M] [caps=one] [secs=R 6 4]\n");
        assert_eq!(
            stud.shape,
            Shape::Cylinder {
                gender: Gender::Male,
                sections: vec![Section { shape: "R".into(), radius: 6.0, length: 4.0 }],
                caps: Caps::A,
            }
        );
        assert_eq!(stud.ids, vec!["studc"]);
        assert_eq!((stud.pos, stud.ori, stud.grid), (Vec3::ZERO, IDENTITY, None));
        assert!(stud.mirror == MirrorRule::FlipX && stud.scale == ScaleRule::None && !stud.center && !stud.slide);
    }

    #[test]
    fn one_closed_end_is_the_far_one_for_a_hole() {
        let hole = only_snap("0 !LDCAD SNAP_CYL [gender=F] [caps=one] [secs=S 6 4] [pos=0 8 0]");
        assert!(matches!(hole.shape, Shape::Cylinder { gender: Gender::Female, caps: Caps::B, .. }));
        assert_eq!(hole.pos, Vec3::new(0.0, 8.0, 0.0));
    }

    #[test]
    fn a_centred_grid_starts_at_its_first_place() {
        // The underside of a 2 x 4 plate: four along X and two along Z, about the middle.
        let holes = only_snap("0 !LDCAD SNAP_CYL [gender=F] [secs=R 6 4] [pos=0 8 0] [grid=C 4 C 2 20 20]");
        assert_eq!(holes.pos, Vec3::new(-30.0, 8.0, -10.0));
        assert_eq!(holes.grid, Some(Grid::flat([4, 2], [20.0, 20.0])));
        assert_eq!(holes.points().len(), 8);

        // Not centred: it runs on from the position.
        let row = only_snap("0 !LDCAD SNAP_CYL [secs=R 6 4] [pos=10 0 0] [grid=3 1 20 0]");
        assert_eq!(row.pos, Vec3::new(10.0, 0.0, 0.0));
        // A grid of one place is none.
        assert_eq!(only_snap("0 !LDCAD SNAP_CYL [secs=R 6 4] [grid=C 1 C 1 20 20]").grid, None);
    }

    #[test]
    fn a_grid_with_three_counts_has_layers_along_the_shape_too() {
        // From the library: bars at two heights and two depths, centred on both.
        let bars = only_snap("0 !LDCAD SNAP_CYL [gender=M] [secs=R 4 60] [pos=0 -38 0] [grid=1 C 2 C 2 0 80 60]");
        assert_eq!(bars.grid, Some(Grid { count: [1, 2, 2], step: [0.0, 80.0, 60.0] }));
        assert_eq!(
            bars.points(),
            vec![
                Vec3::new(0.0, -78.0, -30.0),
                Vec3::new(0.0, -78.0, 30.0),
                Vec3::new(0.0, 2.0, -30.0),
                Vec3::new(0.0, 2.0, 30.0)
            ]
        );
        // Neither two and two nor three and three.
        assert_eq!(scan("0 !LDCAD SNAP_CYL [secs=R 4 4] [grid=C 2 20]").notes.malformed.len(), 1);
        assert_eq!(scan("0 !LDCAD SNAP_CYL [secs=R 4 4] [grid=2 2 2 2 2]").notes.malformed.len(), 1);
    }

    #[test]
    fn a_grid_lies_along_the_axes_of_the_snap_itself() {
        // Turned so that the snap's own X is the file's Z.
        let turned = only_snap("0 !LDCAD SNAP_CYL [secs=R 6 4] [ori=0 0 -1 0 1 0 1 0 0] [grid=C 2 1 20 0]");
        let points = turned.points();
        assert_eq!(points, vec![Vec3::new(0.0, 0.0, -10.0), Vec3::new(0.0, 0.0, 10.0)]);
    }

    #[test]
    fn reads_sections_flags_and_rules() {
        let pin = only_snap(
            "0 !LDCAD SNAP_CYL [gender=M] [caps=none] [secs=L_ 6.25 2   R 6 16   R 8 4   R 6 16   _L 6.25 2] \
             [center=true] [slide=true] [scale=YOnly] [mirror=none] [group=g1] [ori=0 -1 0 1 0 0 0 0 1]",
        );
        let Shape::Cylinder { sections, caps, .. } = &pin.shape else { panic!() };
        assert_eq!(sections.len(), 5);
        assert_eq!((sections[0].shape.as_str(), sections[0].radius, sections[0].length), ("L_", 6.25, 2.0));
        assert_eq!(*caps, Caps::None);
        assert!(pin.center && pin.slide && pin.mirror == MirrorRule::Lost);
        assert_eq!((pin.scale, pin.group.as_deref()), (ScaleRule::YOnly, Some("g1")));
    }

    #[test]
    fn reads_the_other_shapes() {
        let clip = only_snap("0 !LDCAD SNAP_CLP [radius=4] [length=8] [center=true] [pos=0 4 -20]");
        assert_eq!(clip.shape, Shape::Clip { radius: 4.0, length: 8.0 });
        assert_eq!(clip.mirror, MirrorRule::Lost, "only a cylinder is kept through a mirror unasked");
        assert_eq!(only_snap("0 !LDCAD SNAP_GEN [mirror=corZ]").mirror, MirrorRule::FlipZ);
        assert_eq!(only_snap("0 !LDCAD SNAP_CLP [mirror=cor]").mirror, MirrorRule::FlipX);
        assert_eq!(only_snap("0 !LDCAD SNAP_CLP").shape, Shape::Clip { radius: 4.0, length: 8.0 });

        let fingers = only_snap("0 !LDCAD SNAP_FGR [group=lckHng] [genderOfs=F] [seq=4.5 8 4.5] [radius=6]");
        assert_eq!(fingers.shape, Shape::Fingers { first: Gender::Female, widths: vec![4.5, 8.0, 4.5], radius: Some(6.0) });
        // The radius is not always given, and nothing says what it is then.
        let plain = only_snap("0 !LDCAD SNAP_FGR [genderOfs=M] [seq=4 8 4]");
        assert_eq!(plain.shape, Shape::Fingers { first: Gender::Male, widths: vec![4.0, 8.0, 4.0], radius: None });

        let plug = only_snap("0 !LDCAD SNAP_GEN [group=nxtc] [gender=M] [bounding=box 12.5 16.5 8]");
        let bounding = vec!["box".to_string(), "12.5".into(), "16.5".into(), "8".into()];
        assert_eq!(plug.shape, Shape::Generic { gender: Gender::Male, bounding });

        let ball = only_snap("0 !LDCAD SNAP_SPH [gender=F] [radius=8]");
        assert_eq!(ball.shape, Shape::Sphere { gender: Gender::Female, radius: 8.0 });
    }

    #[test]
    fn keeps_and_counts_what_it_does_not_know() {
        let scanned = scan(
            "0 !LDCAD SNAP_GEN [gender=M] [bounding=sph 8] [placement=free]\n\
             0 !LDCAD MIRROR [x=1]\n0 !LDCAD SNAP_NEW [a=b]\n0 !LDCAD SNAP_CYL [secs=X 6 4]\n",
        );
        let Entry::Snap(ball) = &scanned.entries[0] else { panic!() };
        assert_eq!(ball.extra.get("placement").map(String::as_str), Some("free"));
        assert_eq!(scanned.notes.unknown.get("SNAP_GEN placement"), Some(&1));
        assert_eq!(scanned.notes.unknown.get("SNAP_NEW"), Some(&1));
        assert_eq!(scanned.notes.unknown.get("SNAP_CYL secs shape X"), Some(&1));
        assert_eq!(scanned.notes.ignored.get("MIRROR"), Some(&1));
        assert_eq!(scanned.entries.len(), 2);
    }

    #[test]
    fn a_line_that_cannot_be_read_is_noted_and_skipped() {
        let scanned = scan(
            "0 Title\n0 !LDCAD SNAP_CYL [gender=M]\n0 !LDCAD SNAP_CYL [secs=R 6] \n\
             0 !LDCAD SNAP_CYL [secs=R 6 4] [pos=1 2]\n0 !LDCAD SNAP_CYL [secs=R 6 4\n\
             1 16 0 0 0 1 0 0 0 1 0 0 0 x stud.dat\n0 !LDCAD SNAP_CYL [secs=R 6 4]\n",
        );
        assert_eq!(scanned.entries.len(), 1);
        let lines: Vec<&str> = scanned.notes.malformed.iter().map(|m| m.split(':').next().unwrap()).collect();
        assert_eq!(lines, vec!["line 2", "line 3", "line 4", "line 5", "line 6"]);
    }

    #[test]
    fn a_commented_line_is_not_read() {
        let scanned = scan("0 //!LDCAD SNAP_CYL [id=aStud] [gender=F] [caps=one] [secs=R 6 4]\n");
        assert!(scanned.entries.is_empty() && scanned.notes == Notes::default());
    }

    #[test]
    fn reads_references_clears_and_the_header() {
        let scanned = scan(
            "0 Brick  2 x  4\r\n0 Name: 3001.dat\r\n0 !LDRAW_ORG Part UPDATE 2004-03\r\n\
             1 16 10 20 30 1 0 0 0 1 0 0 0 -1 s\\3001s01.dat\r\n3 16 0 0 0 1 0 0 0 1 0\r\n\
             0 !LDCAD SNAP_CLEAR\r\n0 !LDCAD SNAP_CLEAR [id=AxleHole]\r\n",
        );
        assert_eq!(scanned.description, "Brick  2 x  4");
        assert_eq!(scanned.update, Some((2004, 3)));
        match &scanned.entries[..] {
            [Entry::Reference { transform, file }, Entry::Clear(None), Entry::Clear(Some(id))] => {
                assert_eq!((transform.t, transform.m[8]), (Vec3::new(10.0, 20.0, 30.0), -1.0));
                assert_eq!(file, "s\\3001s01.dat");
                assert_eq!(id, "axlehole");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(scan("0 x\n0 !LDRAW_ORG Part ORIGINAL\n").update, None);
    }

    #[test]
    fn an_include_has_one_placement_for_every_place_of_its_grid() {
        let scanned = scan(
            "0 !LDCAD SNAP_INCL [ref=connhole.dat] [ID=holes] [pos=-50 10 0] [ori=0 -1 0 0 0 -1 1 0 0] [grid=C 1 C 3 20 20]\n\
             0 !LDCAD SNAP_INCL [ref=axle.dat] [scale=1 20 1]\n",
        );
        let [Entry::Include(holes), Entry::Include(axle)] = &scanned.entries[..] else { panic!() };
        assert_eq!((holes.reference.as_str(), holes.id.as_deref()), ("connhole.dat", Some("holes")));
        // Three along the include's own Z, which this orientation lays along the file's -Y.
        let places: Vec<Vec3> = holes.placements.iter().map(|p| p.t).collect();
        assert_eq!(places, vec![Vec3::new(-50.0, 30.0, 0.0), Vec3::new(-50.0, 10.0, 0.0), Vec3::new(-50.0, -10.0, 0.0)]);
        assert_eq!(axle.placements.len(), 1);
        assert_eq!(axle.placements[0].m, [1.0, 0.0, 0.0, 0.0, 20.0, 0.0, 0.0, 0.0, 1.0]);
    }
}
