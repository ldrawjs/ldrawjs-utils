use crate::math::{Transform, Vec3};

/// Colour code meaning "the colour given by whoever referenced this file".
pub const MAIN_COLOR: u32 = 16;
/// Colour code meaning "the edge colour that belongs to the current colour".
pub const EDGE_COLOR: u32 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Winding {
    Ccw,
    Cw,
}

/// One `0 BFC ...` statement. A statement can carry several options at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Bfc {
    /// `CERTIFY` => `Some(true)`, `NOCERTIFY` => `Some(false)`.
    pub certify: Option<bool>,
    pub winding: Option<Winding>,
    /// `CLIP` => `Some(true)`, `NOCLIP` => `Some(false)`.
    pub clip: Option<bool>,
    pub invert_next: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Bfc(Bfc),
    /// Line type 1.
    SubFile { color: u32, transform: Transform, file: String },
    /// Line type 2.
    Line { color: u32, points: [Vec3; 2] },
    /// Line type 3.
    Triangle { color: u32, points: [Vec3; 3] },
    /// Line type 4.
    Quad { color: u32, points: [Vec3; 4] },
    /// Line type 5: drawn only when both control points are on the same side of the line on screen.
    OptionalLine { color: u32, points: [Vec3; 2], controls: [Vec3; 2] },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    /// 1-based line number.
    pub line: usize,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LdrawFile {
    /// The first line of the file, e.g. `Brick  2 x  4`.
    pub description: String,
    pub name: Option<String>,
    pub author: Option<String>,
    /// The `!LDRAW_ORG` line, e.g. `Part UPDATE 2004-03`.
    pub part_type: Option<String>,
    pub license: Option<String>,
    /// `!CATEGORY`, when the file sets one. Otherwise the category is by
    /// convention the first word of the description.
    pub category: Option<String>,
    /// Every `!KEYWORDS` entry, in file order.
    pub keywords: Vec<String>,
    pub commands: Vec<Command>,
    /// Lines that could not be understood and were skipped.
    pub warnings: Vec<Warning>,
}

/// Parses the text of a single LDraw file. Never fails: malformed lines are
/// skipped and reported in [`LdrawFile::warnings`].
pub fn parse(text: &str) -> LdrawFile {
    let mut file = LdrawFile::default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut seen_first_line = false;

    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let (kind, rest) = split_token(line);
        let is_first = !seen_first_line;
        seen_first_line = true;

        let result = match kind {
            "0" => {
                parse_meta(rest, is_first, &mut file);
                Ok(())
            }
            "1" => parse_subfile(rest).map(|c| file.commands.push(c)),
            "2" => parse_points::<2>(rest).map(|(color, p)| {
                file.commands.push(Command::Line { color, points: p })
            }),
            "3" => parse_points::<3>(rest).map(|(color, p)| {
                file.commands.push(Command::Triangle { color, points: p })
            }),
            "4" => parse_points::<4>(rest).map(|(color, p)| {
                file.commands.push(Command::Quad { color, points: p })
            }),
            "5" => parse_points::<4>(rest).map(|(color, p)| {
                file.commands.push(Command::OptionalLine {
                    color,
                    points: [p[0], p[1]],
                    controls: [p[2], p[3]],
                })
            }),
            other => Err(format!("unknown line type `{other}`")),
        };
        if let Err(message) = result {
            file.warnings.push(Warning { line: index + 1, message });
        }
    }
    file
}

/// Splits off the first whitespace-delimited token; returns it and the trimmed remainder.
fn split_token(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    match s.find(char::is_whitespace) {
        Some(end) => (&s[..end], s[end..].trim_start()),
        None => (s, ""),
    }
}

