//! Bounded document metadata (PDF, Office Open XML, OpenDocument, EPUB) for Properties.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek};
use std::path::Path;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

/// EPUB package (OPF) Dublin Core metadata.
pub mod epub;
/// OpenDocument `meta.xml` metadata.
pub mod odf;
/// Office Open XML `docProps/core.xml` and `docProps/app.xml` metadata.
pub mod ooxml;
/// PDF document information through Poppler's `pdfinfo`.
pub mod pdf;

/// Largest metadata XML entry read from a document archive.
const MAX_XML: u64 = 1024 * 1024;
/// Longest kept value, in characters; longer values are cut and flagged.
const MAX_CHARS: usize = 4096;
/// Most authors or keywords joined into one value.
const MAX_ITEMS: usize = 64;

/// A document family with its own metadata layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Pdf,
    Ooxml,
    Odf,
    Epub,
}

/// The document format implied by a lowercase extension, if any.
pub fn candidate(ext: &str) -> Option<Format> {
    Some(match ext {
        "pdf" => Format::Pdf,
        "docx" | "docm" | "dotx" | "dotm" | "xlsx" | "xlsm" | "xltx" | "xltm" | "pptx" | "pptm"
        | "potx" | "potm" | "ppsx" | "ppsm" => Format::Ooxml,
        "odt" | "ott" | "ods" | "ots" | "odp" | "otp" | "odg" | "otg" => Format::Odf,
        "epub" => Format::Epub,
        _ => return None,
    })
}

/// Semantic document fields, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    Format,
    Title,
    Subject,
    Author,
    Keywords,
    Description,
    Language,
    Publisher,
    Company,
    Published,
    Created,
    Modified,
    LastModifiedBy,
    Application,
    Producer,
    Revision,
    Encrypted,
    Pages,
    Slides,
    Words,
    Characters,
    Paragraphs,
}

impl Field {
    /// Stable field identity, also used for the Properties label.
    pub fn id(self) -> &'static str {
        match self {
            Self::Format => "format",
            Self::Title => "title",
            Self::Subject => "subject",
            Self::Author => "author",
            Self::Keywords => "keywords",
            Self::Description => "description",
            Self::Language => "language",
            Self::Publisher => "publisher",
            Self::Company => "company",
            Self::Published => "published",
            Self::Created => "created",
            Self::Modified => "modified",
            Self::LastModifiedBy => "last_modified_by",
            Self::Application => "application",
            Self::Producer => "producer",
            Self::Revision => "revision",
            Self::Encrypted => "encrypted",
            Self::Pages => "pages",
            Self::Slides => "slides",
            Self::Words => "words",
            Self::Characters => "characters",
            Self::Paragraphs => "paragraphs",
        }
    }

    /// Whether the field is a document statistic rather than a description.
    pub fn is_statistic(self) -> bool {
        matches!(
            self,
            Self::Pages | Self::Slides | Self::Words | Self::Characters | Self::Paragraphs
        )
    }
}

/// A typed metadata value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Count(u64),
    Time(SystemTime),
}

/// Metadata read from one document, in [`Field`] order after [`Metadata::finish`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    /// Present fields; empty source values are left out.
    pub fields: Vec<(Field, Value)>,
    /// Whether a value was cut at [`MAX_CHARS`] or a list at [`MAX_ITEMS`].
    pub truncated: bool,
}

impl Metadata {
    /// The value of `field`, when present.
    pub fn get(&self, field: Field) -> Option<&Value> {
        self.fields
            .iter()
            .find(|(present, _)| *present == field)
            .map(|(_, value)| value)
    }

    /// Sets trimmed text, skipping empty values and capping long ones.
    pub fn text(&mut self, field: Field, raw: &str) {
        let raw = raw.trim();
        if raw.is_empty() {
            return;
        }
        let text = match raw.char_indices().nth(MAX_CHARS) {
            Some((end, _)) => {
                self.truncated = true;
                format!("{}…", &raw[..end])
            }
            None => raw.to_string(),
        };
        self.set(field, Value::Text(text));
    }

