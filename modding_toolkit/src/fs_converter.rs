//! Prepare Farming Simulator 22 packages as native MTT mod folders.
//!
//! The converter preserves package files and translates descriptor metadata;
//! it never executes the source package or its scripts.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use zip::ZipArchive;

const MANIFEST: &str = "modDesc.xml";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_PACKAGE_FILES: usize = 50_000;
const MAX_PACKAGE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_DIRECTORY_DEPTH: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SourceGame {
    #[default]
    Fs22,
    Fs25,
}

#[derive(Clone, Debug, Default)]
pub struct ConversionReport {
    pub success: bool,
    pub files_scanned: usize,
    pub files_copied: usize,
    pub warnings: usize,
    pub errors: usize,
    pub output_dir: Option<PathBuf>,
}

#[derive(Clone, Debug)]
struct PackageFile {
    relative_path: PathBuf,
    display_path: String,
    size: u64,
    archive_index: Option<usize>,
}

#[derive(Clone, Debug)]
enum PackageSource {
    Folder(PathBuf),
    Zip(PathBuf),
}

#[derive(Clone, Debug)]
struct Package {
    source: PackageSource,
    files: Vec<PackageFile>,
    manifest_index: usize,
}

#[derive(Clone, Debug)]
struct Metadata {
    id: String,
    name: String,
    version: String,
    author: String,
    description: String,
    descriptor_version: Option<String>,
}

/// Convert an FS22 folder or ZIP into an installable native MTT mod folder.
pub fn convert_fs22(
    source: &Path,
    mods_root: &Path,
    mut emit: impl FnMut(String),
) -> ConversionReport {
    let mut report = ConversionReport::default();
    emit(format!(
        "Starting FS22 conversion for '{}'.",
        source.display()
    ));
    let mut staging_dir = None;

    let result = convert_inner(source, mods_root, &mut report, &mut emit, &mut staging_dir);
    match result {
        Ok(output_dir) => {
            report.success = true;
            report.output_dir = Some(output_dir.clone());
            emit(format!(
                "Installed converted mod at '{}'.",
                output_dir.display()
            ));
        }
        Err(error) => {
            report.errors += 1;
            emit(format!("ERROR: {error}"));
            if let Some(staging_dir) = staging_dir {
                if let Err(cleanup_error) = fs::remove_dir_all(&staging_dir) {
                    if cleanup_error.kind() != io::ErrorKind::NotFound {
                        report.errors += 1;
                        emit(format!(
                            "ERROR: Could not remove incomplete output '{}': {cleanup_error}",
                            staging_dir.display()
                        ));
                    }
                }
            }
        }
    }

    emit(format!(
        "Conversion {}: {} file(s) scanned, {} copied, {} warning(s), {} error(s).",
        if report.success { "finished" } else { "failed" },
        report.files_scanned,
        report.files_copied,
        report.warnings,
        report.errors
    ));
    report
}

fn convert_inner(
    source: &Path,
    mods_root: &Path,
    report: &mut ConversionReport,
    emit: &mut impl FnMut(String),
    staging_dir: &mut Option<PathBuf>,
) -> Result<PathBuf, String> {
    let package = inspect_package(source, report, emit)?;
    let manifest = read_manifest(&package)?;
    let metadata = parse_metadata(&manifest, source, report, emit)?;
    let output_name = format!("fs22_{}", safe_component(&metadata.id));

    fs::create_dir_all(mods_root).map_err(|error| {
        format!(
            "cannot create MTT mods folder '{}': {error}",
            mods_root.display()
        )
    })?;
    let output_dir = mods_root.join(&output_name);
    if fs::symlink_metadata(&output_dir).is_ok() {
        return Err(format!(
            "output folder '{}' already exists; choose a different source name or move the existing mod",
            output_dir.display()
        ));
    }

    let temporary = temporary_output_dir(mods_root)?;
    fs::create_dir(&temporary).map_err(|error| {
        format!(
            "cannot create temporary output '{}': {error}",
            temporary.display()
        )
    })?;
    *staging_dir = Some(temporary.clone());

    copy_package(&package, &temporary, report, emit)?;
    let converted_manifest = render_moddata(&metadata);
    let manifest_path = temporary.join("moddata.xml");
    let mut manifest_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&manifest_path)
        .map_err(|error| format!("cannot create native moddata.xml: {error}"))?;
    manifest_file
        .write_all(converted_manifest.as_bytes())
        .map_err(|error| format!("cannot write native moddata.xml: {error}"))?;
    emit("Created native moddata.xml (converted_from=fs22).".to_string());
    drop(manifest_file);

    fs::rename(&temporary, &output_dir).map_err(|error| {
        format!(
            "cannot install converted mod at '{}': {error}",
            output_dir.display()
        )
    })?;
    *staging_dir = None;
    Ok(output_dir)
}

