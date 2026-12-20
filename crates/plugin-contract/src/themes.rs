//! Themes a plugin declares (ADR 0047).
//!
//! A theme is inert token data: colours for named roles by day and at
//! night, type families from the list the app bundles, corner radii,
//! density, motion and an ornament the host draws. It never holds CSS,
//! scripts, URLs or fonts. This module checks one theme against ADR 0047
//! §6: names and text within bounds, known values, every required role
//! in both modes and nothing else, every colour `#rrggbb`, and WCAG 2.1
//! contrast for each pair in [`CONTRAST_PAIRS`] in both modes.
//!
//! The web shell runs the same checks (`apps/web/src/themes/validate.ts`)
//! on what it reads from the contributions, against the same cases
//! (`fixtures/themes/cases.json`, at the repository root), so the two cannot drift. Both report
//! the first failure, in the same order: the theme's own fields, then
//! each mode's roles (unknown, missing, invalid colour), light then
//! dark, then contrast, light then dark.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// The theme the host builds in (ADR 0047 §10): Original, the default
/// wherever no other is chosen. Plugin themes are `<plugin>:<name>`.
pub const BUILT_IN_THEME: &str = "original";

/// Characters in a theme's name: `[a-z][a-z0-9_]{0,31}`.
pub const MAX_THEME_NAME: usize = 32;
/// Characters in a theme's label, which is never translated.
pub const MAX_THEME_LABEL: usize = 32;
/// Characters in a theme's description.
pub const MAX_THEME_DESCRIPTION: usize = 160;
/// The largest corner radius, in pixels.
pub const MAX_THEME_RADIUS: i64 = 32;

/// The roles every mode gives a colour (ADR 0047 §2).
pub const REQUIRED_ROLES: [&str; 20] = [
    "canvas",
    "surface",
    "surface_muted",
    "text",
    "text_muted",
    "line",
    "line_strong",
    "primary",
    "on_primary",
    "hero",
    "on_hero",
    "link",
    "positive",
    "positive_text",
    "caution",
    "caution_text",
    "danger",
    "danger_text",
    "rail",
    "on_rail",
];

/// Roles only an ornament uses; a mode may leave them out.
pub const OPTIONAL_ROLES: [&str; 2] = ["ornament_1", "ornament_2"];

/// The type families the app bundles (ADR 0047 §3).
pub const BUNDLED_FONTS: [&str; 9] = [
    "archivo",
    "dm_sans",
    "figtree",
    "fraunces",
    "manrope",
    "nunito",
    "plus_jakarta_sans",
    "rubik",
    "young_serif",
];

/// The ornaments the host draws (ADR 0047 §4).
pub const ORNAMENTS: [&str; 8] = [
    "none", "stripes", "tiles", "rings", "flag", "petals", "stitch", "elephant",
];

pub const DENSITIES: [&str; 3] = ["compact", "comfortable", "spacious"];
pub const MOTIONS: [&str; 4] = ["none", "minimal", "gentle", "expressive"];

/// Foreground, background and the least contrast between them (ADR 0047
/// §6), checked in this order in each mode. `canvas` on `danger` is the
/// label of the host's danger button.
pub const CONTRAST_PAIRS: [(&str, &str, f64); 18] = [
    ("text", "canvas", 4.5),
    ("text", "surface", 4.5),
    ("text", "surface_muted", 4.5),
    ("text_muted", "canvas", 4.5),
    ("text_muted", "surface", 4.5),
    ("link", "canvas", 4.5),
    ("link", "surface", 4.5),
    ("on_primary", "primary", 4.5),
    ("on_hero", "hero", 4.5),
    ("on_rail", "rail", 4.5),
    ("positive_text", "surface", 4.5),
    ("caution_text", "surface", 4.5),
    ("danger_text", "surface", 4.5),
    ("canvas", "danger", 4.5),
    ("line_strong", "canvas", 3.0),
    ("line_strong", "surface", 3.0),
    ("primary", "canvas", 3.0),
    ("primary", "surface", 3.0),
];

