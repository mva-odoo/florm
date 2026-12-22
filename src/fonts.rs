//! Fonts installed on the system: listing (for the preferences) and loading the chosen editor /
//! interface fonts into egui (in front of the built-in ones, which stay as fallbacks).

use eframe::egui::{FontData, FontDefinitions, FontFamily};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FontInfo {
    pub family: String,
    pub path: PathBuf,
    /// Face index in a collection (.ttc).
    pub index: u32,
    pub mono: bool,
}

/// Large files (CJK fonts…) are skipped: slow to read and never wanted for code.
const MAX_FONT_FILE: u64 = 25_000_000;

fn font_dirs() -> Vec<PathBuf> {
    let home = crate::config::home();
    if cfg!(windows) {
        let mut v = vec![PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into())).join("Fonts")];
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            v.push(PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
        }
        v
    } else if cfg!(target_os = "macos") {
        vec!["/System/Library/Fonts".into(), "/Library/Fonts".into(), home.join("Library/Fonts")]
    } else {
        vec!["/usr/share/fonts".into(), "/usr/local/share/fonts".into(), home.join(".local/share/fonts"), home.join(".fonts")]
    }
}

fn font_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                font_files(&p, depth - 1, out);
            }
        } else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_lowercase().as_str(), "ttf" | "otf" | "ttc")) {
            out.push(p);
        }
    }
}

/// Faces of a font file: (family, index, monospace, regular).
fn faces(data: &[u8]) -> Vec<(String, u32, bool, bool)> {
    let n = ttf_parser::fonts_in_collection(data).unwrap_or(1);
    (0..n)
        .filter_map(|i| {
            let face = ttf_parser::Face::parse(data, i).ok()?;
            let names = face.names();
            let name = |id: u16| names.into_iter().filter(|n| n.name_id == id && n.is_unicode()).find_map(|n| n.to_string());
            let family = name(ttf_parser::name_id::TYPOGRAPHIC_FAMILY).or_else(|| name(ttf_parser::name_id::FAMILY))?;
            // many fonts set neither flag (JetBrains Mono Nerd Font, iA Writer): the bold file was
            // taken for the family, and a monospaced font was not offered for the code
            let advance = |c: char| face.glyph_index(c).and_then(|g| face.glyph_hor_advance(g));
            let mono = face.is_monospaced() || (advance('i').is_some() && advance('i') == advance('M') && advance('i') == advance('.'));
            // `is_regular` only says « not italic »: true for the bold file too
            let regular = !face.is_italic() && !face.is_oblique() && face.weight().to_number() == 400;
            Some((family, i, mono, regular))
        })
        .collect()
}

/// One entry per family (its regular face when there is one), sorted by name.
pub fn scan() -> Vec<FontInfo> {
    let mut files = Vec::new();
    for d in font_dirs() {
        font_files(&d, 4, &mut files);
    }
    let mut by_family: BTreeMap<String, (FontInfo, bool)> = BTreeMap::new();
    for p in files {
        if std::fs::metadata(&p).map_or(true, |m| m.len() > MAX_FONT_FILE) {
            continue;
        }
        let Ok(data) = std::fs::read(&p) else { continue };
        for (family, index, mono, regular) in faces(&data) {
            let info = FontInfo { family: family.clone(), path: p.clone(), index, mono };
            match by_family.get(&family) {
                Some((_, true)) => {}
                Some(_) if !regular => {}
                _ => {
                    by_family.insert(family, (info, regular));
                }
            }
        }
    }
    by_family.into_values().map(|(f, _)| f).collect()
}

fn cache_path() -> PathBuf {
    crate::config::config_dir().join("fonts.toml")
}