    /// Joins several values with `; `, skipping empty ones.
    pub fn list<'a>(&mut self, field: Field, values: impl IntoIterator<Item = &'a str>) {
        let mut items: Vec<&str> = values
            .into_iter()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .collect();
        if items.len() > MAX_ITEMS {
            items.truncate(MAX_ITEMS);
            self.truncated = true;
        }
        self.text(field, &items.join("; "));
    }

    /// Sets a count, ignoring values that are not unsigned integers.
    pub fn count(&mut self, field: Field, raw: &str) {
        if let Ok(count) = raw.trim().parse() {
            self.set(field, Value::Count(count));
        }
    }

    /// Sets an ISO 8601 date; dates without a zone are local time and values
    /// that are not full date-times (an EPUB's `2020`) stay text.
    pub fn date(&mut self, field: Field, raw: &str) {
        match parse_date(raw.trim()) {
            Some(time) => self.set(field, Value::Time(time)),
            None => self.text(field, raw),
        }
    }

    fn set(&mut self, field: Field, value: Value) {
        match self
            .fields
            .iter_mut()
            .find(|(present, _)| *present == field)
        {
            Some(slot) => slot.1 = value,
            None => self.fields.push((field, value)),
        }
    }

    /// Sorts the fields into display order.
    pub fn finish(mut self) -> Self {
        self.fields.sort_by_key(|(field, _)| *field);
        self
    }
}

/// Reads the metadata of a local document; call from a background worker.
pub fn read(path: &Path, format: Format, cancel: &AtomicBool) -> io::Result<Metadata> {
    let metadata = match format {
        Format::Pdf => pdf::read(path, cancel)?,
        Format::Ooxml | Format::Odf | Format::Epub => {
            let mut archive = zip::ZipArchive::new(BufReader::new(File::open(path)?))
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
            match format {
                Format::Ooxml => ooxml::read(&mut archive, cancel)?,
                Format::Odf => odf::read(&mut archive, &extension(path))?,
                _ => epub::read(&mut archive, cancel)?,
            }
        }
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    Ok(metadata.finish())
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Parses `2024-01-02T10:00:00Z`, `…+01`, `…+01:00` or a zoneless local date-time.
fn parse_date(raw: &str) -> Option<SystemTime> {
    // pdfinfo -isodates writes offsets as `+01`, which needs minutes to parse.
    let padded;
    let raw = match raw.len().checked_sub(3).and_then(|at| raw.get(at..)) {
        Some(tail)
            if (tail.starts_with('+') || tail.starts_with('-'))
                && tail[1..].bytes().all(|b| b.is_ascii_digit())
                && raw.contains('T') =>
        {
            padded = format!("{raw}:00");
            padded.as_str()
        }
        _ => raw,
    };
    let timestamp = jiff::Timestamp::from_str(raw).ok().or_else(|| {
        let civil = jiff::civil::DateTime::from_str(raw).ok()?;
        if !raw.contains('T') {
            return None;
        }
        civil
            .to_zoned(jiff::tz::TimeZone::system())
            .ok()
            .map(|zoned| zoned.timestamp())
    })?;
    crate::fs_ops::system_time_from_timestamp(timestamp)
}

/// Reads a zip entry as text, refusing entries over [`MAX_XML`] uncompressed.
fn read_entry<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
) -> io::Result<Option<String>> {
    let entry = match archive.by_name(name) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(io::Error::other(format!("{name}: {e}"))),
    };
    let too_large = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{name} is larger than 1 MiB"),
        )
    };
    if entry.size() > MAX_XML {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    entry.take(MAX_XML + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_XML {
        return Err(too_large());
    }
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// Parses XML without DTDs (no entity expansion) and with a node limit.
fn parse_xml<'a>(text: &'a str, name: &str) -> io::Result<roxmltree::Document<'a>> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: 200_000,
        ..Default::default()
    };
    roxmltree::Document::parse_with_options(text, options)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{name}: {e}")))
}