fn inspect_package(
    source: &Path,
    report: &mut ConversionReport,
    emit: &mut impl FnMut(String),
) -> Result<Package, String> {
    if source.is_dir() {
        inspect_folder(source, report, emit)
    } else if source.is_file()
        && source
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
    {
        inspect_zip(source, report, emit)
    } else {
        Err(format!(
            "'{}' is not an FS mod folder or ZIP archive",
            source.display()
        ))
    }
}

fn inspect_folder(
    source: &Path,
    report: &mut ConversionReport,
    emit: &mut impl FnMut(String),
) -> Result<Package, String> {
    let root = source
        .canonicalize()
        .map_err(|error| format!("cannot open mod folder '{}': {error}", source.display()))?;
    emit(format!("Checked source folder '{}'.", root.display()));

    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut total_bytes = 0_u64;
    let mut entry_count = 0_usize;
    let mut pending = vec![(root.clone(), PathBuf::new(), 0_usize)];
    while let Some((directory, relative_directory, depth)) = pending.pop() {
        if depth > MAX_DIRECTORY_DEPTH {
            return Err(format!(
                "folder depth exceeds the {MAX_DIRECTORY_DEPTH} level safety limit"
            ));
        }
        let mut entries = fs::read_dir(&directory)
            .map_err(|error| format!("cannot scan '{}': {error}", directory.display()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("cannot read a directory entry: {error}"))?;
        entry_count += entries.len();
        if entry_count > MAX_PACKAGE_FILES {
            return Err(format!(
                "package exceeds the {MAX_PACKAGE_FILES} entry safety limit"
            ));
        }
        entries.sort_by_key(|entry| entry.file_name());

        for entry in entries {
            let path = entry.path();
            let file_type = fs::symlink_metadata(&path)
                .map_err(|error| format!("cannot inspect '{}': {error}", path.display()))?
                .file_type();
            if file_type.is_symlink() {
                return Err(format!(
                    "symbolic links are not copied; found '{}'",
                    path.display()
                ));
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| format!("path '{}' is not valid Unicode", path.display()))?;
            let relative = relative_directory.join(name);
            if file_type.is_dir() {
                pending.push((path, relative, depth + 1));
                continue;
            }
            if !file_type.is_file() {
                return Err(format!("unsupported filesystem entry '{}'", path.display()));
            }
            let relative_text = path_to_package_text(&relative)?;
            let relative_path = safe_relative_path(&relative_text)?;
            let key = relative_text.to_lowercase();
            if !seen.insert(key) {
                return Err(format!("duplicate package path '{relative_text}'"));
            }
            let size = fs::metadata(&path)
                .map_err(|error| format!("cannot inspect file '{}': {error}", path.display()))?
                .len();
            check_package_limits(files.len() + 1, total_bytes, size)?;
            total_bytes += size;
            report.files_scanned += 1;
            emit(format!("Scanned: {relative_text}."));
            emit(format!(
                "Checked path and size: {relative_text} ({size} bytes)."
            ));
            files.push(PackageFile {
                relative_path,
                display_path: relative_text,
                size,
                archive_index: None,
            });
        }
    }

    files.sort_by(|left, right| left.display_path.cmp(&right.display_path));
    let manifest_index = files
        .iter()
        .position(|file| {
            file.relative_path.components().count() == 1
                && file
                    .relative_path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(MANIFEST))
        })
        .ok_or_else(|| format!("{MANIFEST} not found at the mod folder root"))?;

    Ok(Package {
        source: PackageSource::Folder(root),
        files,
        manifest_index,
    })
}