#[derive(Serialize, Deserialize, Default)]
struct Cache {
    /// Below `CACHE_VERSION`, `fonts` was found by an older Florm (the bold file of a family was
    /// taken for it): found again.
    #[serde(default)]
    version: u32,
    #[serde(default)]
    fonts: Vec<FontInfo>,
    /// The Nerd Font found at the last start (finding it walks all the font folders).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nerd: Option<PathBuf>,
    /// The fonts of symbols found at the last start (emoji like 🟠 ✅ missing from the built-in ones).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    symbols: Vec<PathBuf>,
}

const CACHE_VERSION: u32 = 3;

fn read_cache() -> Cache {
    let mut c: Cache = std::fs::read_to_string(cache_path()).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default();
    if c.version < CACHE_VERSION {
        // version 3: more fonts of symbols (`SYMBOL_FILES`), looked for again
        c.fonts.clear();
        c.symbols.clear();
        c.version = CACHE_VERSION;
    }
    c
}

fn write_cache(cache: &Cache) {
    if let Ok(text) = toml::to_string(cache) {
        let _ = std::fs::create_dir_all(crate::config::config_dir());
        let _ = std::fs::write(cache_path(), text);
    }
}

/// Usual file of a few common fonts (avoids scanning the whole system at the first start).
fn known_file(family: &str) -> Option<PathBuf> {
    let file = match family {
        "Consolas" => "consola.ttf",
        "Cascadia Mono" => "CascadiaMono.ttf",
        "Cascadia Code" => "CascadiaCode.ttf",
        "Segoe UI" => "segoeui.ttf",
        _ => return None,
    };
    font_dirs().into_iter().map(|d| d.join(file)).find(|p| p.is_file())
}

/// The font of a family: from the cache of the last choices, else by scanning the system.
pub fn find(family: &str) -> Option<FontInfo> {
    if let Some(p) = known_file(family) {
        return Some(FontInfo { family: family.to_string(), path: p, index: 0, mono: family != "Segoe UI" });
    }
    let mut cache = read_cache();
    if let Some(f) = cache.fonts.iter().find(|f| f.family == family && f.path.is_file()) {
        return Some(f.clone());
    }
    let f = scan().into_iter().find(|f| f.family.eq_ignore_ascii_case(family))?;
    cache.fonts.retain(|c| c.family != f.family);
    cache.fonts.push(f.clone());
    write_cache(&cache);
    Some(f)
}

/// Fonts used when the settings name none: none of the system's, the built-in ones (IBM Plex,
/// as in Zed) everywhere.
pub fn default_editor_font() -> &'static [&'static str] {
    &[]
}

pub fn default_ui_font() -> &'static [&'static str] {
    &[]
}

/// A Nerd Font installed on the system, for the icons of shell prompts (starship, powerline
/// arrows, logos…) that are in the private use area of Unicode: added after the other fonts,
/// only the glyphs they lack come from it. Found by file name (no font is read): the symbols
/// only font first, then a monospaced one. Kept in the cache while the file is there; none found:
/// looked for again at the next start (one may have been installed).
fn nerd_font_file() -> Option<PathBuf> {
    let mut cache = read_cache();
    if let Some(p) = cache.nerd.as_ref().filter(|p| p.is_file()) {
        return Some(p.clone());
    }
    let found = scan_nerd_font();
    if found.is_some() || cache.nerd.is_some() {
        cache.nerd = found.clone();
        write_cache(&cache);
    }
    found
}

/// Fonts of symbols of the system, in this order: they draw (in one color) the emoji and symbols
/// the built-in fonts lack (🟠 🟡 ✅ ❌ 🧩…, often in Claude's answers; ⧉ of Claude Code's links,
/// from Noto Sans Math). Found by file name; kept in the cache while their files are there.
const SYMBOL_FILES: [&str; 9] = [
    "NotoSansSymbols2-Regular.ttf",
    "NotoSansSymbols-Regular.ttf",
    "NotoSansMath-Regular.ttf",
    "DejaVuSansMono.ttf",
    "seguisym.ttf",
    "seguiemj.ttf",
    "Apple Symbols.ttf",
    "Symbola.ttf",
    "DejaVuSans.ttf",
];

