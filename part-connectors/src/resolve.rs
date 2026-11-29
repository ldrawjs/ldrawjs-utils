//! Works out the snaps of a file from everything that bears on them.
//!
//! The shadow library is not a list of snaps for each part. It is a patch
//! over the LDraw library: a file of the same name, whose lines count as
//! added to the end of the official one. A part has the snaps
//!
//! - of every file it references, each moved, turned and resized the way the
//!   reference places that file (the eight studs of a 2 x 4 brick are the
//!   snap of `stud.dat`, eight times);
//! - less what a `SNAP_CLEAR` takes away again;
//! - plus those its own shadow file writes, or brings in with `SNAP_INCL`.
//!
//! So the snaps of a file are worked out from the snaps of the files under
//! it, each of which is worked out once and remembered.
//!
//! Two things the description of the format leaves open are decided here:
//!
//! - **What an include brings.** The lines of the named shadow file, and of
//!   the shadow files those include in turn; not what the official file of
//!   that name gathers from its references. `4085c` includes `4085a` for its
//!   clip and the hole under it, and has its stud from its own reference to
//!   `stud.dat`.
//! - **What a clear inside an included file takes away.** The snaps the
//!   including file had from its references, and no others. `2780`, a pin,
//!   includes `3673`, another pin, whose shadow starts by clearing: without
//!   that reaching `2780` it would have its pin twice, once from its
//!   primitives and once from `3673`. But two includes of such a file in one
//!   part must not clear each other.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, RwLock};

use crate::meta::{scan, Entry, Notes, Scanned};
use crate::snap::{Dropped, Snap};

/// The two libraries, as the resolver needs them. A file is known by its
/// key: its place in the LDraw library, in lowercase with forward slashes
/// (`parts/s/3001s01.dat`, `p/stud.dat`).
pub trait Files: Sync {
    /// The key of the official file a reference in a type 1 line leads to.
    fn locate(&self, reference: &str) -> Option<String>;
    /// The text of an official file.
    fn read(&self, key: &str) -> Option<String>;
    /// The shadow file kept under the same key as an official file, if there is one.
    fn shadow(&self, key: &str) -> Option<&Scanned>;
    /// The key of the shadow file a `SNAP_INCL` names.
    fn locate_shadow(&self, reference: &str) -> Option<String>;
}

/// Files nested deeper than this are taken to reference each other in a circle.
const MAX_DEPTH: u32 = 64;

/// What became of one official file.
#[derive(Debug, Default)]
pub struct Resolved {
    pub description: String,
    pub update: Option<(u32, u32)>,
    /// In the file's own coordinates.
    pub snaps: Vec<Snap>,
    /// About the file's own lines only, not those of the files under it.
    pub notes: Notes,
    /// Snaps of referenced and included files that did not come along: by
    /// the file they were in, how many for each reason.
    pub dropped: BTreeMap<String, [usize; 3]>,
    /// Includes that name a shadow file there is none of.
    pub unresolved: Vec<String>,
    /// The shadow files its includes brought in.
    pub included: Vec<String>,
}

pub struct Resolver<'a, F: Files> {
    files: &'a F,
    memo: RwLock<HashMap<String, Arc<Resolved>>>,
}

impl<'a, F: Files> Resolver<'a, F> {
    pub fn new(files: &'a F) -> Self {
        Resolver { files, memo: RwLock::new(HashMap::new()) }
    }

    /// The snaps of an official file, by key. A file that is not there has none.
    pub fn file(&self, key: &str) -> Arc<Resolved> {
        self.resolve(key, 0)
    }

    /// Every official file looked at so far, by key.
    pub fn seen(&self) -> Vec<(String, Arc<Resolved>)> {
        self.memo.read().unwrap().iter().map(|(key, resolved)| (key.clone(), resolved.clone())).collect()
    }