fn parse_meta(rest: &str, is_first: bool, file: &mut LdrawFile) {
    let (keyword, value) = split_token(rest);
    match keyword {
        "BFC" => {
            file.commands.push(Command::Bfc(parse_bfc(value)));
            return;
        }
        "Name:" => file.name = Some(value.to_string()),
        "Author:" => file.author = Some(value.to_string()),
        "!LDRAW_ORG" => file.part_type = Some(value.to_string()),
        "!LICENSE" => file.license = Some(value.to_string()),
        "!CATEGORY" => file.category = Some(value.to_string()),
        // Keywords are comma separated and may continue over several lines.
        "!KEYWORDS" => file.keywords.extend(
            value.split(',').map(str::trim).filter(|k| !k.is_empty()).map(str::to_string),
        ),
        _ if is_first => file.description = rest.to_string(),
        _ => {}
    }
}

fn parse_bfc(options: &str) -> Bfc {
    let mut bfc = Bfc::default();
    for option in options.split_whitespace() {
        match option {
            "CERTIFY" => bfc.certify = Some(true),
            "NOCERTIFY" => bfc.certify = Some(false),
            "CCW" => bfc.winding = Some(Winding::Ccw),
            "CW" => bfc.winding = Some(Winding::Cw),
            "CLIP" => bfc.clip = Some(true),
            "NOCLIP" => bfc.clip = Some(false),
            "INVERTNEXT" => bfc.invert_next = true,
            _ => {}
        }
    }
    bfc
}

/// Colour codes are decimal, or `0x2RRGGBB` for a direct RGB colour.
fn parse_color(token: &str) -> Result<u32, String> {
    let parsed = match token.strip_prefix("0x").or_else(|| token.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => token.parse::<u32>(),
    };
    parsed.map_err(|_| format!("invalid colour `{token}`"))
}

fn parse_number(token: &str) -> Result<f64, String> {
    match token.parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => Err(format!("invalid number `{token}`")),
    }
}

fn take_numbers<const N: usize>(mut rest: &str) -> Result<([f64; N], &str), String> {
    let mut values = [0.0; N];
    for value in values.iter_mut() {
        let (token, tail) = split_token(rest);
        if token.is_empty() {
            return Err(format!("expected {N} numbers"));
        }
        *value = parse_number(token)?;
        rest = tail;
    }
    Ok((values, rest))
}

fn parse_subfile(rest: &str) -> Result<Command, String> {
    let (color, rest) = split_token(rest);
    let color = parse_color(color)?;
    let (v, rest) = take_numbers::<12>(rest)?;
    // The file name is everything after the matrix; it may contain spaces.
    let file = rest.trim();
    if file.is_empty() {
        return Err("missing file name".to_string());
    }
    Ok(Command::SubFile {
        color,
        transform: Transform {
            t: Vec3::new(v[0], v[1], v[2]),
            m: [v[3], v[4], v[5], v[6], v[7], v[8], v[9], v[10], v[11]],
        },
        file: file.to_string(),
    })
}