fn inspect_zip(
    source: &Path,
    report: &mut ConversionReport,
    emit: &mut impl FnMut(String),
) -> Result<Package, String> {
    let file = fs::File::open(source)
        .map_err(|error| format!("cannot open ZIP '{}': {error}", source.display()))?;
    let mut archive =
        ZipArchive::new(file).map_err(|error| format!("invalid ZIP archive: {error}"))?;
    if archive.len() > MAX_PACKAGE_FILES {
        return Err(format!(
            "ZIP archive exceeds the {MAX_PACKAGE_FILES} entry safety limit"
        ));
    }
    let mut entries = Vec::new();
    let mut descriptors = Vec::new();
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("cannot inspect ZIP entry #{index}: {error}"))?;
        let raw_name = entry.name().replace('\\', "/");
        let normalized_name = safe_relative_text(&raw_name)?;
        if entry.is_dir() {
            continue;
        }
        let size = entry.size();
        entries.push((index, normalized_name.clone(), size));
        if normalized_name
            .rsplit('/')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(MANIFEST))
        {
            descriptors.push(normalized_name);
        }
    }

    let root_descriptors: Vec<_> = descriptors
        .iter()
        .filter(|name| !name.contains('/'))
        .cloned()
        .collect();
    let manifest_path = match (root_descriptors.as_slice(), descriptors.as_slice()) {
        ([root], _) => root.clone(),
        ([], [only]) => only.clone(),
        ([], []) => return Err(format!("{MANIFEST} not found in ZIP archive")),
        _ => return Err(format!("multiple {MANIFEST} files found in ZIP archive")),
    };
    let prefix = manifest_path
        .rsplit_once('/')
        .map(|(prefix, _)| prefix.to_string())
        .unwrap_or_default();
    emit(if prefix.is_empty() {
        "Found modDesc.xml at the ZIP root.".to_string()
    } else {
        format!("Found modDesc.xml under package folder '{prefix}'.")
    });

    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut total_bytes = 0_u64;
    for (index, name, size) in entries {
        let relative_text = if prefix.is_empty() {
            name.as_str()
        } else if let Some(relative) = name.strip_prefix(&format!("{prefix}/")) {
            relative
        } else {
            continue;
        };
        let relative_path = safe_relative_path(relative_text)?;
        let key = relative_text.to_lowercase();
        if !seen.insert(key) {
            return Err(format!("duplicate package path '{relative_text}'"));
        }
        check_package_limits(files.len() + 1, total_bytes, size)?;
        total_bytes += size;
        report.files_scanned += 1;
        emit(format!("Scanned: {relative_text}."));
        emit(format!(
            "Checked path and size: {relative_text} ({size} bytes)."
        ));
        files.push(PackageFile {
            relative_path,
            display_path: relative_text.to_string(),
            size,
            archive_index: Some(index),
        });
    }
    files.sort_by(|left, right| left.display_path.cmp(&right.display_path));
    let manifest_relative = manifest_path
        .strip_prefix(&format!("{prefix}/"))
        .unwrap_or(&manifest_path);
    let manifest_index = files
        .iter()
        .position(|file| file.display_path == manifest_relative)
        .ok_or_else(|| format!("{MANIFEST} was not included in the selected ZIP package"))?;

    Ok(Package {
        source: PackageSource::Zip(source.to_path_buf()),
        files,
        manifest_index,
    })
}