    fn resolve(&self, key: &str, depth: u32) -> Arc<Resolved> {
        if let Some(resolved) = self.memo.read().unwrap().get(key) {
            return resolved.clone();
        }
        // Not remembered: a circle is cut wherever it happens to be entered.
        if depth > MAX_DEPTH {
            return Arc::default();
        }

        let scanned = self.files.read(key).map(|text| scan(&text)).unwrap_or_default();
        let mut resolved = Resolved {
            description: scanned.description,
            update: scanned.update,
            notes: scanned.notes,
            ..Resolved::default()
        };
        for entry in &scanned.entries {
            self.apply(entry, &mut resolved, depth);
        }
        // The shadow file counts as added to the end of the official one.
        if let Some(shadow) = self.files.shadow(key) {
            for entry in &shadow.entries {
                self.apply(entry, &mut resolved, depth);
            }
        }

        let resolved = Arc::new(resolved);
        // Two threads may have worked the same file out; both got the same answer.
        self.memo.write().unwrap().entry(key.to_string()).or_insert(resolved).clone()
    }

    fn apply(&self, entry: &Entry, resolved: &mut Resolved, depth: u32) {
        match entry {
            Entry::Reference { transform, file } => {
                let Some(key) = self.files.locate(file) else { return };
                let child = self.resolve(&key, depth + 1);
                for snap in &child.snaps {
                    match snap.transformed(transform) {
                        Ok(snap) => resolved.snaps.push(Snap { inherited: true, ..snap }),
                        Err(reason) => resolved.dropped.entry(key.clone()).or_default()[reason as usize] += 1,
                    }
                }
            }
            Entry::Clear(id) => clear(&mut resolved.snaps, id.as_deref(), false),
            Entry::Snap(snap) => resolved.snaps.push(snap.clone()),
            Entry::Include(_) => {
                let brought = self.include(entry, resolved, 0);
                resolved.snaps.extend(brought);
            }
        }
    }

    /// The snaps an include brings, placed. Clears met on the way are carried
    /// out on what the including file has from its references.
    fn include(&self, entry: &Entry, resolved: &mut Resolved, depth: u32) -> Vec<Snap> {
        let Entry::Include(include) = entry else { return Vec::new() };
        let shadow = self.files.locate_shadow(&include.reference).and_then(|key| Some((self.files.shadow(&key)?, key)));
        let Some((shadow, key)) = shadow else {
            resolved.unresolved.push(include.reference.clone());
            return Vec::new();
        };
        if depth > MAX_DEPTH {
            return Vec::new();
        }
        resolved.included.push(key.clone());

        let mut inner: Vec<Snap> = Vec::new();
        for entry in &shadow.entries {
            match entry {
                Entry::Snap(snap) => inner.push(snap.clone()),
                Entry::Clear(id) => {
                    clear(&mut inner, id.as_deref(), false);
                    clear(&mut resolved.snaps, id.as_deref(), true);
                }
                Entry::Include(_) => {
                    let brought = self.include(entry, resolved, depth + 1);
                    inner.extend(brought);
                }
                // A shadow file has no geometry of its own to reference.
                Entry::Reference { .. } => {}
            }
        }

        let mut placed = Vec::with_capacity(inner.len() * include.placements.len());
        for placement in &include.placements {
            for snap in &inner {
                match snap.transformed(placement) {
                    Ok(mut snap) => {
                        snap.ids.extend(include.id.clone());
                        placed.push(snap);
                    }
                    Err(reason) => resolved.dropped.entry(key.clone()).or_default()[reason as usize] += 1,
                }
            }
        }
        placed
    }
}

/// Takes away the snaps of a name, or all of them without one; of those the
/// file was given by its references only, if `inherited_only`.
// `Option::is_none_or` would read better, and is newer than the Rust the README asks for.
#[allow(clippy::unnecessary_map_or)]
fn clear(snaps: &mut Vec<Snap>, id: Option<&str>, inherited_only: bool) {
    snaps.retain(|snap| {
        let named = id.map_or(true, |id| snap.ids.iter().any(|own| own == id));
        !(named && (snap.inherited || !inherited_only))
    });
}

