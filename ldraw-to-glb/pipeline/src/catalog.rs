//! The data files the editor loads at start-up: `catalog.json` (what parts
//! exist and how to find them) and `colors.json` (the LDraw colour table).
//!
//! Both are column-oriented or flat JSON, written with stable ordering so that
//! converting the same library twice gives byte-identical files.

use std::collections::BTreeMap;

use ldraw_parser::{ColorTable, Finish};
use serde_json::{json, Value};

/// Bits of a part's `flags` value. The editor hides most of these by default.
pub mod flags {
    /// Printed: the description says "Pattern", or the id has a `pNN` suffix.
    pub const PATTERN: u32 = 1;
    /// A sticker, or a part with a sticker applied (also by a `dNN` id suffix).
    pub const STICKER: u32 = 2;
    /// `~` prefix: a piece of another part, or obsolete; not for direct use.
    pub const INTERNAL: u32 = 4;
    /// `=` prefix or an Alias type: another name for an existing part.
    pub const ALIAS: u32 = 8;
    /// `_` prefix or a Physical_Colour type: a part fixed to one colour.
    pub const PHYSICAL_COLOUR: u32 = 16;
    /// `|` prefix: made by someone other than the original manufacturer.
    pub const THIRD_PARTY: u32 = 32;
    /// A Shortcut type: several parts assembled into one.
    pub const SHORTCUT: u32 = 64;

    pub const NAMES: [(&str, u32); 7] = [
        ("pattern", PATTERN),
        ("sticker", STICKER),
        ("internal", INTERNAL),
        ("alias", ALIAS),
        ("physicalColour", PHYSICAL_COLOUR),
        ("thirdParty", THIRD_PARTY),
        ("shortcut", SHORTCUT),
    ];
}

/// What the catalog needs to know about one converted part.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub id: String,
    /// The description as the library writes it, e.g. `~Brick  2 x  4`.
    pub description: String,
    pub category: Option<String>,
    pub keywords: Vec<String>,
    /// The `!LDRAW_ORG` line.
    pub part_type: Option<String>,
}

/// The characters LDraw puts in front of a description to classify the part.
const PREFIXES: [char; 4] = ['~', '=', '_', '|'];

/// What a part's id says about it, by the library's naming convention: a
/// base number, an optional variant letter, then `pNN` for a printed pattern
/// or `dNN` for a part with a sticker applied (`3626bp01`, `3001d02`).
///
/// The description usually says the same, but not always: some are
/// misspelled ("Patternn", "Patt.") and some never mention it.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum IdKind {
    Plain,
    Pattern,
    Decorated,
}

fn id_kind(id: &str) -> IdKind {
    let bytes = id.as_bytes();
    // An optional prefix letter (`u9106...`), then the base number.
    let start = usize::from(bytes.first().is_some_and(u8::is_ascii_lowercase));
    let digits = bytes[start..].iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return IdKind::Plain;
    }
    let rest = &bytes[start + digits..];
    // The marker comes right after the number, or after one variant letter.
    for skip in [0, 1] {
        let Some((&marker, code)) = rest.get(skip..).and_then(<[u8]>::split_first) else { continue };
        if skip == 1 && !rest[0].is_ascii_lowercase() {
            continue;
        }
        let code_length = code.iter().take_while(|b| b.is_ascii_alphanumeric()).count();
        if code_length >= 2 {
            match marker {
                b'p' => return IdKind::Pattern,
                b'd' => return IdKind::Decorated,
                _ => {}
            }
        }
    }
    IdKind::Plain
}

fn without_prefix(description: &str) -> &str {
    description.trim_start_matches(|c: char| PREFIXES.contains(&c) || c.is_whitespace())
}

impl Entry {
    /// The description for people: no classification prefix, no number padding.
    pub fn display_description(&self) -> String {
        without_prefix(&self.description).split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// `!CATEGORY` when present, otherwise the first word of the description.
    pub fn category(&self) -> String {
        match self.category.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            Some(category) => category.to_string(),
            None => without_prefix(&self.description)
                .split_whitespace()
                .next()
                .unwrap_or("Other")
                .to_string(),
        }
    }

