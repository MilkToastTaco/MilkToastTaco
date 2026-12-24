//! Patch notes loader for the Rust launcher.
//!
//! Loads `docs/patch_notes/DD_MM_YYYY.md` files (never US date order) from
//! disk and parses them into a small structured form so the egui view can
//! render proper headings / sections / bullets instead of hardcoded text.
//!
//! Expected file layout (see `docs/patch_notes/patch_notes_instructions.md`):
//! ```text
//! # Patch Note #3 (25/09/2026)
//!
//! Welcome / intro paragraph.
//!
//! ## New Features:
//! - a cool feature
//!
//! ## Bug Fixes:
//! - a fix
//!
//! ## Misc:
//! - something else
//!
//! Outro / sign-off paragraph.
//! ```

use std::path::{Path, PathBuf};

/// One parsed patch-note file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchNote {
    /// Patch number from the `# Patch Note #N (...)` header (None if missing).
    pub number: Option<u32>,
    /// Full title line without the leading `#`, e.g. `Patch Note #3 (25/09/2026)`.
    pub title: String,
    /// Date to display under the title. Prefers the header `(DD/MM/YYYY)`,
    /// falls back to the filename reformatted as `DD/MM/YYYY`.
    pub date_display: String,
    /// Filename without extension (`DD_MM_YYYY`), useful for debugging.
    pub file_stem: String,
    /// Sort key derived from the filename: (year, month, day). (0,0,0) if bad.
    pub sort_key: (i32, u32, u32),
    /// Welcome paragraph(s) before the first `##` section.
    pub intro: String,
    /// Bullets under a `## ...feature...` heading.
    pub features: Vec<String>,
    /// Bullets under a `## ...bug...` / `## ...fix...` heading.
    pub fixes: Vec<String>,
    /// Bullets under a `## ...misc...` heading.
    pub misc: Vec<String>,
    /// Trailing paragraph(s) after the sections (sign-off).
    pub outro: String,
}

/// Which `##` section we are currently inside while parsing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Features,
    Fixes,
    Misc,
}

/// Resolve the patch-notes directory, trying the game root first and then a
/// few developer-layout fallbacks (running with `cwd == launcher/` etc.).
/// Always returns *a* path (the primary one) so callers can show it in errors.
pub fn resolve_dir(game_root: &Path) -> PathBuf {
    let primary = game_root.join("docs").join("patch_notes");
    if primary.is_dir() {
        return primary;
    }
    // Compile-time fallback: <root>/launcher -> <root>/docs/patch_notes.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(root) = manifest.parent() {
        let candidate = root.join("docs").join("patch_notes");
        if candidate.is_dir() {
            return candidate;
        }
    }
    // Last resort: relative to the current working directory.
    let cwd_candidate = PathBuf::from("docs").join("patch_notes");
    if cwd_candidate.is_dir() {
        return cwd_candidate;
    }
    primary
}

/// Load + parse every patch note in `dir`, newest first.
/// Returns `(notes, error)`: `error` is `None` on a clean load, `Some(msg)`
/// when the dir is missing/unreadable or individual files failed (the good
/// files are still returned in that case).
pub fn load_patch_notes(dir: &Path) -> (Vec<PatchNote>, Option<String>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            return (
                Vec::new(),
                Some(format!(
                    "Patch notes folder not found ({}): {}",
                    dir.display(),
                    e
                )),
            )
        }
    };

    let mut notes = Vec::new();
    let mut failures = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        // Only markdown files; skip the instructions doc + anything else.
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        if stem.eq_ignore_ascii_case("patch_notes_instructions") {
            continue;
        }
        // Enforce DD_MM_YYYY naming; skip anything else (with a count so the
        // UI can hint that files were ignored).
        if parse_date_from_filename(&stem).is_none() {
            failures += 1;
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => notes.push(parse_patch_note(&stem, &text)),
            Err(_) => failures += 1,
        }
    }

    // Newest first: filename date desc, then patch number desc, then name.
    notes.sort_by(|a, b| {
        b.sort_key
            .cmp(&a.sort_key)
            .then_with(|| b.number.cmp(&a.number))
            .then_with(|| b.file_stem.cmp(&a.file_stem))
    });

    let error = if notes.is_empty() {
        Some(format!(
            "No patch notes found in {}. Add DD_MM_YYYY.md files!",
            dir.display()
        ))
    } else if failures > 0 {
        Some(format!(
            "{} file(s) in {} were skipped (need DD_MM_YYYY.md names).",
            failures,
            dir.display()
        ))
    } else {
        None
    };
    (notes, error)
}