impl Dropped {
    pub const NAMES: [&'static str; 3] = ["scaled", "mirrored", "sheared"];
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::snap::{axes, Shape};
    use ldraw_parser::Vec3;

    /// Two small libraries held in memory. Official files are given as
    /// (key, text), shadow files the same way.
    pub struct Memory {
        official: HashMap<String, String>,
        shadow: HashMap<String, Scanned>,
    }

    impl Memory {
        pub fn new(official: &[(&str, &str)], shadow: &[(&str, &str)]) -> Memory {
            Memory {
                official: official.iter().map(|(key, text)| (key.to_string(), text.to_string())).collect(),
                shadow: shadow.iter().map(|(key, text)| (key.to_string(), scan(text))).collect(),
            }
        }

        fn find<T>(map: &HashMap<String, T>, reference: &str) -> Option<String> {
            let name = reference.trim().replace('\\', "/").to_lowercase();
            ["parts", "p"].iter().map(|folder| format!("{folder}/{name}")).find(|key| map.contains_key(key))
        }
    }

    impl Files for Memory {
        fn locate(&self, reference: &str) -> Option<String> {
            Memory::find(&self.official, reference)
        }
        fn read(&self, key: &str) -> Option<String> {
            self.official.get(key).cloned()
        }
        fn shadow(&self, key: &str) -> Option<&Scanned> {
            self.shadow.get(key)
        }
        fn locate_shadow(&self, reference: &str) -> Option<String> {
            Memory::find(&self.shadow, reference)
        }
    }

    pub const STUD: (&str, &str) = ("p/stud.dat", "0 !LDCAD SNAP_CYL [ID=studC] [gender=M] [caps=one] [secs=R 6 4]\n");

    fn snaps(files: &Memory, key: &str) -> Vec<Snap> {
        Resolver::new(files).file(key).snaps.clone()
    }

    fn genders(snaps: &[Snap]) -> String {
        snaps
            .iter()
            .map(|snap| match &snap.shape {
                Shape::Cylinder { gender, .. } => gender.letter(),
                Shape::Clip { .. } => "clip",
                _ => "?",
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_part_has_the_studs_of_the_primitive_wherever_it_references_it() {
        let files = Memory::new(
            &[
                ("p/stud.dat", "0 Stud\n4 16 6 0 6 -6 0 6 -6 0 -6 6 0 -6\n"),
                (
                    "parts/3023.dat",
                    "0 Plate  1 x  2\n1 16 -10 0 0 1 0 0 0 1 0 0 0 1 stud.dat\n1 16 10 0 0 1 0 0 0 1 0 0 0 1 STUD.DAT\n",
                ),
            ],
            &[STUD, ("parts/3023.dat", "0 !LDCAD SNAP_CYL [gender=F] [caps=one] [secs=R 6 4] [pos=0 8 0] [grid=C 2 1 20 0]\n")],
        );
        let plate = snaps(&files, "parts/3023.dat");
        assert_eq!(genders(&plate), "M M F");
        assert_eq!((plate[0].pos, plate[1].pos), (Vec3::new(-10.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0)));
        assert!(plate[0].inherited && !plate[2].inherited);
        assert_eq!(plate[2].points(), vec![Vec3::new(-10.0, 8.0, 0.0), Vec3::new(10.0, 8.0, 0.0)]);
    }

    #[test]
    fn snaps_come_up_through_files_that_have_no_shadow_of_their_own() {
        // The brick has its holes from a subpart, and its studs from a group of studs.
        let files = Memory::new(
            &[
                ("p/stud.dat", "0 Stud\n"),
                ("p/stug-1x2.dat", "0 Stud Group\n1 16 -10 0 0 1 0 0 0 1 0 0 0 1 stud.dat\n1 16 10 0 0 1 0 0 0 1 0 0 0 1 stud.dat\n"),
                ("parts/s/3004s01.dat", "0 ~Brick  1 x  2 without Front Face\n"),
                (
                    "parts/3004.dat",
                    "0 Brick  1 x  2\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 s\\3004s01.dat\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 stug-1x2.dat\n",
                ),
            ],
            &[STUD, ("parts/s/3004s01.dat", "0 !LDCAD SNAP_CYL [gender=F] [secs=S 6 20] [pos=0 24 0] [grid=C 2 1 20 0]\n")],
        );
        assert_eq!(genders(&snaps(&files, "parts/3004.dat")), "F M M");
    }

    #[test]
    fn a_reference_that_turns_the_file_turns_its_snaps() {
        // A stud on the side of a brick: the stud primitive laid over, rising towards -Z.
        let files = Memory::new(
            &[("p/stud.dat", "0 Stud\n"), ("parts/87087.dat", "0 Brick\n1 16 0 10 -10 1 0 0 0 0 -1 0 1 0 stud.dat\n")],
            &[STUD],
        );
        let side = &snaps(&files, "parts/87087.dat")[0];
        assert_eq!(side.pos, Vec3::new(0.0, 10.0, -10.0));
        // The shape runs along the snap's own -Y, which is now the part's -Z.
        assert_eq!(axes(&side.ori)[1], Vec3::new(0.0, 0.0, 1.0));
    }

    #[test]
    fn a_clear_takes_away_what_was_gathered_before_it() {
        let official = [
            ("p/stud.dat", "0 Stud\n"),
            ("p/axle.dat", "0 Axle\n"),
            ("parts/a.dat", "0 A\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 stud.dat\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 axle.dat\n"),
        ];
        let axle = ("p/axle.dat", "0 !LDCAD SNAP_CYL [id=axle] [gender=F] [secs=A 6 1]\n");

        let all = Memory::new(&official, &[STUD, axle, ("parts/a.dat", "0 !LDCAD SNAP_CLEAR\n0 !LDCAD SNAP_CLP\n")]);
        assert_eq!(genders(&snaps(&all, "parts/a.dat")), "clip");

        let named = Memory::new(&official, &[STUD, axle, ("parts/a.dat", "0 !LDCAD SNAP_CLEAR [id=AXLE]\n")]);
        assert_eq!(genders(&snaps(&named, "parts/a.dat")), "M");

        // What comes after the clear stays.
        let after = Memory::new(&official, &[STUD, axle, ("parts/a.dat", "0 !LDCAD SNAP_CLP\n0 !LDCAD SNAP_CLEAR\n0 !LDCAD SNAP_CLP\n")]);
        assert_eq!(genders(&snaps(&after, "parts/a.dat")), "clip");
    }

    #[test]
    fn an_include_brings_the_lines_of_a_shadow_file_and_not_what_its_part_references() {
        let files = Memory::new(
            &[
                ("p/stud.dat", "0 Stud\n"),
                ("parts/4085a.dat", "0 Clip A\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 stud.dat\n"),
                ("parts/4085c.dat", "0 Clip C\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 stud.dat\n"),
            ],
            &[
                STUD,
                ("parts/4085a.dat", "0 !LDCAD SNAP_CLP [pos=0 4 -20]\n0 !LDCAD SNAP_CYL [gender=F] [secs=R 6 4] [pos=0 8 0]\n"),
                ("parts/4085c.dat", "0 !LDCAD SNAP_INCL [ref=4085a.dat]\n"),
            ],
        );
        // One stud, its own; not a second one by way of 4085a.
        assert_eq!(genders(&snaps(&files, "parts/4085c.dat")), "M clip F");
    }

    #[test]
    fn an_include_places_what_it_brings_and_names_it() {
        let files = Memory::new(
            &[("parts/beam.dat", "0 Beam\n")],
            &[
                ("p/connhole.dat", "0 !LDCAD SNAP_CYL [id=connhole] [gender=F] [caps=none] [secs=R 8 2 R 6 16 R 8 2] [center=true]\n"),
                ("parts/beam.dat", "0 !LDCAD SNAP_INCL [ref=connhole.dat] [id=holes] [pos=0 10 0] [ori=1 0 0 0 0 1 0 -1 0] [grid=C 3 1 20 0]\n"),
            ],
        );
        let holes = snaps(&files, "parts/beam.dat");
        let xs: Vec<f64> = holes.iter().map(|hole| hole.pos.x).collect();
        assert_eq!(xs, vec![-20.0, 0.0, 20.0]);
        assert!(holes.iter().all(|hole| hole.pos.y == 10.0 && axes(&hole.ori)[1] == Vec3::new(0.0, 0.0, -1.0)));
        assert_eq!(holes[0].ids, vec!["connhole", "holes"]);
    }

    #[test]
    fn a_clear_in_an_included_file_takes_away_what_the_part_had_from_its_references_only() {
        let official = [
            ("p/connect.dat", "0 Pin end\n"),
            ("parts/3673.dat", "0 Pin\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 connect.dat\n"),
            ("parts/2780.dat", "0 Pin with Friction\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 connect.dat\n"),
            ("parts/double.dat", "0 Two pins\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 connect.dat\n"),
        ];
        let files = Memory::new(
            &official,
            &[
                ("p/connect.dat", "0 !LDCAD SNAP_CYL [gender=M] [secs=R 6 10]\n"),
                ("parts/3673.dat", "0 !LDCAD SNAP_CLEAR\n0 !LDCAD SNAP_CYL [gender=F] [secs=R 4 40] [center=true]\n"),
                ("parts/2780.dat", "0 !LDCAD SNAP_INCL [ref=3673.dat]\n"),
                ("parts/double.dat", "0 !LDCAD SNAP_INCL [ref=3673.dat] [pos=-10 0 0]\n0 !LDCAD SNAP_INCL [ref=3673.dat] [pos=10 0 0]\n"),
            ],
        );
        // The pin's own end is gone, as it is from 3673 itself.
        assert_eq!(genders(&snaps(&files, "parts/3673.dat")), "F");
        assert_eq!(genders(&snaps(&files, "parts/2780.dat")), "F");
        // The second include does not undo the first.
        assert_eq!(genders(&snaps(&files, "parts/double.dat")), "F F");
    }

    #[test]
    fn includes_follow_one_another() {
        let files = Memory::new(
            &[("parts/a.dat", "0 A\n")],
            &[
                ("p/stud2a.dat", "0 !LDCAD SNAP_CYL [gender=M] [secs=R 6 4]\n"),
                ("p/stud6.dat", "0 !LDCAD SNAP_INCL [ref=stud2a.dat]\n"),
                ("parts/a.dat", "0 !LDCAD SNAP_INCL [ref=stud6.dat] [pos=0 0 5]\n"),
            ],
        );
        let stud = snaps(&files, "parts/a.dat");
        assert_eq!((genders(&stud).as_str(), stud[0].pos), ("M", Vec3::new(0.0, 0.0, 5.0)));
    }

    #[test]
    fn what_cannot_be_followed_is_recorded() {
        let files = Memory::new(
            &[
                ("p/stud.dat", "0 Stud\n"),
                // Twice as wide: a stud does not survive that. And a file that is not there.
                ("parts/a.dat", "0 A\n1 16 0 0 0 2 0 0 0 1 0 0 0 2 stud.dat\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 gone.dat\n"),
            ],
            &[STUD, ("parts/a.dat", "0 !LDCAD SNAP_INCL [ref=nothing.dat]\n0 !LDCAD SNAP_INCL [ref=stud.dat]\n")],
        );
        let resolver = Resolver::new(&files);
        let part = resolver.file("parts/a.dat");
        assert_eq!(part.dropped["p/stud.dat"], [1, 0, 0]);
        assert_eq!(Dropped::NAMES[Dropped::Scaled as usize], "scaled");
        assert_eq!(part.unresolved, vec!["nothing.dat"]);
        assert_eq!(part.included, vec!["p/stud.dat"]);
        assert_eq!(part.snaps.len(), 1);
        let mut seen: Vec<String> = resolver.seen().into_iter().map(|(key, _)| key).collect();
        seen.sort();
        assert_eq!(seen, vec!["p/stud.dat", "parts/a.dat"]);
    }

    #[test]
    fn files_that_reference_each_other_in_a_circle_come_to_an_end() {
        let files = Memory::new(
            &[
                ("parts/a.dat", "0 A\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 b.dat\n"),
                ("parts/b.dat", "0 B\n1 16 0 0 0 1 0 0 0 1 0 0 0 1 a.dat\n"),
            ],
            &[("parts/a.dat", "0 !LDCAD SNAP_INCL [ref=a.dat]\n0 !LDCAD SNAP_CLP\n")],
        );
        // No answer is asked for; only that there is one.
        let _ = snaps(&files, "parts/a.dat");
    }
}
