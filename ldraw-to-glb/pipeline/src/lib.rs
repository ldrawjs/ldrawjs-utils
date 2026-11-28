//! Converts LDraw parts into GLB files.
//!
//! Each part becomes one GLB whose geometry is already in glTF space:
//! metres, +Y up, with the part's own origin preserved.

pub mod catalog;
pub mod glb;
pub mod mesh;

use ldraw_parser::{resolve, Command, Library, MAIN_COLOR};

use crate::glb::{write_glb, PartInfo};
use crate::mesh::PartMesh;

#[derive(Debug)]
pub struct Converted {
    pub glb: Vec<u8>,
    /// The description exactly as the library writes it, padding included.
    pub description: String,
    /// `!CATEGORY` from the header, if any.
    pub category: Option<String>,
    pub keywords: Vec<String>,
    /// The `!LDRAW_ORG` line, e.g. `Part UPDATE 2004-03`.
    pub part_type: Option<String>,
    pub triangles: usize,
    pub vertices: usize,
    pub lines: usize,
    /// Conditional lines written to the file; zero unless they were asked for.
    pub conditional_lines: usize,
    /// Cubic metres; negative means the faces point inwards.
    pub signed_volume: f64,
    /// Triangles drawn from both sides because the part asks for it (NOCLIP)
    /// or does not vouch for its winding.
    pub double_sided_triangles: usize,
    /// Referenced files that were not found in the library.
    pub missing: Vec<String>,
    /// Number of lines in the part's own file that could not be parsed.
    pub parse_warnings: usize,
}

#[derive(Debug)]
pub enum Outcome {
    Converted(Box<Converted>),
    /// The part was renamed; the file only points at its new name.
    Alias { target: String },
    /// Nothing to draw.
    Empty { description: String },
    Failed(String),
}

/// `3001.dat` -> `3001`.
pub fn part_id(file_name: &str) -> &str {
    file_name.strip_suffix(".dat").unwrap_or(file_name)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Also store LDraw's conditional lines (type 5), in a second scene.
    pub conditional_lines: bool,
}

pub fn convert_part(library: &Library, file_name: &str, options: Options) -> Outcome {
    let file = match library.read_part(file_name) {
        Ok(file) => file,
        Err(error) => return Outcome::Failed(format!("cannot read: {error}")),
    };

    if let Some(target) = moved_to(&file) {
        return Outcome::Alias { target };
    }

    let geometry = resolve(&file, library);
    let mesh: PartMesh = mesh::build(&geometry);
    let info = PartInfo {
        id: part_id(file_name),
        file: file_name,
        description: &file.description,
        author: file.author.as_deref(),
        license: file.license.as_deref(),
    };
    let Some(glb) = write_glb(&mesh, &info, &library.colors, options.conditional_lines) else {
        return Outcome::Empty { description: file.description };
    };

    Outcome::Converted(Box::new(Converted {
        glb,
        triangles: mesh.triangle_count(),
        vertices: mesh.vertex_count(),
        lines: mesh.line_count(),
        conditional_lines: if options.conditional_lines { mesh.conditional_line_count() } else { 0 },
        signed_volume: mesh.signed_volume(),
        double_sided_triangles: geometry.triangles.iter().filter(|t| t.double_sided).count(),
        missing: geometry.missing,
        parse_warnings: file.warnings.len(),
        description: file.description,
        category: file.category,
        keywords: file.keywords,
        part_type: file.part_type,
    }))
}

/// A `~Moved to` file is a single untransformed reference to the part's new name.
fn moved_to(file: &ldraw_parser::LdrawFile) -> Option<String> {
    if !file.description.starts_with("~Moved to") {
        return None;
    }
    let mut references = file.commands.iter().filter(|c| !matches!(c, Command::Bfc(_)));
    match (references.next(), references.next()) {
        (Some(Command::SubFile { color, transform, file }), None)
            if *color == MAIN_COLOR && transform.is_identity() && !file.contains(['/', '\\']) =>
        {
            Some(part_id(&file.to_lowercase()).to_string())
        }
        _ => None,
    }
}