fn symbol_font_files() -> Vec<PathBuf> {
    let mut cache = read_cache();
    if !cache.symbols.is_empty() && cache.symbols.iter().all(|p| p.is_file()) {
        return cache.symbols.clone();
    }
    let files = system_font_files();
    let found: Vec<PathBuf> = SYMBOL_FILES
        .iter()
        .filter_map(|name| files.iter().find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))).cloned())
        .collect();
    if found != cache.symbols {
        cache.symbols = found.clone();
        write_cache(&cache);
    }
    found
}

/// The font files of the system, listed once per run: the Nerd Font and the symbol fonts are
/// looked for in the same list (fonts are set again when the scale of the screen changes).
fn system_font_files() -> &'static [PathBuf] {
    static FILES: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    FILES.get_or_init(|| {
        let mut files = Vec::new();
        for d in font_dirs() {
            font_files(&d, 4, &mut files);
        }
        files
    })
}

fn scan_nerd_font() -> Option<PathBuf> {
    let files = system_font_files();
    let rank = |p: &PathBuf| {
        let n = p.file_name()?.to_string_lossy().to_lowercase();
        if !n.contains("nerdfont") || !n.contains("-regular.") || n.contains("propo") {
            return None;
        }
        Some(if n.starts_with("symbolsnerdfontmono") {
            0
        } else if n.starts_with("symbolsnerdfont") {
            1
        } else if n.contains("nerdfontmono-") {
            2
        } else {
            3
        })
    };
    files.iter().filter_map(|p| Some((rank(p)?, p))).min().map(|(_, p)| p.clone())
}

/// The font of file `path` (face `index`), read once per run: the fonts are set again when the
/// density of the screen changes (a window moved to another screen, a resolution changed on a
/// Mac), and reading again several MB of fonts (Apple Symbols, a Nerd Font) each time froze the
/// window. None: the file cannot be read.
fn loaded(path: &Path, index: u32) -> Option<std::sync::Arc<FontData>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    static LOADED: OnceLock<Mutex<HashMap<(PathBuf, u32), Arc<FontData>>>> = OnceLock::new();
    let map = LOADED.get_or_init(Default::default);
    let key = (path.to_path_buf(), index);
    if let Some(d) = map.lock().ok()?.get(&key) {
        return Some(d.clone());
    }
    let mut data = FontData::from_owned(std::fs::read(path).ok()?);
    data.index = index;
    let data = Arc::new(data);
    map.lock().ok()?.insert(key, data.clone());
    Some(data)
}

