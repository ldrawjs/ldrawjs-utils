use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use part_connectors::connector::{connectors, Connector};
use part_connectors::resolve::{Resolved, Resolver};
use part_connectors::snap::Dropped;
use part_connectors::{part_id, Disk};
use rayon::prelude::*;
use serde_json::{json, Value};

const USAGE: &str = "\
Works out where every LDraw part connects to others (studs, the holes they go
into, pins, axles, clips), from the LDraw library, the LDCad Shadow Library and
the additions to it that are kept beside this program:

  connectors/<id>.json       the connectors of one part; one file for every part
  connectors-manifest.json   a report of this run: counts, sources, problems

A full run also deletes the files of parts that are no longer in the library.

Usage: part-connectors [--library <dir>] [--shadow <dir>] [--additions <dir>] [--out <dir>]
                       [--only <part,part,...>]

  --library    LDraw folder containing parts/ and p/            (default: ../data/ldraw)
  --shadow     Shadow library folder containing parts/ and p/   (default: ../data/shadow)
  --additions  Our own shadow files, in the same layout         (default: additions)
  --out        Output folder                                    (default: ../out)
  --only       Just these parts, e.g. 3001,3020. A partial run writes their
               files only and leaves the manifest untouched.
";

/// Goes into every file that has connectors: the shadow library's licence asks
/// that what is made from it says where it came from and keeps the licence.
const LICENSE: &str = "CC BY-SA 4.0. Made from the LDCad Shadow Library \
(https://github.com/RolandMelkert/LDCadShadowLibrary), with additions by ldrawjs \
(https://github.com/ldrawjs/ldrawjs-utils), and the LDraw parts library (https://www.ldraw.org).";