    pub fn flags(&self) -> u32 {
        let leading: Vec<char> =
            self.description.chars().take_while(|c| PREFIXES.contains(c)).collect();
        let part_type = self.part_type.as_deref().unwrap_or("");
        let has_word =
            |word: &str| self.description.split_whitespace().any(|w| w == word);

        let kind = id_kind(&self.id);
        let mut flags = 0;
        if has_word("Pattern") || kind == IdKind::Pattern {
            flags |= flags::PATTERN;
        }
        if has_word("Sticker") || kind == IdKind::Decorated {
            flags |= flags::STICKER;
        }
        if leading.contains(&'~') {
            flags |= flags::INTERNAL;
        }
        if leading.contains(&'=') || part_type.contains("Alias") {
            flags |= flags::ALIAS;
        }
        if leading.contains(&'_') || part_type.contains("Physical_Colour") {
            flags |= flags::PHYSICAL_COLOUR;
        }
        if leading.contains(&'|') {
            flags |= flags::THIRD_PARTY;
        }
        if part_type.starts_with("Shortcut") {
            flags |= flags::SHORTCUT;
        }
        flags
    }

    /// The library release this file last changed in, e.g. `(2004, 3)`.
    fn update(&self) -> Option<(u32, u32)> {
        let rest = self.part_type.as_deref()?.split("UPDATE ").nth(1)?;
        let (year, number) = rest.split_whitespace().next()?.split_once('-')?;
        Some((year.parse().ok()?, number.parse().ok()?))
    }
}

/// The newest library release any of the parts belongs to, e.g. `2024-06`.
pub fn library_update(entries: &[Entry]) -> Option<String> {
    entries.iter().filter_map(Entry::update).max().map(|(y, n)| format!("{y}-{n:02}"))
}

/// Builds `catalog.json`. Parts are listed in LDraw's own order: by
/// description, whose number padding makes "2 x 4" sort before "2 x 10".
pub fn build_catalog(mut entries: Vec<Entry>, aliases: &BTreeMap<String, String>) -> Value {
    let update = library_update(&entries);
    entries.sort_by(|a, b| {
        (without_prefix(&a.description), &a.id).cmp(&(without_prefix(&b.description), &b.id))
    });

    let categories: Vec<String> = {
        let mut names: Vec<String> = entries.iter().map(Entry::category).collect();
        names.sort();
        names.dedup();
        names
    };
    let category_index: BTreeMap<&str, usize> =
        categories.iter().enumerate().map(|(i, name)| (name.as_str(), i)).collect();

    let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
    let descriptions: Vec<String> = entries.iter().map(Entry::display_description).collect();
    let category: Vec<usize> =
        entries.iter().map(|e| category_index[e.category().as_str()]).collect();
    let keywords: Vec<String> = entries.iter().map(|e| e.keywords.join(", ")).collect();
    let part_flags: Vec<u32> = entries.iter().map(Entry::flags).collect();
    let flag_names: BTreeMap<&str, u32> = flags::NAMES.into_iter().collect();

    json!({
        "version": 1,
        "source": "LDraw parts library, https://www.ldraw.org, CC BY 4.0",
        "libraryUpdate": update,
        "flags": flag_names,
        "categories": categories,
        // One entry per part in each array; the same index is the same part.
        "parts": {
            "id": ids,
            "description": descriptions,
            "category": category,
            "keywords": keywords,
            "flags": part_flags,
        },
        // Old part ids that now go by another name: old -> new.
        "aliases": aliases,
    })
}

fn hex(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

fn finish_name(finish: Finish) -> &'static str {
    match finish {
        Finish::Solid => "solid",
        Finish::Chrome => "chrome",
        Finish::Pearlescent => "pearlescent",
        Finish::Rubber => "rubber",
        Finish::MatteMetallic => "matteMetallic",
        Finish::Metal => "metal",
        Finish::Material => "material",
    }
}

