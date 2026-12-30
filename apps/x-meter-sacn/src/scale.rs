// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The POD-22 scale and colours, in Rust: the same segments and the same colours as the face.
//!
//! Why: a lamp on the rig must be the lamp on the screen. The face's tables are in the POD-22 repository
//! (XTM.WBSps.ca/POD22.WBSps.ca/web/pod22/scale.ts, colors.ts, and the 16 wide segments in ../pod22-micro.ts). This
//! file mirrors them, and the test `mirrors_the_face` reads those TypeScript files and fails when the two differ. So a
//! change to the face's scale or colours stops the Tap build until this file follows.
//!
//! The scales (one fixture per segment, the bottom segment first, `PK` last):
//! - `STD`: the POD-22 and the micro POD-22: 41 segments, PR (−45) … +14, `PK`.
//! - `EXT`: the POD-22's extended range: 57 segments, −100 … +22, `PK`.
//! - WIDE: the wide micro bars of the 5.1 strip (AMS-81): 16 of the `STD` segments.

/// The labels of the standard range (PR … `PK`). Mirror of SCALE_STANDARD.
pub const SCALE_STANDARD: [&str; 41] = [
    "PR", "-36", "-32", "-28", "-26", "-24", "-22", "-20", "-18", "-16", "-15", "-14", "-13", "-12", "-11", "-10", "-9", "-8",
    "-7", "-6", "-5", "-4", "-3", "-2", "-1", "0", "+1", "+2", "+3", "+4", "+5", "+6", "+7", "+8", "+9", "+10", "+11", "+12",
    "+13", "+14", "PK",
];
/// The decibel thresholds of the standard range. Mirror of THRESHOLDS_STANDARD.
pub const THRESHOLDS_STANDARD: [f64; 40] = [
    -45., -36., -32., -28., -26., -24., -22., -20., -18., -16., -15., -14., -13., -12., -11., -10., -9., -8., -7., -6., -5.,
    -4., -3., -2., -1., 0., 1., 2., 3., 4., 5., 6., 7., 8., 9., 10., 11., 12., 13., 14.,
];
/// The labels of the extended range. Mirror of SCALE_EXTENDED.
pub const SCALE_EXTENDED: [&str; 57] = [
    "-100", "-90", "-80", "-70", "-60", "-55", "-50", "-45", "PR", "-36", "-32", "-28", "-26", "-24", "-22", "-20", "-18",
    "-16", "-15", "-14", "-13", "-12", "-11", "-10", "-9", "-8", "-7", "-6", "-5", "-4", "-3", "-2", "-1", "0", "+1", "+2",
    "+3", "+4", "+5", "+6", "+7", "+8", "+9", "+10", "+11", "+12", "+13", "+14", "+15", "+16", "+17", "+18", "+19", "+20",
    "+21", "+22", "PK",
];
/// The decibel thresholds of the extended range. Mirror of THRESHOLDS_EXTENDED.
pub const THRESHOLDS_EXTENDED: [f64; 57] = [
    -100., -90., -80., -70., -60., -55., -50., -45., -42., -36., -32., -28., -26., -24., -22., -20., -18., -16., -15., -14.,
    -13., -12., -11., -10., -9., -8., -7., -6., -5., -4., -3., -2., -1., 0., 1., 2., 3., 4., 5., 6., 7., 8., 9., 10., 11.,
    12., 13., 14., 15., 16., 17., 18., 19., 20., 21., 22., 24.,
];
/// The 16 segments of the wide micro bars. Mirror of WIDE_SEGMENTS (pod22-micro.ts).
pub const WIDE_SEGMENTS: [&str; 16] = ["PK", "+12", "+8", "+6", "+4", "+2", "0", "-2", "-4", "-6", "-8", "-10", "-12", "-20", "-28", "-36"];