/// A theme as a plugin declares it.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeDecl {
    pub name: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub type_: ThemeTypeDecl,
    pub shape: ThemeShapeDecl,
    pub density: String,
    pub motion: String,
    pub ornament: String,
    pub light: BTreeMap<String, String>,
    pub dark: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeTypeDecl {
    pub display: String,
    pub text: String,
    pub display_weight: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_width: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeShapeDecl {
    pub control: Radius,
    pub card: Radius,
    pub hero: Radius,
}

/// A corner radius in pixels, or `full` (controls only).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Radius {
    Pixels(i64),
    Keyword(String),
}

/// Why a theme was refused, as a stable code (ADR 0047 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeIssueReason {
    InvalidName,
    InvalidText,
    OutOfRange,
    UnknownFont,
    UnknownOrnament,
    MissingRole,
    UnknownRole,
    InvalidColour,
    Contrast,
}

impl ThemeIssueReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidName => "invalid_name",
            Self::InvalidText => "invalid_text",
            Self::OutOfRange => "out_of_range",
            Self::UnknownFont => "unknown_font",
            Self::UnknownOrnament => "unknown_ornament",
            Self::MissingRole => "missing_role",
            Self::UnknownRole => "unknown_role",
            Self::InvalidColour => "invalid_colour",
            Self::Contrast => "contrast",
        }
    }
}

/// The first thing wrong with a theme: its reason, where (`label`,
/// `shape.card`, `dark.rail`, or `light.line_strong:canvas` for a
/// contrast pair) and, for contrast, the ratio found.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeIssue {
    pub reason: ThemeIssueReason,
    pub field: String,
    pub ratio: Option<f64>,
}

impl fmt::Display for ThemeIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.ratio {
            Some(ratio) => write!(
                f,
                "{} at {} ({ratio:.2}:1)",
                self.reason.as_str(),
                self.field
            ),
            None => write!(f, "{} at {}", self.reason.as_str(), self.field),
        }
    }
}

fn issue(reason: ThemeIssueReason, field: impl Into<String>) -> ThemeIssue {
    ThemeIssue {
        reason,
        field: field.into(),
        ratio: None,
    }
}

/// The longest theme id kept.
pub const MAX_THEME_ID: usize = 300;

/// A theme id: the built-in theme's name, or `<plugin>:<name>`. It says
/// nothing about whether the theme is offered now: a choice is kept when
/// its theme goes away.
pub fn valid_theme_id(id: &str) -> bool {
    if id == BUILT_IN_THEME {
        return true;
    }
    let Some((plugin, name)) = id.rsplit_once(':') else {
        return false;
    };
    id.len() <= MAX_THEME_ID
        && !plugin.is_empty()
        && plugin
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'))
        && valid_theme_name(name)
}

/// `[a-z][a-z0-9_]{0,31}`.
pub fn valid_theme_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_THEME_NAME
        && chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Control and format characters (bidirectional overrides among them) are
/// refused in a label or description, which are shown as text.
fn has_hidden_characters(text: &str) -> bool {
    text.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    })
}

fn check_text(field: &str, text: &str, min: usize, max: usize) -> Result<(), ThemeIssue> {
    let length = text.chars().count();
    if length < min || length > max || (min > 0 && text.trim().is_empty()) {
        return Err(issue(ThemeIssueReason::OutOfRange, field));
    }
    if has_hidden_characters(text) {
        return Err(issue(ThemeIssueReason::InvalidText, field));
    }
    Ok(())
}

fn check_radius(field: &str, radius: &Radius, allow_full: bool) -> Result<(), ThemeIssue> {
    let fits = match radius {
        Radius::Pixels(pixels) => (0..=MAX_THEME_RADIUS).contains(pixels),
        Radius::Keyword(keyword) => allow_full && keyword == "full",
    };
    if fits {
        Ok(())
    } else {
        Err(issue(ThemeIssueReason::OutOfRange, field))
    }
}

/// A colour as `#rrggbb`, as red, green and blue from 0 to 255.
pub fn parse_colour(value: &str) -> Option<[u8; 3]> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |at: usize| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