/// The text of an element, concatenating its descendant text nodes.
fn node_text(node: roxmltree::Node) -> String {
    node.descendants()
        .filter(|child| child.is_text())
        .filter_map(|child| child.text())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Field, Format, Metadata, Value, candidate, parse_date, read};
    use std::io::Write;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, UNIX_EPOCH};
    use tempfile::TempDir;

    #[test]
    fn candidates_follow_extensions() {
        assert_eq!(candidate("pdf"), Some(Format::Pdf));
        assert_eq!(candidate("xlsx"), Some(Format::Ooxml));
        assert_eq!(candidate("odp"), Some(Format::Odf));
        assert_eq!(candidate("epub"), Some(Format::Epub));
        assert_eq!(candidate("doc"), None);
        assert_eq!(candidate("txt"), None);
    }

    #[test]
    fn dates_accept_zones_short_offsets_and_local_times() {
        let utc = UNIX_EPOCH + Duration::from_secs(1_704_189_600);
        assert_eq!(parse_date("2024-01-02T10:00:00Z"), Some(utc));
        assert_eq!(
            parse_date("2024-01-02T11:00:00+01"),
            Some(utc),
            "pdfinfo offsets"
        );
        assert_eq!(parse_date("2024-01-02T11:00:00+01:00"), Some(utc));
        assert!(parse_date("2024-01-02T10:00:00.123").is_some());
        assert_eq!(parse_date("2020"), None);
        assert_eq!(parse_date("2020-05-01"), None);
        assert_eq!(parse_date(""), None);
    }

    #[test]
    fn values_are_trimmed_capped_and_ordered() {
        let mut metadata = Metadata::default();
        metadata.text(Field::Title, "  ");
        metadata.count(Field::Pages, "many");
        assert!(metadata.fields.is_empty());
        metadata.count(Field::Pages, " 3 ");
        metadata.text(Field::Title, &"x".repeat(5000));
        metadata.date(Field::Published, "2020");
        metadata.list(Field::Author, ["Ann", " ", "Bob"]);
        let metadata = metadata.finish();
        assert!(metadata.truncated);
        let fields: Vec<Field> = metadata.fields.iter().map(|(field, _)| *field).collect();
        assert_eq!(
            fields,
            [Field::Title, Field::Author, Field::Published, Field::Pages]
        );
        assert_eq!(
            metadata.get(Field::Author),
            Some(&Value::Text("Ann; Bob".into()))
        );
        assert_eq!(
            metadata.get(Field::Published),
            Some(&Value::Text("2020".into()))
        );
        assert!(
            matches!(metadata.get(Field::Title), Some(Value::Text(t)) if t.chars().count() == 4097)
        );
    }

    fn zip(dir: &TempDir, name: &str, entries: &[(&str, &str)]) -> std::path::PathBuf {
        let path = dir.path().join(name);
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (entry, text) in entries {
            zip.start_file(*entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    #[test]
    fn reads_archives_end_to_end() {
        let dir = TempDir::new().unwrap();
        let docx = zip(
            &dir,
            "a.docx",
            &[(
                "docProps/core.xml",
                r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Plan</dc:title></cp:coreProperties>"#,
            )],
        );
        let cancel = AtomicBool::new(false);
        let metadata = read(&docx, Format::Ooxml, &cancel).unwrap();
        assert_eq!(
            metadata.get(Field::Title),
            Some(&Value::Text("Plan".into()))
        );
        assert_eq!(metadata.fields[0].0, Field::Format);

        let odp = zip(
            &dir,
            "b.odp",
            &[(
                "meta.xml",
                r#"<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0"><office:meta><meta:document-statistic meta:page-count="4"/></office:meta></office:document-meta>"#,
            )],
        );
        let metadata = read(&odp, Format::Odf, &cancel).unwrap();
        assert_eq!(metadata.get(Field::Slides), Some(&Value::Count(4)));

        let broken = dir.path().join("c.epub");
        std::fs::write(&broken, b"not a zip").unwrap();
        assert!(read(&broken, Format::Epub, &cancel).is_err());
    }
}