/// The colour rules of a lit segment, in the order of segBase (colors.ts): (rule, its number, colour). `PK` (`p = maxP`)
/// comes first and has no number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rule {
    /// p ≥ n
    AtLeast(i32),
    /// p = n
    Is(i32),
    /// p = a or p = b
    Either(i32, i32),
    /// p < n
    Below(i32),
    /// p ≤ n
    AtMost(i32),
    /// every other p
    Else,
}
/// The `PK` colour (`p = maxP`): deep smoked red.
pub const PEAK_COLOUR: &str = "#dc2626";
/// The rules after `PK`. Mirror of segBase.
pub const SEGMENT_RULES: [(Rule, &str); 8] = [
    (Rule::AtLeast(40), "#ef4444"),  // DISTORTION RANGE (+15 … +22)
    (Rule::Is(25), "#ef4444"),       // 0 VU (Volume Unit): red
    (Rule::Either(24, 26), "#facc15"), // −1 and +1: yellow
    (Rule::Below(0), "#10b981"),     // INFINITE SILENCE (−100 … −45)
    (Rule::AtMost(18), "#22c55e"),   // broadcast green (−45 … −7)
    (Rule::AtMost(23), "#f59e0b"),   // amber caution (−6 … −2)
    (Rule::AtMost(33), "#f97316"),   // warning orange (+2 … +8)
    (Rule::Else, "#ef4444"),         // peak red (+9 … +14)
];
/// The MXL (Media eXchange Layer) colours: the greens blue, the yellow purple. Mirror of MXL (colors.ts).
pub const MXL: [(&str, &str); 3] = [("#22c55e", "#3b82f6"), ("#10b981", "#38bdf8"), ("#facc15", "#a855f7")];

/// One scale of fixtures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    Std,
    Ext,
    Wide,
}

impl Scale {
    /// The names on the face and in the API (Application Programming Interface).
    pub const NAMES: [&'static str; 3] = ["STD", "EXT", "WIDE"];
    /// Reads a name.
    pub fn parse(text: &str) -> Option<Scale> {
        match text.to_ascii_uppercase().as_str() {
            "STD" => Some(Scale::Std),
            "EXT" => Some(Scale::Ext),
            "WIDE" => Some(Scale::Wide),
            _ => None,
        }
    }
    /// Gives the name.
    pub fn name(self) -> &'static str {
        match self {
            Scale::Std => "STD",
            Scale::Ext => "EXT",
            Scale::Wide => "WIDE",
        }
    }
    /// True for the extended range (the wide bars use the standard range).
    pub fn extended(self) -> bool {
        self == Scale::Ext
    }
    /// The first segment position.
    pub fn minimum_position(self) -> i32 {
        if self.extended() { -8 } else { 0 }
    }
    /// The last segment position (`PK`).
    pub fn maximum_position(self) -> i32 {
        if self.extended() { 48 } else { 40 }
    }
    /// The labels of the range.
    pub fn labels(self) -> &'static [&'static str] {
        if self.extended() { &SCALE_EXTENDED } else { &SCALE_STANDARD }
    }
    /// The thresholds of the range.
    pub fn thresholds(self) -> &'static [f64] {
        if self.extended() { &THRESHOLDS_EXTENDED } else { &THRESHOLDS_STANDARD }
    }
    /// The positions that are fixtures, the bottom first (`PK` last). Why: the patch and the render walk them.
    pub fn fixtures(self) -> Vec<i32> {
        let labels = self.labels();
        (self.minimum_position()..=self.maximum_position())
            .filter(|position| self != Scale::Wide || WIDE_SEGMENTS.contains(&labels[(position - self.minimum_position()) as usize]))
            .collect()
    }
    /// The highest segment index that `decibels` reaches, or −1. Mirror of dbToSegmentIndex.
    pub fn segment_index(self, decibels: f64) -> i32 {
        if !decibels.is_finite() || decibels < if self.extended() { -110.0 } else { -55.0 } {
            return -1;
        }
        let mut index = -1;
        for (step, threshold) in self.thresholds().iter().enumerate() {
            if decibels >= *threshold {
                index = step as i32;
            } else {
                break;
            }
        }
        index
    }
}

