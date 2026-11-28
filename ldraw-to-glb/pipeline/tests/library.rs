//! Checks against the real LDraw library. Skipped when `../data/ldraw` has not
//! been downloaded (run `scripts/fetch-library.sh`).

use std::path::Path;

use ldraw_parser::Library;
use ldraw_pipeline::glb::read_glb;
use ldraw_pipeline::{convert_part, Converted, Options, Outcome};

fn library() -> Option<Library> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/ldraw");
    if !root.join("parts").is_dir() {
        eprintln!("skipped: {} not found", root.display());
        return None;
    }
    Some(Library::open(&root).expect("library opens"))
}

fn convert(library: &Library, file: &str) -> Box<Converted> {
    match convert_part(library, file, Options::default()) {
        Outcome::Converted(converted) => converted,
        other => panic!("{file} was not converted: {other:?}"),
    }
}

fn material_names(doc: &serde_json::Value) -> Vec<String> {
    doc["materials"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap().to_string())
        .collect()
}

/// Bounds, in metres, of one primitive of the main mesh. Positions are stored
/// as integers; the node scale converts them to metres.
fn bounds(doc: &serde_json::Value, primitive: usize) -> ([f64; 3], [f64; 3]) {
    let scale = doc["nodes"][0]["scale"][0].as_f64().unwrap();
    let index = doc["meshes"][0]["primitives"][primitive]["attributes"]["POSITION"].as_u64().unwrap();
    let accessor = &doc["accessors"][index as usize];
    let read = |key: &str| -> [f64; 3] {
        let v: Vec<f64> =
            accessor[key].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() * scale).collect();
        [v[0], v[1], v[2]]
    };
    (read("min"), read("max"))
}

fn assert_close(actual: [f64; 3], expected: [f64; 3]) {
    for axis in 0..3 {
        assert!((actual[axis] - expected[axis]).abs() < 1e-6, "{actual:?} != {expected:?}");
    }
}

#[test]
fn brick_2x4_has_the_right_size_orientation_and_facing() {
    let Some(library) = library() else { return };
    let brick = convert(&library, "3001.dat");
    let (doc, _) = read_glb(&brick.glb).unwrap();

    // 80 x 28 x 40 LDU (4 of them stud height) at 0.4 mm per LDU. The studs
    // point up (+Y) and the origin sits on the top face of the brick body.
    let (min, max) = bounds(&doc, 0);
    assert_close(min, [-0.016, -0.0096, -0.008]);
    assert_close(max, [0.016, 0.0016, 0.008]);

    assert_eq!(material_names(&doc), vec!["ldraw:16", "ldraw:24"]);
    assert!(brick.missing.is_empty());
    assert_eq!(brick.parse_warnings, 0);

    // Faces point outwards, and the brick is hollow: well under its bounding box.
    let box_volume = 0.032 * 0.0112 * 0.016;
    assert!(brick.signed_volume > 0.0, "volume {}", brick.signed_volume);
    assert!(brick.signed_volume < box_volume * 0.6);
}

#[test]
fn printed_part_keeps_its_fixed_colours_and_faces_forward() {
    let Some(library) = library() else { return };
    let head = convert(&library, "3626bp01.dat");
    let (doc, _) = read_glb(&head.glb).unwrap();
    assert_eq!(material_names(&doc), vec!["ldraw:16", "ldraw:0", "ldraw:24"]);

    // The printed face is on the front of the head, which is +Z in glTF.
    let min_z = bounds(&doc, 1).0[2];
    assert!(min_z > 0.004, "print is at z = {min_z}");
    assert!(head.signed_volume > 0.0);
}

#[test]
fn round_parts_are_smoothed() {
    let Some(library) = library() else { return };
    // Round brick 1 x 1: far fewer vertices than three per triangle.
    let round = convert(&library, "3062b.dat");
    assert!(round.vertices * 2 < round.triangles * 3, "{} vertices", round.vertices);
    // Conditional lines are only written on request.
    assert_eq!(round.conditional_lines, 0);
    let with_lines = match convert_part(&library, "3062b.dat", Options { conditional_lines: true }) {
        Outcome::Converted(converted) => converted,
        other => panic!("{other:?}"),
    };
    assert!(with_lines.conditional_lines > 0);
    assert!(with_lines.glb.len() > round.glb.len());
    assert!(round.signed_volume > 0.0);
}

#[test]
fn moved_parts_become_aliases() {
    let Some(library) = library() else { return };
    let moved = library
        .part_files()
        .into_iter()
        .find(|name| {
            library.read_part(name).map(|f| f.description.starts_with("~Moved to")).unwrap_or(false)
        })
        .expect("library has moved parts");
    match convert_part(&library, &moved, Options::default()) {
        Outcome::Alias { target } => {
            assert!(library.read_part(&format!("{target}.dat")).is_ok(), "{moved} -> {target}")
        }
        other => panic!("{moved}: {other:?}"),
    }
}