/// Parse `DD_MM_YYYY` (never US order) into (year, month, day) for sorting.
/// Returns None when the shape/values are wrong.
pub fn parse_date_from_filename(stem: &str) -> Option<(i32, u32, u32)> {
    let parts: Vec<&str> = stem.split('_').collect();
    if parts.len() != 3 {
        return None;
    }
    let day: u32 = parts[0].parse().ok()?;
    let month: u32 = parts[1].parse().ok()?;
    let year: i32 = parts[2].parse().ok()?;
    if !(1..=31).contains(&day) || !(1..=12).contains(&month) {
        return None;
    }
    if !(1900..=2100).contains(&year) {
        return None;
    }
    Some((year, month, day))
}

/// Parse one markdown file's text into a [`PatchNote`].
pub fn parse_patch_note(file_stem: &str, text: &str) -> PatchNote {
    let sort_key = parse_date_from_filename(file_stem).unwrap_or((0, 0, 0));
    let fallback_date = file_stem.replace('_', "/");

    // First non-empty `# ...` line is the title; everything else is body.
    let mut lines = text.lines();
    let mut title = format!("Patch Note ({})", fallback_date);
    let mut body_start: Vec<String> = Vec::new();
    let mut title_consumed = false;
    let mut raw_lines: Vec<&str> = Vec::new();
    for line in lines.by_ref() {
        let trimmed = line.trim();
        if !title_consumed && trimmed.starts_with('#') && !trimmed.starts_with("##") {
            // Single-`#` header line (the patch title).
            let stripped = trimmed.trim_start_matches('#').trim();
            if !stripped.is_empty() {
                title = stripped.to_string();
            }
            title_consumed = true;
            break;
        }
        if !trimmed.is_empty() {
            // Non-empty line before any title: keep it, then keep scanning.
            body_start.push(line.to_string());
        }
    }
    // Remaining lines after the title (or all lines if no title found).
    for line in lines {
        raw_lines.push(line);
    }
    // If no `#` title was ever found, the whole file is body.
    let body_lines: Vec<&str> = if title_consumed {
        raw_lines
    } else {
        // Reconstruct: body_start held owned strings; leak them back via a
        // combined re-parse of the full text instead (simplest correct path).
        text.lines().collect()
    };
    let _ = body_start; // (kept for clarity; full-text fallback above covers it)

    let number = parse_number_from_title(&title);
    let date_display = parse_date_from_title(&title).unwrap_or_else(|| fallback_date.clone());

    let mut intro_parts: Vec<String> = Vec::new();
    let mut outro_parts: Vec<String> = Vec::new();
    let mut features: Vec<String> = Vec::new();
    let mut fixes: Vec<String> = Vec::new();
    let mut misc: Vec<String> = Vec::new();
    let mut current: Option<Section> = None;
    let mut seen_section = false;

    for line in body_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Section headers: `## New Features:` / `## Bug Fixes:` / `## Misc:`.
        if let Some(hashes_stripped) = trimmed.strip_prefix("##") {
            let lower = hashes_stripped.to_lowercase();
            if lower.contains("feature") {
                current = Some(Section::Features);
            } else if lower.contains("bug") || lower.contains("fix") {
                current = Some(Section::Fixes);
            } else if lower.contains("misc") {
                current = Some(Section::Misc);
            } else {
                current = None;
            }
            seen_section = true;
            continue;
        }
        // Skip stray single-`#` headers inside the body.
        if trimmed.starts_with("# ") || trimmed == "#" {
            continue;
        }
        if let Some(bullet) = strip_bullet(trimmed) {
            let cleaned = clean_inline(bullet);
            if cleaned.is_empty() {
                continue;
            }
            match current {
                Some(Section::Features) => features.push(cleaned),
                Some(Section::Fixes) => fixes.push(cleaned),
                Some(Section::Misc) => misc.push(cleaned),
                None if !seen_section => intro_parts.push(cleaned),
                None => outro_parts.push(cleaned),
            }
        } else {
            // Plain paragraph line: intro before sections, outro after.
            let cleaned = clean_inline(trimmed);
            if cleaned.is_empty() {
                continue;
            }
            if !seen_section
                || current.is_none()
                    && intro_parts.is_empty()
                    && features.is_empty()
                    && fixes.is_empty()
                    && misc.is_empty()
            {
                // Still in the welcome area (or in an unknown section with no
                // bullets yet) — treat leading text as intro when no section
                // has produced content, else outro.
                if !seen_section {
                    intro_parts.push(cleaned);
                } else {
                    outro_parts.push(cleaned);
                }
            } else if current.is_none() {
                outro_parts.push(cleaned);
            } else {
                // Text inside a known section that isn't a bullet: per the
                // patch-notes spec this only happens for the trailing sign-off
                // after `## Misc:`, so route it to the outro.
                outro_parts.push(cleaned);
            }
        }
    }

    PatchNote {
        number,
        title,
        date_display,
        file_stem: file_stem.to_string(),
        sort_key,
        intro: intro_parts.join("\n\n"),
        features,
        fixes,
        misc,
        outro: outro_parts.join("\n\n"),
    }
}

