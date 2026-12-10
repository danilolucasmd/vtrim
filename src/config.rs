use std::path::PathBuf;
use std::sync::OnceLock;

use eframe::egui::{Color32, Key, Modifiers};
use serde::Deserialize;

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub playback: Playback,
    pub timeline: Timeline,
    pub save: Save,
    keys: Keys,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Playback {
    pub slide_seconds: f64,
    pub skip_cut_parts: bool,
    pub hwdec: String,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Timeline {
    pub height: f32,
    pub padding: f32,
    pub corner_radius: u8,
    pub zoom_step: f64,
    #[serde(deserialize_with = "color")]
    pub accent: Color32,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum SaveChoice {
    Override,
    SaveAs,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Save {
    pub default: SaveChoice,
    pub h264_crf: u8,
    pub hevc_crf: u8,
    pub preset: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

macro_rules! keymap {
    ($name:ident, $action:ident { $($field:ident => $variant:ident = [$($key:literal),*] $desc:literal),* $(,)? }) => {
        #[derive(Clone, Copy, PartialEq, Debug)]
        pub enum $action { $($variant),* }

        impl $action {
            pub const ALL: &[$action] = &[$($action::$variant),*];

            pub fn describe(self) -> &'static str {
                match self { $($action::$variant => $desc),* }
            }
        }

        #[derive(Deserialize)]
        #[serde(default, deny_unknown_fields)]
        struct $name { $($field: OneOrMany),* }

        impl Default for $name {
            fn default() -> Self {
                $name { $($field: OneOrMany::Many(vec![$($key.to_string()),*])),* }
            }
        }

        impl $name {
            fn compile(&self, errors: &mut Vec<String>) -> Vec<(KeySpec, $action)> {
                let mut out = Vec::new();
                $(compile_into(&self.$field, $action::$variant, stringify!($field), errors, &mut out);)*
                out
            }
        }
    };
}

keymap!(NormalKeys, Normal {
    play_pause => PlayPause = ["space"] "Play / pause",
    slide_left => SlideLeft = ["h"] "Slide back (hold)",
    slide_right => SlideRight = ["l"] "Slide forward (hold)",
    visual => Visual = ["v"] "Start a new selection",
    insert => Insert = ["i"] "Edit the selection under the playhead",
    split => Split = ["c"] "Split the selection",
    next_selection => NextSelection = ["w"] "Next selection",
    prev_selection => PrevSelection = ["b"] "Previous selection",
    video_start => VideoStart = ["^"] "Start of the video",
    video_end => VideoEnd = ["$"] "End of the video",
    delete => Delete = ["x"] "Delete the selection",
    undo => Undo = ["u"] "Undo",
    redo => Redo = ["ctrl+r"] "Redo",
    zoom_in => ZoomIn = ["+"] "Zoom in",
    zoom_out => ZoomOut = ["-"] "Zoom out",
    save => Save = ["s"] "Save",
    copy => Copy = ["y"] "Copy the file to the clipboard",
    help => Help = ["?"] "Show these keys",
});

keymap!(VisualKeys, Visual {
    play_pause => PlayPause = ["space"] "Play / pause (cut parts included)",
    keep => Keep = ["enter"] "Keep the selection",
    cancel => Cancel = ["v", "esc"] "Cancel",
});

keymap!(InsertKeys, Insert {
    start_edge => StartEdge = ["^"] "Edit the start edge",
    end_edge => EndEdge = ["$"] "Edit the end edge",
    exit => Exit = ["esc"] "Back to normal mode",
});

keymap!(PromptKeys, Prompt {
    up => Up = ["k"] "Move up the list",
    down => Down = ["j"] "Move down the list",
    confirm => Confirm = ["enter"] "Confirm",
    cancel => Cancel = ["esc"] "Cancel",
});

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Keys {
    normal: NormalKeys,
    visual: VisualKeys,
    insert: InsertKeys,
    prompt: PromptKeys,
}

/// A printable key (`x`, `$`, `+`) matched against typed text, or a named or modified key
/// (`space`, `esc`, `ctrl+r`) matched against key presses.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum KeySpec {
    Char(char),
    Named { key: Key, ctrl: bool, alt: bool, shift: bool },
}

impl KeySpec {
    pub fn parse(s: &str) -> Result<KeySpec, String> {
        if s.chars().count() == 1 {
            return Ok(KeySpec::Char(s.chars().next().unwrap()));
        }
        let (mods, name) = match s.rsplit_once('+') {
            Some((mods, "")) => (mods.strip_suffix('+').unwrap_or(mods), "+"),
            Some((mods, name)) => (mods, name),
            None => ("", s),
        };
        let (mut ctrl, mut alt, mut shift) = (false, false, false);
        for m in mods.split('+').filter(|m| !m.is_empty()) {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" => alt = true,
                "shift" => shift = true,
                other => return Err(format!("unknown modifier `{other}` in `{s}`")),
            }
        }
        let key = named_key(name).ok_or_else(|| format!("unknown key `{name}` in `{s}`"))?;
        if !ctrl && !alt && !shift && name.chars().count() == 1 {
            return Ok(KeySpec::Char(name.chars().next().unwrap()));
        }
        Ok(KeySpec::Named { key, ctrl, alt, shift })
    }

    /// The physical key to watch for held-key actions such as sliding.
    pub fn held_key(&self) -> Option<Key> {
        match self {
            KeySpec::Char(c) => named_key(&c.to_string()),
            KeySpec::Named { key, .. } => Some(*key),
        }
    }

    pub fn label(&self) -> String {
        match *self {
            KeySpec::Char(c) => c.to_string(),
            KeySpec::Named { key, ctrl, alt, shift } => {
                let name = match key {
                    Key::Escape => "esc".to_string(),
                    other => other.name().to_lowercase(),
                };
                let mods = [(ctrl, "ctrl+"), (alt, "alt+"), (shift, "shift+")];
                mods.iter().filter(|m| m.0).map(|m| m.1).collect::<String>() + &name
            }
        }
    }

    pub fn matches_key(&self, pressed: Key, mods: Modifiers) -> bool {
        matches!(*self, KeySpec::Named { key, ctrl, alt, shift }
            if key == pressed && ctrl == (mods.ctrl || mods.command) && alt == mods.alt && shift == mods.shift)
    }
}

fn named_key(name: &str) -> Option<Key> {
    let mut chars = name.chars();
    let first = chars.next()?;
    let capitalized: String = first.to_uppercase().chain(chars).collect();
    Key::from_name(&capitalized).or_else(|| Key::from_name(name))
}

fn compile_into<A: Copy>(keys: &OneOrMany, action: A, field: &str, errors: &mut Vec<String>, out: &mut Vec<(KeySpec, A)>) {
    let list = match keys {
        OneOrMany::One(k) => std::slice::from_ref(k),
        OneOrMany::Many(ks) => ks.as_slice(),
    };
    for k in list {
        match KeySpec::parse(k) {
            Ok(spec) => out.push((spec, action)),
            Err(e) => errors.push(format!("{field}: {e}")),
        }
    }
}

fn color<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Color32, D::Error> {
    let s = String::deserialize(d)?;
    let hex = s.trim_start_matches('#');
    let channel = |i: usize| u8::from_str_radix(hex.get(i..i + 2).unwrap_or("zz"), 16);
    match (hex.len(), channel(0), channel(2), channel(4)) {
        (6, Ok(r), Ok(g), Ok(b)) => Ok(Color32::from_rgb(r, g, b)),
        _ => Err(serde::de::Error::custom(format!("`{s}` is not a #rrggbb color"))),
    }
}

impl Default for Playback {
    fn default() -> Self {
        Playback { slide_seconds: 3.0, skip_cut_parts: true, hwdec: "auto-safe".into() }
    }
}

impl Default for Timeline {
    fn default() -> Self {
        Timeline {
            height: 64.0,
            padding: 16.0,
            corner_radius: 10,
            zoom_step: 1.5,
            accent: Color32::from_rgb(0xfa, 0xc8, 0x28),
        }
    }
}

impl Default for Save {
    fn default() -> Self {
        Save { default: SaveChoice::Override, h264_crf: 16, hevc_crf: 18, preset: "medium".into() }
    }
}

pub struct Bindings {
    pub normal: Vec<(KeySpec, Normal)>,
    pub visual: Vec<(KeySpec, Visual)>,
    pub insert: Vec<(KeySpec, Insert)>,
    pub prompt: Vec<(KeySpec, Prompt)>,
    pub slide_left: Vec<Key>,
    pub slide_right: Vec<Key>,
}

struct Loaded {
    config: Config,
    bindings: Bindings,
}

static LOADED: OnceLock<Loaded> = OnceLock::new();

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("vtrim").join("config.toml"))
}

