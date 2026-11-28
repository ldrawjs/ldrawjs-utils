use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    Solid,
    Chrome,
    Pearlescent,
    Rubber,
    MatteMetallic,
    Metal,
    /// `MATERIAL ...` (glitter, speckle and the like).
    Material,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Color {
    pub code: u32,
    pub name: String,
    /// sRGB.
    pub value: [u8; 3],
    /// sRGB colour of the edge lines drawn on parts of this colour.
    pub edge: [u8; 3],
    /// 0 (invisible) to 255 (opaque); `None` means opaque.
    pub alpha: Option<u8>,
    pub luminance: Option<u8>,
    pub finish: Finish,
}

/// The colour definitions of an `LDConfig.ldr` file.
#[derive(Clone, Debug, Default)]
pub struct ColorTable {
    colors: HashMap<u32, Color>,
}

impl ColorTable {
    pub fn parse(text: &str) -> ColorTable {
        let mut colors = HashMap::new();
        for line in text.lines() {
            if let Some(color) = parse_colour_line(line) {
                colors.insert(color.code, color);
            }
        }
        ColorTable { colors }
    }

    pub fn get(&self, code: u32) -> Option<&Color> {
        self.colors.get(&code)
    }

    pub fn len(&self) -> usize {
        self.colors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.colors.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Color> {
        self.colors.values()
    }
}

/// `0 !COLOUR <name> CODE <n> VALUE #RRGGBB EDGE #RRGGBB [ALPHA a] [LUMINANCE l] [finish ...]`
fn parse_colour_line(line: &str) -> Option<Color> {
    let mut tokens = line.split_whitespace();
    if tokens.next()? != "0" || tokens.next()? != "!COLOUR" {
        return None;
    }
    let name = tokens.next()?.to_string();
    let mut code = None;
    let mut value = None;
    let mut edge = None;
    let mut alpha = None;
    let mut luminance = None;
    let mut finish = Finish::Solid;

    while let Some(token) = tokens.next() {
        match token {
            "CODE" => code = tokens.next()?.parse().ok(),
            "VALUE" => value = parse_rgb(tokens.next()?),
            "EDGE" => edge = parse_rgb(tokens.next()?),
            "ALPHA" => alpha = tokens.next()?.parse().ok(),
            "LUMINANCE" => luminance = tokens.next()?.parse().ok(),
            "CHROME" => finish = Finish::Chrome,
            "PEARLESCENT" => finish = Finish::Pearlescent,
            "RUBBER" => finish = Finish::Rubber,
            "MATTE_METALLIC" => finish = Finish::MatteMetallic,
            "METAL" => finish = Finish::Metal,
            "MATERIAL" => {
                // The rest of the line describes the material's own parameters.
                finish = Finish::Material;
                break;
            }
            _ => {}
        }
    }

    Some(Color { code: code?, name, value: value?, edge: edge?, alpha, luminance, finish })
}

fn parse_rgb(token: &str) -> Option<[u8; 3]> {
    let hex = token.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colour_definitions() {
        let table = ColorTable::parse(
            "0 LDraw.org Configuration File\n\
             0 !COLOUR Black            CODE   0   VALUE #1B2A34   EDGE #808080\n\
             0 !COLOUR Trans_Red        CODE  36   VALUE #C91A09   EDGE #880000   ALPHA 128\n\
             0 !COLOUR Chrome_Gold      CODE 334   VALUE #DFC176   EDGE #C2982E   CHROME\n\
             0 !COLOUR Glitter          CODE 114   VALUE #DF6695   EDGE #B9275F   ALPHA 128   MATERIAL GLITTER VALUE #B92790 FRACTION 0.17\n",
        );
        assert_eq!(table.len(), 4);
        let black = table.get(0).unwrap();
        assert_eq!(black.value, [0x1B, 0x2A, 0x34]);
        assert_eq!(black.edge, [0x80, 0x80, 0x80]);
        assert_eq!(black.alpha, None);
        assert_eq!(table.get(36).unwrap().alpha, Some(128));
        assert_eq!(table.get(334).unwrap().finish, Finish::Chrome);
        // The glitter's own VALUE must not overwrite the base colour.
        let glitter = table.get(114).unwrap();
        assert_eq!(glitter.value, [0xDF, 0x66, 0x95]);
        assert_eq!(glitter.finish, Finish::Material);
    }
}