fn parse_points<const N: usize>(rest: &str) -> Result<(u32, [Vec3; N]), String> {
    let (color, mut rest) = split_token(rest);
    let color = parse_color(color)?;
    let mut points = [Vec3::ZERO; N];
    for point in points.iter_mut() {
        let (v, tail) = take_numbers::<3>(rest)?;
        *point = Vec3::new(v[0], v[1], v[2]);
        rest = tail;
    }
    Ok((color, points))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_header() {
        let file = parse(
            "0 Brick  2 x  4\n0 Name: 3001.dat\n0 Author: James Jessiman\n\
             0 !LDRAW_ORG Part UPDATE 2004-03\n0 !LICENSE Licensed under CC BY 4.0 : see CAreadme.txt\n",
        );
        assert_eq!(file.description, "Brick  2 x  4");
        assert_eq!(file.name.as_deref(), Some("3001.dat"));
        assert_eq!(file.author.as_deref(), Some("James Jessiman"));
        assert_eq!(file.part_type.as_deref(), Some("Part UPDATE 2004-03"));
        assert!(file.license.unwrap().contains("CC BY 4.0"));
        assert!(file.commands.is_empty());
    }

    #[test]
    fn parses_category_and_keywords() {
        let file = parse(
            "0 Minifig Head\n0 !CATEGORY Minifig\n0 !KEYWORDS set 1066, Rebrickable 3626\n\
             0 !KEYWORDS  grin ,\n",
        );
        assert_eq!(file.category.as_deref(), Some("Minifig"));
        assert_eq!(file.keywords, vec!["set 1066", "Rebrickable 3626", "grin"]);
        assert!(parse("0 Brick  2 x  4\n").category.is_none());
    }

    #[test]
    fn parses_subfile_reference() {
        let file = parse("1 4 10 20 30 1 0 0 0 1 0 0 0 -1 s\\3001s01.dat\r\n");
        match &file.commands[0] {
            Command::SubFile { color, transform, file } => {
                assert_eq!(*color, 4);
                assert_eq!(transform.t, Vec3::new(10.0, 20.0, 30.0));
                assert_eq!(transform.m[8], -1.0);
                assert_eq!(file, "s\\3001s01.dat");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn file_name_may_contain_spaces() {
        let file = parse("1 16 0 0 0 1 0 0 0 1 0 0 0 1 my part.dat");
        assert!(matches!(&file.commands[0], Command::SubFile { file, .. } if file == "my part.dat"));
    }

    #[test]
    fn parses_geometry_lines() {
        let file = parse(
            "2 24 0 0 0 1 0 0\n3 16 0 0 0 1 0 0 0 1 0\n4 16 0 0 0 1 0 0 1 1 0 0 1 0\n\
             5 24 0 0 0 1 0 0 0 1 0 0 -1 0\n",
        );
        assert!(file.warnings.is_empty());
        assert!(matches!(file.commands[0], Command::Line { color: 24, .. }));
        assert!(matches!(file.commands[1], Command::Triangle { color: 16, .. }));
        assert!(matches!(file.commands[2], Command::Quad { color: 16, .. }));
        match &file.commands[3] {
            Command::OptionalLine { points, controls, .. } => {
                assert_eq!(points[1], Vec3::new(1.0, 0.0, 0.0));
                assert_eq!(controls[1], Vec3::new(0.0, -1.0, 0.0));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn parses_bfc_statements() {
        let file = parse("0 BFC CERTIFY CW\n0 BFC INVERTNEXT\n0 BFC NOCLIP\n0 BFC CCW CLIP\n");
        let bfc: Vec<Bfc> = file
            .commands
            .iter()
            .map(|c| match c {
                Command::Bfc(b) => *b,
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(bfc[0].certify, Some(true));
        assert_eq!(bfc[0].winding, Some(Winding::Cw));
        assert!(bfc[1].invert_next);
        assert_eq!(bfc[2].clip, Some(false));
        assert_eq!(bfc[3].winding, Some(Winding::Ccw));
        assert_eq!(bfc[3].clip, Some(true));
    }

    #[test]
    fn parses_direct_colours() {
        let file = parse("3 0x2FF8000 0 0 0 1 0 0 0 1 0");
        assert!(matches!(file.commands[0], Command::Triangle { color: 0x2FF8000, .. }));
    }

    #[test]
    fn malformed_lines_become_warnings() {
        let file = parse("0 Title\n3 16 0 0 0 1 0\n9 what\n2 x 0 0 0 1 1 1\n3 16 0 0 0 1 0 0 0 1 0\n");
        assert_eq!(file.commands.len(), 1);
        assert_eq!(file.warnings.iter().map(|w| w.line).collect::<Vec<_>>(), vec![2, 3, 4]);
    }

    #[test]
    fn comments_are_not_mistaken_for_the_description() {
        let file = parse("0 Title\n0 // a comment\n0 some other meta\n");
        assert_eq!(file.description, "Title");
    }
}