fn compile(config: Config, errors: &mut Vec<String>) -> Loaded {
    let normal = config.keys.normal.compile(errors);
    let held = |action: Normal| -> Vec<Key> {
        normal.iter().filter(|(_, a)| *a == action).filter_map(|(s, _)| s.held_key()).collect()
    };
    let (slide_left, slide_right) = (held(Normal::SlideLeft), held(Normal::SlideRight));
    let bindings = Bindings {
        visual: config.keys.visual.compile(errors),
        insert: config.keys.insert.compile(errors),
        prompt: config.keys.prompt.compile(errors),
        normal,
        slide_left,
        slide_right,
    };
    Loaded { config, bindings }
}

/// Reads the user's config. Call once at startup; problems are returned for display and
/// defaults fill in for whatever could not be read.
pub fn load() -> Vec<String> {
    let mut errors = Vec::new();
    let config = match path().map(|p| (std::fs::read_to_string(&p), p)) {
        Some((Ok(text), p)) => toml::from_str(&text).unwrap_or_else(|e: toml::de::Error| {
            errors.push(format!("{}: {}", p.display(), e.message()));
            Config::default()
        }),
        _ => Config::default(),
    };
    let loaded = compile(config, &mut errors);
    let _ = LOADED.set(loaded);
    errors
}

