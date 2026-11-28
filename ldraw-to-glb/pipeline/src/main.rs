use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use ldraw_parser::Library;
use ldraw_pipeline::catalog::{build_catalog, build_colors, library_update, Entry};
use ldraw_pipeline::{convert_part, part_id, Options, Outcome};
use rayon::prelude::*;
use serde_json::json;

const USAGE: &str = "\
Converts the LDraw parts library into the files the editor needs:

  parts/<id>.glb   one model per part
  catalog.json     what parts exist: descriptions, categories, keywords
  colors.json      the LDraw colour table
  manifest.json    a report of this run: sizes, counts, problems

A full run also deletes GLB files of parts that are no longer in the library.

Usage: ldraw2glb [--library <dir>] [--out <dir>] [--only <part,part,...>] [--conditional-lines]

  --library  LDraw folder containing parts/ and p/   (default: ../data/ldraw)
  --out      Output folder                           (default: ../out)
  --only     Convert just these parts, e.g. 3001,3002. A partial run writes
             the GLB files only and leaves the three JSON files untouched.
  --conditional-lines
             Also store LDraw's conditional lines (silhouette hints for
             curved surfaces). Off by default: adds about 40% to the files.
";

struct Args {
    library: PathBuf,
    out: PathBuf,
    only: Option<Vec<String>>,
    options: Options,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        library: "../data/ldraw".into(),
        out: "../out".into(),
        only: None,
        options: Options::default(),
    };
    let mut iter = std::env::args().skip(1);
    while let Some(flag) = iter.next() {
        let mut value = || iter.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--library" => args.library = value()?.into(),
            "--out" => args.out = value()?.into(),
            "--only" => {
                args.only = Some(
                    value()?
                        .split(',')
                        .map(|p| format!("{}.dat", part_id(&p.trim().to_lowercase())))
                        .collect(),
                )
            }
            "--conditional-lines" => args.options.conditional_lines = true,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(args)
}

/// What the run recorded about one part, for the manifest and the summary.
struct Record {
    file_name: String,
    outcome: Summary,
}