/// Gives the lit colour of segment `p` before the theme (segBase).
pub fn segment_base(position: i32, maximum_position: i32) -> &'static str {
    if position == maximum_position {
        return PEAK_COLOUR;
    }
    for (rule, colour) in SEGMENT_RULES {
        let hit = match rule {
            Rule::AtLeast(number) => position >= number,
            Rule::Is(number) => position == number,
            Rule::Either(first, second) => position == first || position == second,
            Rule::Below(number) => position < number,
            Rule::AtMost(number) => position <= number,
            Rule::Else => true,
        };
        if hit {
            return colour;
        }
    }
    PEAK_COLOUR
}

/// Gives the lit colour of segment `p` as `RGB`, in the classic or the MXL colours.
pub fn segment_colour_bytes(position: i32, maximum_position: i32, mxl: bool) -> [u8; 3] {
    let mut colour = segment_base(position, maximum_position);
    if mxl {
        if let Some((_, replacement)) = MXL.iter().find(|(classic, _)| *classic == colour) {
            colour = replacement;
        }
    }
    hexadecimal_colour(colour)
}

/// Reads "#rrggbb".
pub fn hexadecimal_colour(text: &str) -> [u8; 3] {
    let number = u32::from_str_radix(text.trim_start_matches('#'), 16).unwrap_or(0);
    [(number >> 16) as u8, (number >> 8) as u8, number as u8]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colours of some segments, as the face shows them.
    #[test]
    fn colours_of_known_segments() {
        assert_eq!(segment_colour_bytes(25, 40, false), hexadecimal_colour("#ef4444"), "0 VU red");
        assert_eq!(segment_colour_bytes(24, 40, false), hexadecimal_colour("#facc15"));
        assert_eq!(segment_colour_bytes(10, 40, false), hexadecimal_colour("#22c55e"));
        assert_eq!(segment_colour_bytes(10, 40, true), hexadecimal_colour("#3b82f6"), "MXL blue");
        assert_eq!(segment_colour_bytes(40, 40, false), hexadecimal_colour("#dc2626"), "PK");
        assert_eq!(segment_colour_bytes(-3, 48, false), hexadecimal_colour("#10b981"));
        assert_eq!(segment_colour_bytes(30, 40, false), hexadecimal_colour("#f97316"));
        assert_eq!(segment_colour_bytes(36, 40, false), hexadecimal_colour("#ef4444"));
    }

    /// The fixture counts: 41, 57, 16; the index law matches the face's.
    #[test]
    fn fixture_counts_and_index() {
        assert_eq!(Scale::Std.fixtures().len(), 41);
        assert_eq!(Scale::Ext.fixtures().len(), 57);
        assert_eq!(Scale::Wide.fixtures().len(), 16);
        assert_eq!(Scale::Wide.fixtures().last(), Some(&40));
        assert_eq!(Scale::Std.segment_index(0.0), 25);
        assert_eq!(Scale::Std.segment_index(-60.0), -1);
        assert_eq!(Scale::Std.segment_index(-45.0), 0);
        assert_eq!(Scale::Std.segment_index(99.0), 39);
    }

    // ---- the mirror test: reads the face's TypeScript ----

    /// The folder of the face's POD-22 tables, beside this Tap checkout: the XTM (Ward-Beck XTM console) of the WBSps.ca workspace, else the one
    /// that CI (continuous integration) checks out as XTM.WBSps.ca.
    fn face_folder() -> Option<std::path::PathBuf> {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        ["SUB MODULE - ONLINE - CONSOLE SITE", "XTM.WBSps.ca"]
            .iter()
            .map(|console| base.join("../../..").join(console).join("SUB MODULE - POD22.WBSps.ca/web"))
            .find(|folder| folder.join("pod22/scale.ts").is_file())
    }

    /// Gives the text of `export const NAME … = [ … ];` (or `new Set([ … ])`) in `src`.
    fn array_text<'a>(source: &'a str, name: &str) -> &'a str {
        let at = source.find(&format!("const {name}")).unwrap_or_else(|| panic!("{name} not in the face"));
        let rest = &source[at..];
        let eq = rest.find('=').unwrap();
        let open = eq + rest[eq..].find('[').unwrap();
        let close = open + rest[open..].find(']').unwrap();
        &rest[open + 1..close]
    }
    fn strings(text: &str) -> Vec<String> {
        text.split('\'').skip(1).step_by(2).map(String::from).collect()
    }
    fn numbers(text: &str) -> Vec<f64> {
        text.split(',').filter_map(|entry| entry.trim().parse::<f64>().ok()).collect()
    }
    /// Gives the body of `function NAME(` … up to the next line that is only `}`.
    fn function_body<'a>(source: &'a str, name: &str) -> &'a str {
        let at = source.find(&format!("function {name}(")).unwrap();
        let rest = &source[at..];
        &rest[..rest.find("\n}").unwrap()]
    }

    /// The Rust tables are the face's tables: the labels, the thresholds, the wide segments, the colour rules (their
    /// numbers and their colours in order) and the MXL colours. Why: one definition that the face and the Tap agree on.
    #[test]
    fn mirrors_the_face() {
        let Some(folder) = face_folder() else {
            // CI (continuous integration) sets it: there a skip would let the face drift unnoticed
            assert!(std::env::var_os("REQUIRE_FACE_TABLES").is_none(), "the face's POD-22 tables are not beside this checkout");
            eprintln!("POD22.WBSps.ca not beside this checkout: the mirror test is skipped");
            return;
        };
        let scale = std::fs::read_to_string(folder.join("pod22/scale.ts")).unwrap();
        assert_eq!(strings(array_text(&scale, "SCALE_STANDARD")), SCALE_STANDARD);
        assert_eq!(strings(array_text(&scale, "SCALE_EXTENDED")), SCALE_EXTENDED);
        assert_eq!(numbers(array_text(&scale, "THRESHOLDS_STANDARD")), THRESHOLDS_STANDARD);
        assert_eq!(numbers(array_text(&scale, "THRESHOLDS_EXTENDED")), THRESHOLDS_EXTENDED);
        assert!(scale.contains("return extended ? -8 : 0;") && scale.contains("return extended ? 48 : 40;"), "minPos / maxPos");
        assert!(scale.contains("decibels < (extended ? -110 : -55)"), "dbToSegmentIndex floor");

        let micro = std::fs::read_to_string(folder.join("pod22-micro.ts")).unwrap();
        assert_eq!(strings(array_text(&micro, "WIDE_SEGMENTS")), WIDE_SEGMENTS);

        let colors = std::fs::read_to_string(folder.join("pod22/colors.ts")).unwrap();
        let body = function_body(&colors, "segmentBase");
        let code: String = body.lines().map(|line| line.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
        let hexes: Vec<&str> = code.split('\'').skip(1).step_by(2).collect();
        let mut want = vec![PEAK_COLOUR];
        want.extend(SEGMENT_RULES.iter().map(|(_, rule_colour)| *rule_colour));
        assert_eq!(hexes, want, "segBase colours");
        let unquoted: String = code.split('\'').step_by(2).collect::<Vec<_>>().join(" ");
        let numbers_found: Vec<i32> = unquoted
            .split(|character: char| !character.is_ascii_digit() && character != '-')
            .filter_map(|text| text.parse::<i32>().ok())
            .collect();
        let mut wanted_numbers = Vec::new();
        for (rule, _) in &SEGMENT_RULES {
            match *rule {
                Rule::AtLeast(number) | Rule::Is(number) | Rule::Below(number) | Rule::AtMost(number) => wanted_numbers.push(number),
                Rule::Either(a, b) => wanted_numbers.extend([a, b]),
                Rule::Else => {}
            }
        }
        assert_eq!(numbers_found, wanted_numbers, "segBase thresholds");
        let mxl = &colors[colors.find("const MXL").unwrap()..];
        let mxl = &mxl[..mxl.find("};").unwrap()];
        let pairs: Vec<&str> = mxl.split('\'').skip(1).step_by(2).collect();
        let wanted_mxl: Vec<&str> = MXL.iter().flat_map(|(classic, replacement)| [*classic, *replacement]).collect();
        assert_eq!(pairs, wanted_mxl, "MXL colours");
    }
}