fn read_manifest(package: &Package) -> Result<Vec<u8>, String> {
    let file = &package.files[package.manifest_index];
    if file.size > MAX_MANIFEST_BYTES {
        return Err(format!("{MANIFEST} exceeds the 1 MiB size limit"));
    }
    match &package.source {
        PackageSource::Folder(root) => {
            let path = root.join(&file.relative_path);
            let resolved = path
                .canonicalize()
                .map_err(|error| format!("cannot read {MANIFEST}: {error}"))?;
            if !resolved.starts_with(root) {
                return Err(format!("{MANIFEST} points outside the mod folder"));
            }
            read_limited(
                fs::File::open(resolved)
                    .map_err(|error| format!("cannot open {MANIFEST}: {error}"))?,
            )
        }
        PackageSource::Zip(path) => {
            let archive_file = fs::File::open(path)
                .map_err(|error| format!("cannot open ZIP '{}': {error}", path.display()))?;
            let mut archive = ZipArchive::new(archive_file)
                .map_err(|error| format!("invalid ZIP archive: {error}"))?;
            let entry = archive
                .by_index(file.archive_index.ok_or("missing ZIP entry index")?)
                .map_err(|error| format!("cannot read {MANIFEST} from ZIP: {error}"))?;
            read_limited(entry)
        }
    }
}

fn parse_metadata(
    bytes: &[u8],
    source: &Path,
    report: &mut ConversionReport,
    emit: &mut impl FnMut(String),
) -> Result<Metadata, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| format!("{MANIFEST} is not valid UTF-8: {error}"))?;
    let document = roxmltree::Document::parse(text)
        .map_err(|error| format!("invalid {MANIFEST} XML: {error}"))?;
    let root = document.root_element();
    if !root.has_tag_name("modDesc") {
        return Err(format!(
            "invalid {MANIFEST}: expected a <modDesc> root element"
        ));
    }
    emit(format!("Parsed and checked {MANIFEST}."));

    let name = localized_field(root, "title");
    let description = localized_field(root, "description");
    let author = text_field(root, "author");
    let version = text_field(root, "version");
    let fallback_name = source
        .file_stem()
        .or_else(|| source.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Converted FS22 Mod".to_string());
    let name = if name.is_empty() { fallback_name } else { name };
    let raw_id = source
        .file_stem()
        .or_else(|| source.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "converted_mod".to_string());
    let id = safe_component(&raw_id);
    let descriptor_version = root.attribute("descVersion").map(str::to_string);

    let known_elements = [
        "title",
        "description",
        "author",
        "version",
        "iconFilename",
        "storeItems",
        "storeCategories",
        "brands",
        "vehicleTypes",
        "specializations",
        "extraSourceFiles",
        "dependencies",
        "multiplayer",
        "modCategory",
        "price",
        "credits",
        "l10n",
        "inputBinding",
    ];
    let unknown: Vec<_> = root
        .children()
        .filter(|node| node.is_element())
        .map(|node| node.tag_name().name())
        .filter(|tag| !known_elements.iter().any(|known| known == tag))
        .collect();
    if !unknown.is_empty() {
        report.warnings += 1;
        emit(format!(
            "WARNING: Unmapped FS descriptor sections were preserved in the source files: {}.",
            unknown.join(", ")
        ));
    }

    let store_item_count = root
        .children()
        .find(|node| node.has_tag_name("storeItems"))
        .map(|items| {
            items
                .children()
                .filter(|node| node.has_tag_name("storeItem"))
                .count()
        })
        .unwrap_or_default();
    let contains_scripts = ["extraSourceFiles", "specializations", "vehicleTypes"]
        .iter()
        .filter_map(|tag| root.children().find(|node| node.has_tag_name(*tag)))
        .flat_map(|group| group.children())
        .filter(|node| node.is_element())
        .any(|node| {
            node.attribute("filename")
                .is_some_and(|filename| filename.to_ascii_lowercase().ends_with(".lua"))
        });
    report.warnings += 1;
    emit(format!(
        "WARNING: This pass converts descriptor metadata only; {store_item_count} FS store item(s), vehicle definitions, assets, and scripts are preserved but not translated into MTT content."
    ));
    if contains_scripts {
        emit("FS scripts were detected. They will not be executed by the converter.".to_string());
    }

    Ok(Metadata {
        id,
        name,
        version: if version.is_empty() {
            "Unknown".to_string()
        } else {
            version
        },
        author: if author.is_empty() {
            "Unknown".to_string()
        } else {
            author
        },
        description,
        descriptor_version,
    })
}