fn loaded() -> &'static Loaded {
    LOADED.get_or_init(|| compile(Config::default(), &mut Vec::new()))
}

pub fn get() -> &'static Config {
    &loaded().config
}

pub fn bindings() -> &'static Bindings {
    &loaded().bindings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_key_specs() {
        assert_eq!(KeySpec::parse("x"), Ok(KeySpec::Char('x')));
        assert_eq!(KeySpec::parse("+"), Ok(KeySpec::Char('+')));
        assert_eq!(KeySpec::parse("$"), Ok(KeySpec::Char('$')));
        assert_eq!(
            KeySpec::parse("ctrl+r"),
            Ok(KeySpec::Named { key: Key::R, ctrl: true, alt: false, shift: false })
        );
        assert_eq!(
            KeySpec::parse("space"),
            Ok(KeySpec::Named { key: Key::Space, ctrl: false, alt: false, shift: false })
        );
        assert_eq!(
            KeySpec::parse("ctrl++"),
            Ok(KeySpec::Named { key: Key::Plus, ctrl: true, alt: false, shift: false })
        );
        assert!(KeySpec::parse("hyper+x").is_err());
        assert!(KeySpec::parse("nope").is_err());
    }

    #[test]
    fn example_file_matches_the_defaults() {
        let example: Config = toml::from_str(include_str!("../config.example.toml")).unwrap();
        let d = Config::default();
        assert_eq!(example.playback, d.playback);
        assert_eq!(example.timeline, d.timeline);
        assert_eq!(example.save, d.save);
        let (mut e1, mut e2) = (Vec::new(), Vec::new());
        let (a, b) = (compile(example, &mut e1), compile(d, &mut e2));
        assert!(e1.is_empty() && e2.is_empty());
        assert_eq!(a.bindings.normal, b.bindings.normal);
        assert_eq!(a.bindings.visual, b.bindings.visual);
        assert_eq!(a.bindings.insert, b.bindings.insert);
        assert_eq!(a.bindings.prompt, b.bindings.prompt);
    }

    #[test]
    fn default_config_is_valid_and_partial_configs_fill_in() {
        let c = Config::default();
        assert_eq!(c.timeline.zoom_step, 1.5);
        let partial: Config = toml::from_str("[timeline]\nheight = 80\n[keys.normal]\nsplit = \"s\"").unwrap();
        assert_eq!(partial.timeline.height, 80.0);
        assert_eq!(partial.timeline.padding, c.timeline.padding);
        let mut errors = Vec::new();
        let normal = partial.keys.normal.compile(&mut errors);
        assert!(errors.is_empty());
        assert!(normal.contains(&(KeySpec::Char('s'), Normal::Split)));
        assert!(normal.contains(&(KeySpec::Char('v'), Normal::Visual)));
    }

    #[test]
    fn rejects_typos() {
        assert!(toml::from_str::<Config>("[timeline]\nhieght = 3").is_err());
        assert!(toml::from_str::<Config>("[timeline]\naccent = \"red\"").is_err());
    }
}