/// Builds `colors.json` from the library's `LDConfig.ldr`, ordered by code.
pub fn build_colors(colors: &ColorTable) -> Value {
    let mut sorted: Vec<_> = colors.iter().collect();
    sorted.sort_by_key(|c| c.code);
    let list: Vec<Value> = sorted
        .into_iter()
        .map(|c| {
            let mut color = json!({
                "code": c.code,
                "name": c.name.replace('_', " "),
                "value": hex(c.value),
                "edge": hex(c.edge),
                "finish": finish_name(c.finish),
            });
            // Only present when the colour is see-through or glows.
            if let Some(alpha) = c.alpha {
                color["alpha"] = json!(alpha);
            }
            if let Some(luminance) = c.luminance {
                color["luminance"] = json!(luminance);
            }
            color
        })
        .collect();
    json!({
        "version": 1,
        "source": "LDConfig.ldr, LDraw parts library, https://www.ldraw.org, CC BY 4.0",
        "colors": list,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, description: &str) -> Entry {
        Entry { id: id.to_string(), description: description.to_string(), ..Entry::default() }
    }

    fn typed(id: &str, description: &str, part_type: &str) -> Entry {
        Entry { part_type: Some(part_type.to_string()), ..entry(id, description) }
    }

    #[test]
    fn description_is_cleaned_for_display() {
        assert_eq!(entry("3001", "Brick  2 x  4").display_description(), "Brick 2 x 4");
        assert_eq!(entry("x", "~Brick  2 x  4 Hull Inside").display_description(), "Brick 2 x 4 Hull Inside");
        assert_eq!(entry("x", "=Minifig  Helmet").display_description(), "Minifig Helmet");
    }

    #[test]
    fn category_comes_from_the_header_or_the_first_word() {
        assert_eq!(entry("3001", "Brick  2 x  4").category(), "Brick");
        assert_eq!(entry("x", "~Technic Axle  4").category(), "Technic");
        let explicit = Entry { category: Some("Minifig Headwear".into()), ..entry("x", "Minifig Hat") };
        assert_eq!(explicit.category(), "Minifig Headwear");
        assert_eq!(entry("x", "").category(), "Other");
    }

    #[test]
    fn flags_follow_the_ldraw_conventions() {
        assert_eq!(entry("3001", "Brick  2 x  4").flags(), 0);
        assert_eq!(entry("x", "Brick  1 x  4 with Red Stripe Pattern").flags(), flags::PATTERN);
        assert_eq!(entry("x", "Sticker  2 x  3 with Logo").flags(), flags::STICKER);
        assert_eq!(entry("x", "~Brick  2 x  4 Inside").flags(), flags::INTERNAL);
        assert_eq!(entry("x", "=Minifig Helmet").flags(), flags::ALIAS);
        assert_eq!(entry("x", "_Technic Gearbox Black").flags(), flags::PHYSICAL_COLOUR);
        assert_eq!(entry("x", "|Baseplate 21 x 31").flags(), flags::THIRD_PARTY);
        assert_eq!(typed("x", "Car Base", "Shortcut UPDATE 2010-01").flags(), flags::SHORTCUT);
        assert_eq!(typed("x", "Hinge", "Part Alias UPDATE 2010-01").flags(), flags::ALIAS);
        // A word that merely contains "Pattern" is not a pattern.
        assert_eq!(entry("x", "Tile Patterned Glass").flags(), 0);
        assert_eq!(
            typed("x", "~Tile with Sticker", "Shortcut Physical_Colour UPDATE 2020-01").flags(),
            flags::STICKER | flags::INTERNAL | flags::PHYSICAL_COLOUR | flags::SHORTCUT
        );
    }

    #[test]
    fn the_id_marks_patterns_and_decorated_parts_the_description_misses() {
        assert_eq!(id_kind("3001"), IdKind::Plain);
        assert_eq!(id_kind("3626b"), IdKind::Plain);
        assert_eq!(id_kind("3004p01"), IdKind::Pattern);
        assert_eq!(id_kind("3626bp01"), IdKind::Pattern);
        assert_eq!(id_kind("3626bpc42"), IdKind::Pattern);
        assert_eq!(id_kind("u9106p03c01"), IdKind::Pattern);
        assert_eq!(id_kind("3001d02"), IdKind::Decorated);
        assert_eq!(id_kind("3068bdfd"), IdKind::Decorated);
        // A lone letter is a mould variant, and `c01` marks an assembly.
        assert_eq!(id_kind("4085d"), IdKind::Plain);
        assert_eq!(id_kind("3062p"), IdKind::Plain);
        assert_eq!(id_kind("973c01"), IdKind::Plain);
        assert_eq!(id_kind("stud"), IdKind::Plain);
        assert_eq!(id_kind(""), IdKind::Plain);

        // Misspelled and silent descriptions are caught through the id.
        assert_eq!(entry("98138pn8", "Tile 1 x 1 Round with Ninjago Patternn").flags(), flags::PATTERN);
        assert_eq!(entry("3626bpc42", "Minifig Head Female with Black Eyes").flags(), flags::PATTERN);
        assert_eq!(entry("3069bd0a", "Tile 1 x 2 with Gauge").flags(), flags::STICKER);
    }

    #[test]
    fn library_update_is_the_newest_release_seen() {
        let entries = vec![
            typed("a", "A", "Part UPDATE 2004-03"),
            typed("b", "B", "Part UPDATE 2024-06"),
            typed("c", "C", "Shortcut UPDATE 2024-02"),
            typed("d", "D", "Part ORIGINAL"),
            entry("e", "E"),
        ];
        assert_eq!(library_update(&entries).as_deref(), Some("2024-06"));
        assert_eq!(library_update(&[entry("e", "E")]), None);
    }

    #[test]
    fn catalog_columns_line_up_and_follow_ldraw_order() {
        let entries = vec![
            entry("3008", "Brick  1 x  8"),
            Entry { keywords: vec!["plate".into(), "flat".into()], ..entry("3020", "Plate  2 x  4") },
            entry("6111", "Brick  1 x 10"),
            entry("3001", "Brick  2 x  4"),
            entry("9999", "~Brick  1 x  9 Inside"),
        ];
        let aliases: BTreeMap<String, String> = [("3001old".to_string(), "3001".to_string())].into();
        let catalog = build_catalog(entries, &aliases);

        // The padding in the raw descriptions puts 8 before 9 before 10.
        assert_eq!(catalog["parts"]["id"], json!(["3008", "9999", "6111", "3001", "3020"]));
        assert_eq!(catalog["parts"]["description"][2], "Brick 1 x 10");
        assert_eq!(catalog["categories"], json!(["Brick", "Plate"]));
        assert_eq!(catalog["parts"]["category"], json!([0, 0, 0, 0, 1]));
        assert_eq!(catalog["parts"]["keywords"][4], "plate, flat");
        assert_eq!(catalog["parts"]["flags"], json!([0, flags::INTERNAL, 0, 0, 0]));
        assert_eq!(catalog["aliases"]["3001old"], "3001");
        assert_eq!(catalog["flags"]["pattern"], 1);

        let columns = catalog["parts"].as_object().unwrap();
        assert!(columns.values().all(|c| c.as_array().unwrap().len() == 5));
    }

    #[test]
    fn catalog_does_not_depend_on_input_order() {
        let a = vec![entry("1", "Brick  1 x  1"), entry("2", "Plate  1 x  1"), entry("3", "Brick  1 x  1")];
        let mut b = a.clone();
        b.reverse();
        let none = BTreeMap::new();
        assert_eq!(build_catalog(a, &none).to_string(), build_catalog(b, &none).to_string());
    }

    #[test]
    fn colors_are_listed_by_code_with_readable_names() {
        let table = ColorTable::parse(
            "0 !COLOUR Trans_Red   CODE 36 VALUE #C91A09 EDGE #880000 ALPHA 128\n\
             0 !COLOUR Black       CODE  0 VALUE #1B2A34 EDGE #808080\n\
             0 !COLOUR Chrome_Gold CODE 334 VALUE #DFC176 EDGE #C2982E CHROME\n",
        );
        let colors = build_colors(&table);
        let list = colors["colors"].as_array().unwrap();
        let codes: Vec<u64> = list.iter().map(|c| c["code"].as_u64().unwrap()).collect();
        assert_eq!(codes, vec![0, 36, 334]);
        assert_eq!(list[0], json!({
            "code": 0, "name": "Black", "value": "#1B2A34", "edge": "#808080", "finish": "solid"
        }));
        assert_eq!(list[1]["name"], "Trans Red");
        assert_eq!(list[1]["alpha"], 128);
        assert_eq!(list[2]["finish"], "chrome");
    }
}