fn copy_package(
    package: &Package,
    output: &Path,
    report: &mut ConversionReport,
    emit: &mut impl FnMut(String),
) -> Result<(), String> {
    let mut archive = match &package.source {
        PackageSource::Zip(path) => {
            let file = fs::File::open(path)
                .map_err(|error| format!("cannot reopen ZIP '{}': {error}", path.display()))?;
            Some(ZipArchive::new(file).map_err(|error| format!("invalid ZIP archive: {error}"))?)
        }
        PackageSource::Folder(_) => None,
    };
    for file in &package.files {
        let mut relative = file.relative_path.clone();
        if relative.components().count() == 1
            && relative
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("moddata.xml"))
        {
            relative = PathBuf::from("fs_original_moddata.xml");
            report.warnings += 1;
            emit(
                "WARNING: Preserved the source moddata.xml as fs_original_moddata.xml.".to_string(),
            );
        }
        let target = output.join(&relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create '{}': {error}", parent.display()))?;
        }
        let mut destination = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(|error| format!("cannot create '{}': {error}", target.display()))?;
        let copied = match &package.source {
            PackageSource::Folder(root) => {
                let source_path = root.join(&file.relative_path);
                let metadata = fs::symlink_metadata(&source_path).map_err(|error| {
                    format!("cannot recheck '{}': {error}", source_path.display())
                })?;
                if !metadata.file_type().is_file() {
                    return Err(format!(
                        "source changed while converting '{}'",
                        source_path.display()
                    ));
                }
                let resolved = source_path.canonicalize().map_err(|error| {
                    format!("cannot resolve '{}': {error}", source_path.display())
                })?;
                if !resolved.starts_with(root) {
                    return Err(format!(
                        "source file '{}' points outside the mod folder",
                        source_path.display()
                    ));
                }
                io::copy(
                    &mut fs::File::open(resolved)
                        .map_err(|error| {
                            format!("cannot read '{}': {error}", source_path.display())
                        })?
                        .take(file.size.saturating_add(1)),
                    &mut destination,
                )
                .map_err(|error| format!("cannot copy '{}': {error}", file.display_path))?
            }
            PackageSource::Zip(_) => {
                let entry_index = file.archive_index.ok_or("missing ZIP entry index")?;
                let entry = archive
                    .as_mut()
                    .ok_or("ZIP archive was not opened")?
                    .by_index(entry_index)
                    .map_err(|error| format!("cannot read '{}': {error}", file.display_path))?;
                io::copy(
                    &mut entry.take(file.size.saturating_add(1)),
                    &mut destination,
                )
                .map_err(|error| format!("cannot extract '{}': {error}", file.display_path))?
            }
        };
        if copied != file.size {
            return Err(format!(
                "file '{}' changed size while copying (expected {}, copied {copied})",
                file.display_path, file.size
            ));
        }
        report.files_copied += 1;
        emit(format!(
            "Copied unchanged: {} ({} bytes).",
            file.display_path, file.size
        ));
    }
    Ok(())
}

fn render_moddata(metadata: &Metadata) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<moddata>\n");
    append_xml_element(&mut xml, "id", &format!("fs22_{}", metadata.id));
    append_xml_element(&mut xml, "name", &metadata.name);
    append_xml_element(&mut xml, "version", &metadata.version);
    append_xml_element(&mut xml, "author", &metadata.author);
    append_xml_element(&mut xml, "description", &metadata.description);
    if let Some(version) = &metadata.descriptor_version {
        append_xml_element(&mut xml, "source_descriptor_version", version);
    }
    append_xml_element(&mut xml, "converted_from", "fs22");
    xml.push_str("</moddata>\n");
    xml
}

