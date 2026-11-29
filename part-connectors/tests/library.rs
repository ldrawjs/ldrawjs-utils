//! Checks against the real libraries. Skipped when `../data/ldraw` or
//! `../data/shadow` has not been downloaded (run `scripts/update-data.sh`,
//! or the two fetch scripts).

use std::path::Path;

use part_connectors::connector::{connectors, Connector};
use part_connectors::resolve::Resolver;
use part_connectors::Disk;
use serde_json::{json, Value};

fn disk() -> Option<Disk> {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data");
    if !data.join("ldraw/parts").is_dir() || !data.join("shadow/parts").is_dir() {
        eprintln!("skipped: the libraries are not in {}", data.display());
        return None;
    }
    Some(Disk::open(&data.join("ldraw"), &data.join("shadow")).expect("libraries open"))
}

fn part(disk: &Disk, id: &str) -> Vec<Value> {
    let resolved = Resolver::new(disk).file(&format!("parts/{id}.dat"));
    connectors(&resolved.snaps).iter().map(Connector::to_json).collect()
}

/// The connectors of a kind and gender: `("cyl", "M")` for studs and pins.
fn of<'a>(list: &'a [Value], kind: &str, gender: &str) -> Vec<&'a Value> {
    list.iter().filter(|c| c["kind"] == kind && c["gender"] == gender).collect()
}

#[test]
fn a_2x4_brick_has_eight_studs_on_top_and_eight_holes_underneath() {
    let Some(disk) = disk() else { return };
    let brick = part(&disk, "3001");
    assert_eq!(
        brick,
        vec![
            // Studs rise from the top face, which is at the part's zero height.
            json!({"kind": "cyl", "gender": "M", "caps": "A", "secs": [["R", 6, 4]], "pos": [-30, 0, -10], "grid": [4, 2, 20, 20]}),
            // The holes open at the bottom, 24 below, and reach up into the brick.
            json!({"kind": "cyl", "gender": "F", "caps": "B", "secs": [["R", 6, 20]], "pos": [-30, 24, -10], "grid": [4, 2, 20, 20]}),
        ]
    );
}

#[test]
fn a_brick_sits_on_another_where_its_holes_meet_the_studs() {
    let Some(disk) = disk() else { return };
    let brick = part(&disk, "3001");
    let stud = &of(&brick, "cyl", "M")[0]["pos"];
    let hole = &of(&brick, "cyl", "F")[0]["pos"];
    // The same places across the brick: one brick straight on top of another.
    assert_eq!((&stud[0], &stud[2]), (&hole[0], &hole[2]));
    // And 24 apart in height, which is how far up the second brick's origin goes (LDraw's Y points down).
    assert_eq!(hole[1].as_f64().unwrap() - stud[1].as_f64().unwrap(), 24.0);
}

#[test]
fn a_plate_is_a_brick_a_third_as_high() {
    let Some(disk) = disk() else { return };
    let plate = part(&disk, "3020");
    assert_eq!(of(&plate, "cyl", "M")[0]["grid"], json!([4, 2, 20, 20]));
    assert_eq!(of(&plate, "cyl", "F")[0]["pos"], json!([-30, 8, -10]));
}

#[test]
fn a_baseplate_is_one_line_of_many_studs_and_no_holes() {
    let Some(disk) = disk() else { return };
    let baseplate = part(&disk, "3811");
    assert_eq!(baseplate.len(), 1);
    assert_eq!(baseplate[0]["grid"], json!([32, 32, 20, 20]));
    assert_eq!(baseplate[0]["gender"], "M");
}

#[test]
fn a_stud_on_the_side_of_a_brick_points_out_of_that_side() {
    let Some(disk) = disk() else { return };
    let brick = part(&disk, "87087");
    let studs = of(&brick, "cyl", "M");
    assert_eq!(studs.len(), 2);
    let side = studs.iter().find(|stud| stud.get("ori").is_some()).expect("one stud is turned");
    // On the front face, which is at -10 along Z, half way up.
    assert_eq!(side["pos"], json!([0, 10, -10]));
    // A shape runs along its own -Y. The middle column of the orientation is its Y, in the part: +Z, so it rises towards -Z.
    let ori: Vec<f64> = side["ori"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    assert_eq!((ori[1], ori[4], ori[7]), (0.0, 0.0, 1.0));
}

#[test]
fn a_jumper_takes_a_stud_at_three_places_half_a_stud_apart() {
    let Some(disk) = disk() else { return };
    let jumper = part(&disk, "15573");
    let holes: Vec<&Value> = of(&jumper, "cyl", "F").into_iter().filter(|hole| hole["secs"][0][1] == 6).collect();
    assert_eq!(holes.len(), 1);
    assert_eq!((&holes[0]["pos"], &holes[0]["grid"]), (&json!([-10, 8, 0]), &json!([3, 1, 10, 0])));
}

#[test]
fn a_pin_that_includes_another_pin_is_that_pin_and_no_more() {
    let Some(disk) = disk() else { return };
    // 2780's shadow is one line that includes 3673, whose own starts by clearing what its primitives gave it.
    assert_eq!(part(&disk, "2780"), part(&disk, "3673"));
    assert_eq!(part(&disk, "2780").len(), 2);
}

#[test]
fn a_technic_beam_has_a_hole_for_every_one_of_its_length() {
    let Some(disk) = disk() else { return };
    let beam = part(&disk, "32316");
    let holes = of(&beam, "cyl", "F");
    assert_eq!(holes.len(), 1);
    assert_eq!(holes[0]["grid"], json!([1, 5, 0, 20]));
    assert_eq!((&holes[0]["center"], &holes[0]["slide"]), (&json!(true), &json!(true)));
}

#[test]
fn a_clip_is_found_through_an_include() {
    let Some(disk) = disk() else { return };
    let plate = part(&disk, "4085c");
    assert_eq!(plate.iter().filter(|c| c["kind"] == "clp").count(), 1);
    // And its one stud once, not once more by way of the part it includes.
    assert_eq!(of(&plate, "cyl", "M").len(), 1);
}

#[test]
fn the_same_part_gives_the_same_list_every_time() {
    let Some(disk) = disk() else { return };
    for id in ["3001", "3626cp01", "32316", "3820", "53400c04"] {
        assert_eq!(part(&disk, id), part(&disk, id), "{id}");
    }
}