fn luminance([red, green, blue]: [u8; 3]) -> f64 {
    let linear = |channel: u8| {
        let value = f64::from(channel) / 255.0;
        if value <= 0.039_28 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
}

/// The WCAG 2.1 contrast ratio between two colours.
pub fn contrast_ratio(first: [u8; 3], second: [u8; 3]) -> f64 {
    let (a, b) = (luminance(first), luminance(second));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn check_roles(mode: &str, roles: &BTreeMap<String, String>) -> Result<(), ThemeIssue> {
    if let Some(unknown) = roles.keys().find(|role| {
        !REQUIRED_ROLES.contains(&role.as_str()) && !OPTIONAL_ROLES.contains(&role.as_str())
    }) {
        return Err(issue(
            ThemeIssueReason::UnknownRole,
            format!("{mode}.{unknown}"),
        ));
    }
    if let Some(missing) = REQUIRED_ROLES
        .iter()
        .find(|role| !roles.contains_key(**role))
    {
        return Err(issue(
            ThemeIssueReason::MissingRole,
            format!("{mode}.{missing}"),
        ));
    }
    for role in REQUIRED_ROLES.iter().chain(OPTIONAL_ROLES.iter()) {
        if let Some(value) = roles.get(*role) {
            if parse_colour(value).is_none() {
                return Err(issue(
                    ThemeIssueReason::InvalidColour,
                    format!("{mode}.{role}"),
                ));
            }
        }
    }
    Ok(())
}

fn check_contrast(mode: &str, roles: &BTreeMap<String, String>) -> Result<(), ThemeIssue> {
    for (foreground, background, minimum) in CONTRAST_PAIRS {
        let field = format!("{mode}.{foreground}:{background}");
        // Every role has been parsed already; a role that is not there is
        // reported as missing rather than passed over.
        let colour = |role: &str| roles.get(role).and_then(|value| parse_colour(value));
        let (Some(fore), Some(back)) = (colour(foreground), colour(background)) else {
            return Err(issue(ThemeIssueReason::MissingRole, field));
        };
        let ratio = contrast_ratio(fore, back);
        if ratio < minimum {
            return Err(ThemeIssue {
                reason: ThemeIssueReason::Contrast,
                field,
                ratio: Some(ratio),
            });
        }
    }
    Ok(())
}

/// Themes a plugin may declare (ADR 0047 §1).
pub const MAX_PLUGIN_THEMES: usize = 8;

/// Why a plugin's `[[themes]]` were refused: the theme (or `themes` for
/// the list as a whole) and the reason, as `ManifestError::InvalidTheme`
/// reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemesIssue {
    pub theme: String,
    pub reason: String,
}

/// Checks a plugin's themes when its manifest is read: at most
/// [`MAX_PLUGIN_THEMES`], each name once, and each theme valid.
pub fn validate_themes(themes: &[ThemeDecl]) -> Result<(), ThemesIssue> {
    if themes.len() > MAX_PLUGIN_THEMES {
        return Err(ThemesIssue {
            theme: "themes".into(),
            reason: format!("too_many (at most {MAX_PLUGIN_THEMES})"),
        });
    }
    for (index, theme) in themes.iter().enumerate() {
        validate_theme(theme).map_err(|issue| ThemesIssue {
            theme: theme.name.clone(),
            reason: issue.to_string(),
        })?;
        if themes[..index]
            .iter()
            .any(|earlier| earlier.name == theme.name)
        {
            return Err(ThemesIssue {
                theme: theme.name.clone(),
                reason: format!(
                    "{} at name (declared twice)",
                    ThemeIssueReason::InvalidName.as_str()
                ),
            });
        }
    }
    Ok(())
}

/// Checks one theme against ADR 0047 §6 and returns its first failure.
pub fn validate_theme(theme: &ThemeDecl) -> Result<(), ThemeIssue> {
    if !valid_theme_name(&theme.name) {
        return Err(issue(ThemeIssueReason::InvalidName, "name"));
    }
    check_text("label", &theme.label, 1, MAX_THEME_LABEL)?;
    if let Some(description) = &theme.description {
        check_text("description", description, 0, MAX_THEME_DESCRIPTION)?;
    }
    for (field, font) in [
        ("type.display", &theme.type_.display),
        ("type.text", &theme.type_.text),
    ] {
        if !BUNDLED_FONTS.contains(&font.as_str()) {
            return Err(issue(ThemeIssueReason::UnknownFont, field));
        }
    }
    if !(400..=900).contains(&theme.type_.display_weight) {
        return Err(issue(ThemeIssueReason::OutOfRange, "type.display_weight"));
    }
    if theme
        .type_
        .display_width
        .is_some_and(|width| !(75..=100).contains(&width))
    {
        return Err(issue(ThemeIssueReason::OutOfRange, "type.display_width"));
    }
    check_radius("shape.control", &theme.shape.control, true)?;
    check_radius("shape.card", &theme.shape.card, false)?;
    check_radius("shape.hero", &theme.shape.hero, false)?;
    if !DENSITIES.contains(&theme.density.as_str()) {
        return Err(issue(ThemeIssueReason::OutOfRange, "density"));
    }
    if !MOTIONS.contains(&theme.motion.as_str()) {
        return Err(issue(ThemeIssueReason::OutOfRange, "motion"));
    }
    if !ORNAMENTS.contains(&theme.ornament.as_str()) {
        return Err(issue(ThemeIssueReason::UnknownOrnament, "ornament"));
    }
    check_roles("light", &theme.light)?;
    check_roles("dark", &theme.dark)?;
    check_contrast("light", &theme.light)?;
    check_contrast("dark", &theme.dark)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const ORIGINAL: &str = include_str!("../../../fixtures/themes/original.json");
    const CASES: &str = include_str!("../../../fixtures/themes/cases.json");

    /// Original with one case's changes: `set` replaces or adds a value at
    /// a dotted path, `remove` deletes one.
    fn patched(case: &Value) -> Value {
        let mut theme: Value = serde_json::from_str(ORIGINAL).expect("original.json parses");
        if let Some(set) = case.get("set").and_then(Value::as_object) {
            for (path, value) in set {
                let (head, tail) = path
                    .split_once('.')
                    .map_or((path.as_str(), None), |(h, t)| (h, Some(t)));
                let target = &mut theme[head];
                match tail {
                    Some(key) => target[key] = value.clone(),
                    None => *target = value.clone(),
                }
            }
        }
        if let Some(remove) = case.get("remove").and_then(Value::as_array) {
            for path in remove.iter().filter_map(Value::as_str) {
                let (head, key) = path.split_once('.').expect("a removed path has two parts");
                theme[head].as_object_mut().expect("an object").remove(key);
            }
        }
        theme
    }

    #[test]
    fn every_shared_case_gives_its_expected_result() {
        let cases: Value = serde_json::from_str(CASES).expect("cases.json parses");
        let cases = cases["cases"].as_array().expect("a list of cases");
        assert!(cases.len() >= 40, "the shared table lost cases");
        let mut failures = Vec::new();
        for case in cases {
            let name = case["case"].as_str().unwrap_or("?");
            let theme: ThemeDecl =
                serde_json::from_value(patched(case)).expect("every case is a well-formed theme");
            let got = match validate_theme(&theme) {
                Ok(()) => "ok".to_owned(),
                Err(issue) => format!("{}:{}", issue.reason.as_str(), issue.field),
            };
            let want = match &case["expect"] {
                Value::String(ok) => ok.clone(),
                expect => format!(
                    "{}:{}",
                    expect["reason"].as_str().unwrap_or("?"),
                    expect["field"].as_str().unwrap_or("?")
                ),
            };
            if got != want {
                failures.push(format!("{name}: expected {want}, got {got}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn a_contrast_issue_carries_its_ratio() {
        let mut theme: ThemeDecl = serde_json::from_str(ORIGINAL).expect("original.json parses");
        theme.light.insert("line_strong".into(), "#bac1c7".into());
        let issue = validate_theme(&theme).expect_err("the audit's border fails");
        let ratio = issue.ratio.expect("a ratio");
        assert!((ratio - 1.82).abs() < 0.01, "{ratio}");
        assert_eq!(
            issue.to_string(),
            "contrast at light.line_strong:canvas (1.82:1)"
        );
    }

    #[test]
    fn a_theme_with_an_unknown_key_does_not_parse() {
        let mut theme: Value = serde_json::from_str(ORIGINAL).expect("original.json parses");
        theme["css"] = Value::String("body { display: none }".into());
        assert!(serde_json::from_value::<ThemeDecl>(theme).is_err());
    }
}