struct Args {
    library: PathBuf,
    shadow: PathBuf,
    additions: PathBuf,
    out: PathBuf,
    only: Option<Vec<String>>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        library: "../data/ldraw".into(),
        shadow: "../data/shadow".into(),
        additions: "additions".into(),
        out: "../out".into(),
        only: None,
    };
    let mut iter = std::env::args().skip(1);
    while let Some(flag) = iter.next() {
        let mut value = || iter.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--library" => args.library = value()?.into(),
            "--shadow" => args.shadow = value()?.into(),
            "--additions" => args.additions = value()?.into(),
            "--out" => args.out = value()?.into(),
            "--only" => {
                args.only = Some(
                    value()?.split(',').map(|p| format!("{}.dat", part_id(&p.trim().to_lowercase()))).collect(),
                )
            }
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            if !message.is_empty() {
                eprintln!("error: {message}\n");
            }
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

/// What became of one part.
enum Outcome {
    /// The part was renamed; the file only points at its new name, and has no file here.
    Moved,
    Written { connectors: Vec<Connector>, update: Option<(u32, u32)> },
    Failed(String),
}

fn run(args: &Args) -> Result<(), String> {
    let started = Instant::now();
    // Leaving the additions out by mistake would quietly publish fewer connectors.
    if !args.additions.join("p").is_dir() && !args.additions.join("parts").is_dir() {
        return Err(format!("no additions in {}: it has neither p/ nor parts/", args.additions.display()));
    }
    let disk = Disk::open(&args.library, &args.shadow, Some(&args.additions))
        .map_err(|e| format!("cannot open {} with {}: {e}", args.library.display(), args.shadow.display()))?;
    let files = match &args.only {
        Some(only) => only.clone(),
        None => disk.library.part_files(),
    };
    let out_dir = args.out.join("connectors");
    fs::create_dir_all(&out_dir).map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
    println!(
        "Working out the connectors of {} parts from {} and {} shadow files in {}, {} of them added to from {}",
        files.len(),
        args.library.display(),
        disk.shadow.len(),
        args.shadow.display(),
        disk.added.len(),
        args.additions.display()
    );

    let resolver = Resolver::new(&disk);
    let outcomes: Vec<(String, Outcome)> = files
        .par_iter()
        .map(|file_name| {
            let id = part_id(file_name).to_string();
            let key = format!("parts/{file_name}");
            if disk.library.locate(file_name).map(|(found, _)| found) != Some(key.clone()) {
                return (id, Outcome::Failed("not in the library".to_string()));
            }
            let part = resolver.file(&key);
            if part.description.starts_with("~Moved to") {
                return (id, Outcome::Moved);
            }
            let list = connectors(&part.snaps);
            let path = out_dir.join(format!("{id}.json"));
            let outcome = match write_json(&path, &part_file(&id, &list)) {
                Ok(()) => Outcome::Written { connectors: list, update: part.update },
                Err(message) => Outcome::Failed(message),
            };
            (id, outcome)
        })
        .collect();

    let mut written = BTreeSet::new();
    let mut failed = BTreeMap::new();
    let (mut moved, mut with, mut lines, mut places, mut tubes) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    let mut update = None;
    for (id, outcome) in &outcomes {
        match outcome {
            Outcome::Moved => moved += 1,
            Outcome::Failed(message) => {
                failed.insert(id.clone(), message.clone());
            }
            Outcome::Written { connectors, update: part_update } => {
                written.insert(id.as_str());
                update = update.max(*part_update);
                with += usize::from(!connectors.is_empty());
                lines += connectors.len();
                for connector in connectors {
                    places += connector.places();
                    if connector.is_tube() {
                        tubes += connector.places();
                    }
                    *by_kind.entry(connector.kind().to_string()).or_default() += connector.places();
                }
            }
        }
    }

    // The manifest describes the whole library, and stale files can only be
    // told from a whole run: a partial one does neither.
    let full_run = args.only.is_none();
    let mut removed = 0;
    if full_run {
        removed = remove_stale(&out_dir, &written)?;
        let counts = json!({
            "parts": written.len(),
            "withConnectors": with,
            "withoutConnectors": written.len() - with,
            "moved": moved,
            "connectors": lines,
            "places": places,
            "placesByKind": by_kind,
            "tubeHoles": tubes,
        });
        let manifest = manifest(&disk, &resolver.seen(), args, update, counts, &failed);
        write_json(&args.out.join("connectors-manifest.json"), &manifest)?;
    }

    println!();
    println!("Parts written:       {}", written.len());
    println!("  with connectors:   {with}");
    println!("  without:           {}", written.len() - with);
    println!("Moved (no file):     {moved}");
    println!("Failed:              {}", failed.len());
    println!("Connectors:          {lines} lines, standing for {places} places");
    for (kind, count) in &by_kind {
        println!("  {kind:<18} {count}");
    }
    println!("Tube holes among them: {tubes}");
    println!("Time:                {:.1} s", started.elapsed().as_secs_f64());
    if full_run {
        println!("Stale removed:       {removed}");
        println!("Written:             connectors-manifest.json in {}", args.out.display());
    } else {
        println!("Partial run:         connectors-manifest.json was not updated");
    }
    for (id, message) in failed.iter().take(20) {
        println!("  failed {id}: {message}");
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("{} parts failed", failed.len()))
    }
}

/// The file of one part. A part without connectors has one too, with an empty
/// list, so that whoever asks for a part's file always gets one.
fn part_file(id: &str, list: &[Connector]) -> Value {
    let connectors: Vec<Value> = list.iter().map(Connector::to_json).collect();
    if connectors.is_empty() {
        json!({ "part": id, "connectors": connectors })
    } else {
        json!({ "part": id, "license": LICENSE, "connectors": connectors })
    }
}