fn append_xml_element(xml: &mut String, tag: &str, value: &str) {
    xml.push_str("  <");
    xml.push_str(tag);
    xml.push('>');
    xml.push_str(&escape_xml(value));
    xml.push_str("</");
    xml.push_str(tag);
    xml.push_str(">\n");
}

fn escape_xml(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        escaped.push_str(match character {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&apos;",
            _ => {
                escaped.push(character);
                continue;
            }
        });
    }
    escaped
}

fn text_field(root: roxmltree::Node<'_, '_>, name: &str) -> String {
    root.children()
        .find(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case(name))
        .and_then(|node| node.text())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or_default()
        .to_string()
}

fn localized_field(root: roxmltree::Node<'_, '_>, name: &str) -> String {
    let Some(node) = root
        .children()
        .find(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case(name))
    else {
        return String::new();
    };
    let text = |node: roxmltree::Node<'_, '_>| {
        node.text()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    node.children()
        .find(|child| child.is_element() && child.tag_name().name().eq_ignore_ascii_case("en"))
        .and_then(text)
        .or_else(|| {
            node.children()
                .filter(|child| child.is_element())
                .find_map(text)
        })
        .or_else(|| text(node))
        .unwrap_or_default()
}

fn safe_component(value: &str) -> String {
    let mut component: String = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect();
    while component.ends_with('.') || component.ends_with(' ') {
        component.pop();
    }
    component.truncate(100);
    if component.is_empty() || component == "." || component == ".." {
        component = "converted_mod".to_string();
    }
    component
}

fn safe_relative_text(name: &str) -> Result<String, String> {
    let normalized = name.replace('\\', "/");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || normalized
            .split('/')
            .any(|part| part == ".." || part.contains(':'))
    {
        return Err(format!("unsafe package path '{name}'"));
    }
    let parts: Vec<_> = normalized
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty()
        || parts.iter().any(|part| {
            part.chars().any(|character| {
                character.is_control() || matches!(character, '<' | '>' | '"' | '|' | '?' | '*')
            }) || part.ends_with('.')
                || part.ends_with(' ')
        })
    {
        return Err(format!("unsafe package path '{name}'"));
    }
    Ok(parts.join("/"))
}

fn safe_relative_path(name: &str) -> Result<PathBuf, String> {
    let normalized = safe_relative_text(name)?;
    Ok(normalized.split('/').collect())
}

fn path_to_package_text(path: &Path) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| format!("package path '{}' is not valid Unicode", path.display()))?;
    safe_relative_text(text)
}

fn check_package_limits(
    file_count: usize,
    previous_bytes: u64,
    next_bytes: u64,
) -> Result<(), String> {
    if file_count > MAX_PACKAGE_FILES {
        return Err(format!(
            "package exceeds the {MAX_PACKAGE_FILES} file safety limit"
        ));
    }
    let total = previous_bytes
        .checked_add(next_bytes)
        .ok_or_else(|| "package size overflow".to_string())?;
    if total > MAX_PACKAGE_BYTES {
        return Err(format!(
            "package exceeds the {} GiB uncompressed size safety limit",
            MAX_PACKAGE_BYTES / (1024 * 1024 * 1024)
        ));
    }
    Ok(())
}

fn read_limited(reader: impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read {MANIFEST}: {error}"))?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(format!("{MANIFEST} exceeds the 1 MiB size limit"));
    }
    Ok(bytes)
}