/// Extract the patch number from `# Patch Note #N (...)` (case-insensitive).
fn parse_number_from_title(title: &str) -> Option<u32> {
    let lower = title.to_lowercase();
    let pos = lower.find("patch note")?;
    let rest = &title[pos + "patch note".len()..];
    let hash = rest.find('#')?;
    let after = &rest[hash + 1..];
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u32>().ok()
}

/// Extract the `(DD/MM/YYYY)` date from the title header, if present.
fn parse_date_from_title(title: &str) -> Option<String> {
    let start = title.find('(')?;
    let rest = &title[start + 1..];
    let end = rest.find(')')?;
    let candidate = rest[..end].trim();
    if candidate.is_empty() || !candidate.contains('/') {
        return None;
    }
    Some(candidate.to_string())
}

/// If the line is a markdown bullet (`-`, `*`, `•`), return its body.
fn strip_bullet(line: &str) -> Option<&str> {
    for marker in ["- ", "* ", "• ", "\t- ", "\t* "] {
        if let Some(rest) = line.strip_prefix(marker) {
            return Some(rest);
        }
    }
    // Bare `-` / `*` / `•` with nothing after counts as empty (skip).
    if line == "-" || line == "*" || line == "•" {
        return Some("");
    }
    None
}

/// Light inline-markdown cleanup for egui labels (which are plain text):
/// strips backticks, trims stray `**`/`__` markers and surrounding whitespace.
fn clean_inline(s: &str) -> String {
    let no_ticks = s.replace('`', "");
    let mut out = no_ticks.trim().to_string();
    // Trim paired emphasis markers like **bold** / __bold__ / *it* / _it_.
    for marker in ["**", "__", "*", "_"] {
        while out.len() >= marker.len() * 2 && out.starts_with(marker) && out.ends_with(marker) {
            out = out[marker.len()..out.len() - marker.len()]
                .trim()
                .to_string();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_filename_dates_day_first() {
        assert_eq!(parse_date_from_filename("25_09_2026"), Some((2026, 9, 25)));
        assert_eq!(parse_date_from_filename("01_12_2026"), Some((2026, 12, 1)));
        // Not DD_MM_YYYY -> rejected.
        assert_eq!(parse_date_from_filename("2026_09_25"), None);
        assert_eq!(parse_date_from_filename("09_25_2026"), None);
        assert_eq!(parse_date_from_filename("patch_notes_instructions"), None);
        assert_eq!(parse_date_from_filename("32_01_2026"), None);
        assert_eq!(parse_date_from_filename("25_13_2026"), None);
    }

    #[test]
    fn parses_full_example_from_instructions() {
        let text = "# Patch Note #1 (25/09/2026)\n\nThis is a small update today! :D\n\n## New Features:\n- imagine this is a really cool feature i added :D\n\n## Bug Fixes:\n- Fixed the whole house exploding when you launched MTT...\n\n## Misc:\n- Started work on new Rust vehicle system (Work in progress still!)\n\nThats it for todays update, See ya! :D\n";
        let note = parse_patch_note("25_09_2026", text);
        assert_eq!(note.number, Some(1));
        assert_eq!(note.title, "Patch Note #1 (25/09/2026)");
        assert_eq!(note.date_display, "25/09/2026");
        assert!(note.intro.contains("small update"));
        assert_eq!(note.features.len(), 1);
        assert_eq!(note.fixes.len(), 1);
        assert_eq!(note.misc.len(), 1);
        assert!(note.outro.contains("See ya"));
    }

    #[test]
    fn falls_back_to_filename_date_without_header_date() {
        let note = parse_patch_note("23_09_2026", "# Patch Note #1\n\nHi!\n");
        assert_eq!(note.number, Some(1));
        assert_eq!(note.date_display, "23/09/2026");
        assert_eq!(note.intro, "Hi!");
    }

    #[test]
    fn strips_code_ticks_from_bullets() {
        let note = parse_patch_note(
            "25_09_2026",
            "# Patch Note #3 (25/09/2026)\n\nIntro\n\n## New Features:\n- Ported to `game_new/` instance!\n",
        );
        assert_eq!(note.features, vec!["Ported to game_new/ instance!"]);
    }

    #[test]
    fn accepts_star_and_bullet_markers() {
        let note = parse_patch_note(
            "25_09_2026",
            "# Patch Note #1 (25/09/2026)\n\n## Misc:\n* one\n• two\n- three\n",
        );
        assert_eq!(note.misc.len(), 3);
    }

    #[test]
    fn sorts_newest_first_by_filename() {
        let a = parse_patch_note("23_09_2026", "# Patch Note #1 (23/09/2026)\n");
        let b = parse_patch_note("25_09_2026", "# Patch Note #3 (25/09/2026)\n");
        let mut v = vec![a, b];
        v.sort_by(|x, y| {
            y.sort_key
                .cmp(&x.sort_key)
                .then_with(|| y.number.cmp(&x.number))
        });
        assert_eq!(v[0].file_stem, "25_09_2026");
    }
}