/// The report of a whole run: what was made from what, and everything in the
/// shadow library that could not be used.
fn manifest(
    disk: &Disk,
    seen: &[(String, std::sync::Arc<Resolved>)],
    args: &Args,
    update: Option<(u32, u32)>,
    counts: Value,
    failed: &BTreeMap<String, String>,
) -> Value {
    let mut used: BTreeSet<&str> = BTreeSet::new();
    let mut dropped: BTreeMap<&str, [usize; 3]> = BTreeMap::new();
    let mut unresolved: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut malformed: BTreeMap<String, &[String]> = BTreeMap::new();
    let mut ignored: BTreeMap<&str, usize> = BTreeMap::new();
    let mut unknown: BTreeMap<&str, usize> = BTreeMap::new();

    for (key, resolved) in seen {
        if disk.shadow.contains_key(key) {
            used.insert(key);
        }
        used.extend(resolved.included.iter().map(String::as_str));
        for (file, counts) in &resolved.dropped {
            for (total, count) in dropped.entry(file).or_default().iter_mut().zip(counts) {
                *total += count;
            }
        }
        if !resolved.unresolved.is_empty() {
            unresolved.insert(key, resolved.unresolved.iter().map(String::as_str).collect());
        }
        // Shadow lines are not expected in an official file, but they count if they are there.
        if !resolved.notes.malformed.is_empty() {
            malformed.insert(format!("ldraw/{key}"), &resolved.notes.malformed);
        }
        for (name, count) in &resolved.notes.ignored {
            *ignored.entry(name).or_default() += count;
        }
        for (name, count) in &resolved.notes.unknown {
            *unknown.entry(name).or_default() += count;
        }
    }
    for (key, shadow) in &disk.shadow {
        if !shadow.notes.malformed.is_empty() {
            malformed.insert(format!("shadow/{key}"), &shadow.notes.malformed);
        }
        for (name, count) in &shadow.notes.ignored {
            *ignored.entry(name).or_default() += count;
        }
        for (name, count) in &shadow.notes.unknown {
            *unknown.entry(name).or_default() += count;
        }
    }
    let unused: Vec<&str> = {
        let mut keys: Vec<&str> = disk.shadow.keys().map(String::as_str).filter(|key| !used.contains(key)).collect();
        keys.sort_unstable();
        keys
    };
    // For each file whose snaps were lost somewhere: how many, by reason.
    let dropped: BTreeMap<&str, BTreeMap<&str, usize>> = dropped
        .into_iter()
        .map(|(file, counts)| (file, Dropped::NAMES.into_iter().zip(counts).filter(|(_, count)| *count > 0).collect()))
        .collect();

    json!({
        "generator": concat!("part-connectors ", env!("CARGO_PKG_VERSION")),
        "sources": [
            "LDCad Shadow Library, https://github.com/RolandMelkert/LDCadShadowLibrary, CC BY-SA 4.0",
            "Additions to it, part-connectors/additions in https://github.com/ldrawjs/ldrawjs-utils, CC BY-SA 4.0",
            "LDraw parts library, https://www.ldraw.org, CC BY 4.0",
        ],
        "license": LICENSE,
        "libraryUpdate": update.map(|(year, number)| format!("{year}-{number:02}")),
        "shadowCommit": shadow_commit(&args.shadow),
        "units": "LDU",
        "upAxis": "-Y",
        "counts": counts,
        "shadowFiles": { "all": disk.shadow.len(), "used": used.len(), "unused": unused },
        "additions": disk.added,
        "problems": {
            "failed": failed,
            "unresolvedIncludes": unresolved,
            "unreadableLines": malformed,
            "snapsLostToReferences": dropped,
            "unknownToThisProgram": unknown,
            "otherLdcadLines": ignored,
        },
    })
}

/// Which state of the shadow library this was: `scripts/fetch-shadow.sh`
/// leaves the commit it fetched in a file beside the library's folders.
fn shadow_commit(shadow: &Path) -> Option<String> {
    let text = fs::read_to_string(shadow.join("COMMIT")).ok()?;
    Some(text.trim().to_string()).filter(|commit| !commit.is_empty())
}

fn write_json(path: &Path, value: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(value).expect("JSON value serialises");
    bytes.push(b'\n');
    fs::write(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Deletes JSON files in `dir` that no current part produced: leftovers of
/// parts the library has since renamed or dropped. Returns how many.
fn remove_stale(dir: &Path, current: &BTreeSet<&str>) -> Result<usize, String> {
    let listing = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut removed = 0;
    for entry in listing {
        let path = entry.map_err(|e| e.to_string())?.path();
        let is_json = path.extension().is_some_and(|ext| ext == "json");
        let known = path.file_stem().and_then(|s| s.to_str()).is_some_and(|id| current.contains(id));
        if is_json && !known {
            fs::remove_file(&path).map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
            removed += 1;
        }
    }
    Ok(removed)
}