fn temporary_output_dir(mods_root: &Path) -> Result<PathBuf, String> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("system clock is before UNIX epoch: {error}"))?
        .as_nanos();
    Ok(mods_root.join(format!(
        ".fs22-convert-{}-{timestamp}.tmp",
        std::process::id()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "mtt-fs22-converter-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut archive = ZipWriter::new(fs::File::create(path).unwrap());
        for (name, contents) in entries {
            archive
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            archive.write_all(contents).unwrap();
        }
        archive.finish().unwrap();
    }

    #[test]
    fn converts_folder_metadata_and_preserves_package_files() {
        let temp = TempDir::new();
        let source = temp.0.join("FS22_Example");
        fs::create_dir_all(source.join("vehicles")).unwrap();
        fs::write(
            source.join(MANIFEST),
            r#"<modDesc descVersion="79"><title><de>Beispiel</de><en>Tractor &amp; Trailer</en></title><author>Farm &amp; Co</author><version>1.2</version><description><en>Works &lt;well&gt;</en></description></modDesc>"#,
        )
        .unwrap();
        fs::write(source.join("vehicles/tractor.xml"), "<vehicle/>").unwrap();
        let mut log = Vec::new();

        let report = convert_fs22(&source, &temp.0.join("mods"), |line| log.push(line));

        assert!(report.success, "{log:?}");
        assert_eq!(report.files_scanned, 2);
        assert_eq!(report.files_copied, 2);
        assert_eq!(report.warnings, 1);
        assert_eq!(report.errors, 0);
        let output = report.output_dir.unwrap();
        let manifest_text = fs::read_to_string(output.join("moddata.xml")).unwrap();
        assert!(manifest_text.contains("<converted_from>fs22</converted_from>"));
        assert!(manifest_text.contains("<name>Tractor &amp; Trailer</name>"));
        assert!(manifest_text.contains("<author>Farm &amp; Co</author>"));
        assert!(manifest_text.contains("<source_descriptor_version>79</source_descriptor_version>"));
        assert_eq!(
            fs::read_to_string(output.join("vehicles/tractor.xml")).unwrap(),
            "<vehicle/>"
        );
        let (installed, warnings) = mtt_modding::scan_mods(&temp.0.join("mods"));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].manifest.name, "Tractor & Trailer");
    }

    #[test]
    fn converts_zip_with_a_single_wrapper_folder() {
        let temp = TempDir::new();
        let source = temp.0.join("FS22_wrapper.zip");
        write_zip(
            &source,
            &[
                (
                    "package/modDesc.xml",
                    b"<modDesc><title><en>Wrapped Mod</en></title></modDesc>",
                ),
                ("package/assets/model.i3d", b"asset data"),
            ],
        );
        let report = convert_fs22(&source, &temp.0.join("mods"), |_| {});

        assert!(report.success);
        let output = report.output_dir.unwrap();
        assert!(output.join("assets/model.i3d").is_file());
        assert!(output.join("moddata.xml").is_file());
    }

    #[test]
    fn rejects_zip_traversal_without_writing_outside_the_mods_folder() {
        let temp = TempDir::new();
        let source = temp.0.join("FS22_bad.zip");
        write_zip(
            &source,
            &[
                ("modDesc.xml", b"<modDesc/>"),
                ("../outside.txt", b"must not escape"),
            ],
        );
        let mods = temp.0.join("mods");
        let report = convert_fs22(&source, &mods, |_| {});

        assert!(!report.success);
        assert!(report.errors > 0);
        assert!(!temp.0.join("outside.txt").exists());
        assert!(
            !mods.exists() || fs::read_dir(&mods).unwrap().next().is_none(),
            "a rejected archive must not leave output behind"
        );
    }

    #[test]
    fn refuses_to_overwrite_an_existing_mod_folder() {
        let temp = TempDir::new();
        let source = temp.0.join("Existing");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join(MANIFEST), "<modDesc/>").unwrap();
        let mods = temp.0.join("mods");
        fs::create_dir_all(mods.join("fs22_Existing")).unwrap();
        let report = convert_fs22(&source, &mods, |_| {});

        assert!(!report.success);
        assert_eq!(report.errors, 1);
        assert_eq!(fs::read_dir(&mods).unwrap().count(), 1);
    }
}
