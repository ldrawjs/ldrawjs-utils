mod glb;
mod render;

use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use rayon::prelude::*;

use crate::render::{render, srgb_to_linear, Options};

const USAGE: &str = "\
Renders a PNG thumbnail for every part GLB produced by ldraw-to-glb.
A full run also deletes thumbnails of parts that no longer have a GLB.

Usage: part-thumbnails [--parts <dir>] [--out <dir>] [--size <px>] [--color <RRGGBB>] [--only <part,...>]

  --parts   Folder with the part GLB files          (default: ../out/parts)
  --out     Output folder for the PNG files         (default: ../out/thumbnails)
  --size    Image width and height in pixels        (default: 256)
  --color   Colour of the part itself, sRGB hex     (default: BFC4C8)
  --only    Render just these parts, e.g. 3001,3002
";

struct Args {
    parts: PathBuf,
    out: PathBuf,
    only: Option<Vec<String>>,
    options: Options,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        parts: "../out/parts".into(),
        out: "../out/thumbnails".into(),
        only: None,
        options: Options::default(),
    };
    let mut iter = std::env::args().skip(1);
    while let Some(flag) = iter.next() {
        let mut value = || iter.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--parts" => args.parts = value()?.into(),
            "--out" => args.out = value()?.into(),
            "--size" => {
                let size: usize = value()?.parse().map_err(|_| "--size must be a number")?;
                if !(16..=2048).contains(&size) {
                    return Err("--size must be between 16 and 2048".to_string());
                }
                args.options.size = size;
            }
            "--color" => args.options.main_color = srgb_to_linear(parse_hex_color(&value()?)?),
            "--only" => {
                args.only = Some(value()?.split(',').map(|p| p.trim().to_lowercase()).collect())
            }
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    Ok(args)
}

fn parse_hex_color(text: &str) -> Result<[u8; 3], String> {
    let hex = text.trim_start_matches('#');
    match (hex.len(), u32::from_str_radix(hex, 16)) {
        (6, Ok(v)) => Ok([(v >> 16) as u8, (v >> 8) as u8, v as u8]),
        _ => Err(format!("`{text}` is not a colour like BFC4C8")),
    }
}

fn write_png(path: &Path, size: usize, rgba: &[u8]) -> Result<u64, String> {
    let file = fs::File::create(path).map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), size as u32, size as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    // The files are written once and downloaded many times: favour size over speed.
    encoder.set_compression(png::Compression::Best);
    encoder.set_adaptive_filter(png::AdaptiveFilterType::Adaptive);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    fs::metadata(path).map(|m| m.len()).map_err(|e| e.to_string())
}

/// Returns the size of the PNG written, or `None` if the part has nothing to draw.
fn render_part(glb_path: &Path, png_path: &Path, options: &Options) -> Result<Option<u64>, String> {
    let bytes = fs::read(glb_path).map_err(|e| format!("cannot read: {e}"))?;
    let part = glb::load(&bytes)?;
    match render(&part, options) {
        Some(rgba) => write_png(png_path, options.size, &rgba).map(Some),
        None => Ok(None),
    }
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
        Ok(0) => ExitCode::SUCCESS,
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

    let mut ids: Vec<String> = match &args.only {
        Some(only) => only.clone(),
        None => fs::read_dir(&args.parts)
            .map_err(|e| format!("cannot read {}: {e}", args.parts.display()))?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter_map(|name| name.strip_suffix(".glb").map(str::to_string))
            .collect(),
    };
    ids.sort();
    if ids.is_empty() {
        return Err(format!("no GLB files in {}", args.parts.display()));
    }
    fs::create_dir_all(&args.out).map_err(|e| format!("cannot create {}: {e}", args.out.display()))?;
    println!("Rendering {} parts from {}", ids.len(), args.parts.display());
    let removed = if args.only.is_none() { remove_stale(&args.out, &ids)? } else { 0 };

    let done = AtomicUsize::new(0);
    let results: Vec<(String, Result<Option<u64>, String>)> = ids
        .par_iter()
        .map(|id| {
            let glb_path = args.parts.join(format!("{id}.glb"));
            let png_path = args.out.join(format!("{id}.png"));
            let result = render_part(&glb_path, &png_path, &args.options);
            let count = done.fetch_add(1, Ordering::Relaxed) + 1;
            if count % 2000 == 0 {
                println!("  {count} / {}", ids.len());
            }
            (id.clone(), result)
        })
        .collect();

    let (mut written, mut empty, mut bytes) = (0usize, 0usize, 0u64);
    let mut failed = Vec::new();
    for (id, result) in &results {
        match result {
            Ok(Some(size)) => {
                written += 1;
                bytes += size;
            }
            Ok(None) => empty += 1,
            Err(message) => failed.push((id, message)),
        }
    }

    println!();
    println!("Written:      {written}");
    println!("Empty:        {empty}");
    println!("Stale removed: {removed}");
    println!("Failed:       {}", failed.len());
    println!("Image size:   {0} x {0}", args.options.size);
    println!("Output size:  {:.1} MB", bytes as f64 / 1e6);
    println!("Time:         {:.1} s", started.elapsed().as_secs_f64());
    println!("Output:       {}", args.out.display());
    for (id, message) in failed.iter().take(20) {
        println!("  failed {id}: {message}");
    }
    Ok(failed.len())
}

/// Deletes PNG files in `dir` whose part no longer exists. Returns how many.
fn remove_stale(dir: &Path, current: &[String]) -> Result<usize, String> {
    let current: std::collections::HashSet<&str> = current.iter().map(String::as_str).collect();
    let listing = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut removed = 0;
    for entry in listing {
        let path = entry.map_err(|e| e.to_string())?.path();
        let is_png = path.extension().is_some_and(|ext| ext == "png");
        let known = path.file_stem().and_then(|s| s.to_str()).is_some_and(|id| current.contains(id));
        if is_png && !known {
            fs::remove_file(&path).map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
            removed += 1;
        }
    }
    Ok(removed)
}