enum Summary {
    Converted {
        entry: Entry,
        bytes: usize,
        triangles: usize,
        vertices: usize,
        lines: usize,
        conditional_lines: usize,
        signed_volume: f64,
        double_sided_triangles: usize,
        missing: Vec<String>,
        parse_warnings: usize,
    },
    Alias(String),
    Empty(String),
    Failed(String),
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
        Ok(failed) if failed == 0 => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Returns the number of parts that failed.
fn run(args: &Args) -> Result<usize, String> {
    let started = Instant::now();
    let library = Library::open(&args.library)
        .map_err(|e| format!("cannot open library {}: {e}", args.library.display()))?;
    if library.colors.is_empty() {
        eprintln!("warning: no colours found in LDConfig.ldr; fixed colours will be grey");
    }

    let files = match &args.only {
        Some(only) => only.clone(),
        None => library.part_files(),
    };
    let parts_dir = args.out.join("parts");
    fs::create_dir_all(&parts_dir).map_err(|e| format!("cannot create {}: {e}", parts_dir.display()))?;
    println!("Converting {} parts from {}", files.len(), args.library.display());

    let done = AtomicUsize::new(0);
    let records: Vec<Record> = files
        .par_iter()
        .map(|file_name| {
            let outcome = match convert_part(&library, file_name, args.options) {
                Outcome::Converted(c) => {
                    let path = parts_dir.join(format!("{}.glb", part_id(file_name)));
                    match fs::write(&path, &c.glb) {
                        Ok(()) => Summary::Converted {
                            entry: Entry {
                                id: part_id(file_name).to_string(),
                                description: c.description,
                                category: c.category,
                                keywords: c.keywords,
                                part_type: c.part_type,
                            },
                            bytes: c.glb.len(),
                            triangles: c.triangles,
                            vertices: c.vertices,
                            lines: c.lines,
                            conditional_lines: c.conditional_lines,
                            signed_volume: c.signed_volume,
                            double_sided_triangles: c.double_sided_triangles,
                            missing: c.missing,
                            parse_warnings: c.parse_warnings,
                        },
                        Err(e) => Summary::Failed(format!("cannot write {}: {e}", path.display())),
                    }
                }
                Outcome::Alias { target } => Summary::Alias(target),
                Outcome::Empty { description } => Summary::Empty(description),
                Outcome::Failed(message) => Summary::Failed(message),
            };
            let count = done.fetch_add(1, Ordering::Relaxed) + 1;
            if count % 2000 == 0 {
                println!("  {count} / {}", files.len());
            }
            Record { file_name: file_name.clone(), outcome }
        })
        .collect();

    let mut parts = BTreeMap::new();
    let mut aliases = BTreeMap::new();
    let mut empty = BTreeMap::new();
    let mut failed = BTreeMap::new();
    let mut problems = BTreeMap::new();
    let (mut total_bytes, mut total_triangles, mut double_sided) = (0usize, 0usize, 0usize);
    let mut inside_out = Vec::new();
    let mut entries: Vec<Entry> = Vec::new();

    for record in &records {
        let id = part_id(&record.file_name).to_string();
        match &record.outcome {
            Summary::Converted {
                entry,
                bytes,
                triangles,
                vertices,
                lines,
                conditional_lines,
                signed_volume,
                double_sided_triangles,
                missing,
                parse_warnings,
            } => {
                total_bytes += bytes;
                total_triangles += triangles;
                entries.push(entry.clone());
                if *double_sided_triangles > 0 {
                    double_sided += 1;
                } else if *signed_volume < 0.0 {
                    // Only meaningful when every face has a known front.
                    inside_out.push(id.clone());
                }
                if !missing.is_empty() || *parse_warnings > 0 {
                    problems.insert(
                        id.clone(),
                        json!({ "missingFiles": missing, "unparsedLines": parse_warnings }),
                    );
                }
                parts.insert(
                    id.clone(),
                    json!({
                        "file": format!("parts/{id}.glb"),
                        "description": entry.description,
                        "bytes": bytes,
                        "triangles": triangles,
                        "vertices": vertices,
                        "lines": lines,
                        "conditionalLines": conditional_lines,
                    }),
                );
            }
            Summary::Alias(target) => {
                aliases.insert(id, target.clone());
            }
            Summary::Empty(description) => {
                empty.insert(id, description.clone());
            }
            Summary::Failed(message) => {
                failed.insert(id, message.clone());
            }
        }
    }

    let manifest = json!({
        "generator": concat!("ldraw2glb ", env!("CARGO_PKG_VERSION")),
        "source": "LDraw parts library, https://www.ldraw.org",
        "libraryUpdate": library_update(&entries),
        "units": "metres",
        "upAxis": "+Y",
        "ldrawUnitInMetres": ldraw_pipeline::mesh::LDU_TO_METERS,
        "parts": parts,
        "aliases": aliases,
        "empty": empty,
        "failed": failed,
        "problems": problems,
    });
    // The JSON files describe the whole library, so only a full run may write
    // them; a partial run would leave them listing a handful of parts.
    let full_run = args.only.is_none();
    let mut removed = 0;
    if full_run {
        println!("Library update:   {}", library_update(&entries).as_deref().unwrap_or("unknown"));
        let converted: BTreeSet<&str> = parts.keys().map(String::as_str).collect();
        removed = remove_stale(&parts_dir, &converted)?;
        write_json(&args.out.join("manifest.json"), &manifest)?;
        write_json(&args.out.join("catalog.json"), &build_catalog(entries, &aliases))?;
        write_json(&args.out.join("colors.json"), &build_colors(&library.colors))?;
    }

    println!();
    println!("Converted:        {}", parts.len());
    println!("Aliases (moved):  {}", aliases.len());
    println!("Empty:            {}", empty.len());
    println!("Failed:           {}", failed.len());
    println!("With problems:    {}", problems.len());
    println!("Double-sided:     {double_sided}");
    println!("Negative volume:  {}", inside_out.len());
    println!("Triangles:        {total_triangles}");
    println!("Output size:      {:.1} MB", total_bytes as f64 / 1e6);
    println!("Time:             {:.1} s", started.elapsed().as_secs_f64());
    if full_run {
        println!("Stale removed:    {removed}");
        println!("Written:          manifest.json, catalog.json, colors.json in {}", args.out.display());
    } else {
        println!("Partial run:      manifest.json, catalog.json and colors.json were not updated");
    }
    for (id, message) in failed.iter().take(20) {
        println!("  failed {id}: {message}");
    }
    if !inside_out.is_empty() {
        let shown: Vec<&str> = inside_out.iter().take(20).map(String::as_str).collect();
        println!("  negative volume (first {}): {}", shown.len(), shown.join(", "));
    }
    Ok(failed.len())
}

fn write_json(path: &Path, value: &serde_json::Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(value).expect("JSON value serialises");
    bytes.push(b'\n');
    fs::write(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Deletes GLB files in `dir` that no current part produced: leftovers of
/// parts the library has since renamed or dropped. Returns how many.
fn remove_stale(dir: &Path, current: &BTreeSet<&str>) -> Result<usize, String> {
    let listing = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut removed = 0;
    for entry in listing {
        let path = entry.map_err(|e| e.to_string())?.path();
        let is_glb = path.extension().is_some_and(|ext| ext == "glb");
        let known = path.file_stem().and_then(|s| s.to_str()).is_some_and(|id| current.contains(id));
        if is_glb && !known {
            fs::remove_file(&path).map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
            removed += 1;
        }
    }
    Ok(removed)
}