/// egui fonts with the chosen editor (monospace) and interface fonts first.
pub fn definitions(editor: &str, ui: &str) -> FontDefinitions {
    let mut defs = crate::app::font_definitions();
    let load = |names: Vec<&str>| names.into_iter().filter(|n| !n.trim().is_empty()).find_map(|n| {
        let f = find(n.trim())?;
        loaded(&f.path, f.index)
    });
    let editor_names: Vec<&str> = if editor.trim().is_empty() { default_editor_font().to_vec() } else { vec![editor] };
    if let Some(d) = load(editor_names.clone()) {
        defs.font_data.insert("user_mono".into(), d);
        defs.families.entry(FontFamily::Monospace).or_default().insert(0, "user_mono".into());
    }
    let ui_names: Vec<&str> = if !ui.trim().is_empty() { vec![ui] } else { default_ui_font().to_vec() };
    if let Some(d) = load(ui_names) {
        defs.font_data.insert("user_ui".into(), d);
        defs.families.entry(FontFamily::Proportional).or_default().insert(0, "user_ui".into());
        // no semibold of the chosen font: its titles as its text, not in another font
        defs.families.entry(crate::icons::semibold(13.0).family).or_default().insert(0, "user_ui".into());
    }
    if let Some(d) = nerd_font_file().and_then(|p| loaded(&p, 0)) {
        defs.font_data.insert("nerd_symbols".into(), d);
        for family in [FontFamily::Monospace, FontFamily::Proportional] {
            defs.families.entry(family).or_default().push("nerd_symbols".into());
        }
    }
    // last: only the glyphs no other font has come from them
    for (k, path) in symbol_font_files().into_iter().enumerate() {
        let Some(d) = loaded(&path, 0) else { continue };
        let name = format!("system_symbols_{k}");
        defs.font_data.insert(name.clone(), d);
        for family in [FontFamily::Monospace, FontFamily::Proportional] {
            defs.families.entry(family).or_default().push(name.clone());
        }
    }
    defs
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font file is read once: set again (another screen density), its data is shared.
    #[test]
    fn a_font_file_is_read_once() {
        let f = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/IBMPlexMono-Regular.ttf");
        let (a, b) = (loaded(&f, 0).unwrap(), loaded(&f, 0).unwrap());
        assert!(std::sync::Arc::ptr_eq(&a, &b));
        assert!(loaded(std::path::Path::new("/nonexistent.ttf"), 0).is_none());
    }

    #[test]
    fn finds_a_nerd_font_by_its_file_name() {
        // only checks the choice when the system has one
        if let Some(p) = scan_nerd_font() {
            let n = p.file_name().unwrap().to_string_lossy().to_lowercase();
            assert!(n.contains("nerdfont") && n.contains("-regular.") && !n.contains("propo"), "{n}");
        }
    }

    #[test]
    fn reads_font_names() {
        // the fonts shipped with egui: Hack is monospaced, Ubuntu is not
        let dir = std::env::var("CARGO_HOME").map(PathBuf::from).unwrap_or_else(|_| crate::config::home().join(".cargo"));
        let mut files = Vec::new();
        font_files(&dir.join("registry/src"), 3, &mut files);
        let hack = files.iter().find(|p| p.ends_with("Hack-Regular.ttf") && p.to_string_lossy().contains("epaint_default_fonts"));
        let Some(hack) = hack else { return };
        let f = faces(&std::fs::read(hack).unwrap());
        assert_eq!(f[0].0, "Hack");
        assert!(f[0].2 && f[0].3);
        let ubuntu = hack.with_file_name("Ubuntu-Light.ttf");
        let f = faces(&std::fs::read(ubuntu).unwrap());
        assert!(f[0].0.starts_with("Ubuntu") && !f[0].2);
    }
}

#[cfg(test)]
mod bench {
    /// `FLORM_BENCH_FONTS=1 cargo test --release bench_fonts -- --nocapture`
    #[test]
    fn bench_fonts() {
        if std::env::var("FLORM_BENCH_FONTS").is_err() {
            return;
        }
        let t = std::time::Instant::now();
        let v = super::scan();
        eprintln!("{} familles ({} à chasse fixe) en {:?}", v.len(), v.iter().filter(|f| f.mono).count(), t.elapsed());
        eprintln!("{:?}", v.iter().map(|f| f.family.as_str()).take(12).collect::<Vec<_>>());
    }
}

#[cfg(test)]
mod windows_fonts {
    /// `FLORM_WIN_FONTS=/mnt/c/Windows/Fonts cargo test --release windows_fonts -- --nocapture`
    #[test]
    fn windows_default_fonts() {
        let Ok(dir) = std::env::var("FLORM_WIN_FONTS") else { return };
        for (file, family, mono) in [("consola.ttf", "Consolas", true), ("segoeui.ttf", "Segoe UI", false)] {
            let data = std::fs::read(std::path::Path::new(&dir).join(file)).unwrap();
            let f = super::faces(&data);
            eprintln!("{file}: {:?}", f);
            assert_eq!((f[0].0.as_str(), f[0].2), (family, mono));
        }
    }
}
