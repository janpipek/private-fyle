//! Office Open XML (DOCX, XLSX, PPTX) core and extended properties.

use std::io::{self, Read, Seek};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Field, Metadata, node_text, parse_xml, read_entry};

/// Reads `docProps/core.xml` and `docProps/app.xml`; both are optional.
pub fn read<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    cancel: &AtomicBool,
) -> io::Result<Metadata> {
    let core = read_entry(archive, "docProps/core.xml")?;
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    let app = read_entry(archive, "docProps/app.xml")?;
    parse(core.as_deref(), app.as_deref())
}

/// Maps the two property parts to metadata. Elements are matched by local
/// name, so transitional and strict namespaces both work.
pub fn parse(core: Option<&str>, app: Option<&str>) -> io::Result<Metadata> {
    let mut metadata = Metadata::default();
    metadata.text(Field::Format, "Office Open XML");
    if let Some(core) = core {
        let document = parse_xml(core, "docProps/core.xml")?;
        for node in document
            .root_element()
            .children()
            .filter(|n| n.is_element())
        {
            let text = node_text(node);
            match node.tag_name().name() {
                "title" => metadata.text(Field::Title, &text),
                "subject" => metadata.text(Field::Subject, &text),
                "creator" => metadata.text(Field::Author, &text),
                "keywords" => metadata.text(Field::Keywords, &text),
                "description" => metadata.text(Field::Description, &text),
                "language" => metadata.text(Field::Language, &text),
                "lastModifiedBy" => metadata.text(Field::LastModifiedBy, &text),
                "revision" => metadata.text(Field::Revision, &text),
                "created" => metadata.date(Field::Created, &text),
                "modified" => metadata.date(Field::Modified, &text),
                _ => {}
            }
        }
    }
    if let Some(app) = app {
        let document = parse_xml(app, "docProps/app.xml")?;
        for node in document
            .root_element()
            .children()
            .filter(|n| n.is_element())
        {
            let text = node_text(node);
            match node.tag_name().name() {
                "Application" => metadata.text(Field::Application, &text),
                "Company" => metadata.text(Field::Company, &text),
                "Pages" => metadata.count(Field::Pages, &text),
                "Slides" => metadata.count(Field::Slides, &text),
                "Words" => metadata.count(Field::Words, &text),
                "Characters" => metadata.count(Field::Characters, &text),
                "Paragraphs" => metadata.count(Field::Paragraphs, &text),
                _ => {}
            }
        }
    }
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::formats::document::{Field, Value};

    const CORE: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <dc:title>Quarterly report</dc:title><dc:subject>Finance</dc:subject>
  <dc:creator>Ann Author</dc:creator><cp:keywords>q3; revenue</cp:keywords>
  <dc:description>Numbers</dc:description><cp:lastModifiedBy>Bob</cp:lastModifiedBy>
  <cp:revision>7</cp:revision>
  <dcterms:created xsi:type="dcterms:W3CDTF">2024-01-02T10:00:00Z</dcterms:created>
  <dcterms:modified xsi:type="dcterms:W3CDTF">not a date</dcterms:modified>
</cp:coreProperties>"#;

    const APP: &str = r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">
  <Application>Microsoft Office Word</Application><Pages>3</Pages><Words>812</Words>
  <Characters>4630</Characters><Paragraphs>40</Paragraphs><Company>ACME</Company>
</Properties>"#;

    #[test]
    fn maps_core_and_app_properties() {
        let metadata = parse(Some(CORE), Some(APP)).unwrap().finish();
        let text = |field| match metadata.get(field) {
            Some(Value::Text(text)) => text.as_str(),
            _ => "",
        };
        assert_eq!(text(Field::Format), "Office Open XML");
        assert_eq!(text(Field::Title), "Quarterly report");
        assert_eq!(text(Field::Author), "Ann Author");
        assert_eq!(text(Field::Keywords), "q3; revenue");
        assert_eq!(text(Field::LastModifiedBy), "Bob");
        assert_eq!(text(Field::Revision), "7");
        assert_eq!(text(Field::Application), "Microsoft Office Word");
        assert_eq!(text(Field::Company), "ACME");
        assert_eq!(text(Field::Modified), "not a date");
        assert!(matches!(metadata.get(Field::Created), Some(Value::Time(_))));
        assert_eq!(metadata.get(Field::Pages), Some(&Value::Count(3)));
        assert_eq!(metadata.get(Field::Words), Some(&Value::Count(812)));
        assert_eq!(metadata.get(Field::Paragraphs), Some(&Value::Count(40)));
    }

    #[test]
    fn missing_parts_leave_only_the_format_and_bad_xml_fails() {
        let metadata = parse(None, None).unwrap();
        assert_eq!(metadata.fields.len(), 1);
        assert!(parse(Some("<broken"), None).is_err());
        assert!(
            parse(Some("<!DOCTYPE x [<!ENTITY a 'b'>]><x>&a;</x>"), None).is_err(),
            "DTDs are refused"
        );
    }
}
