//! OpenDocument (ODT, ODS, ODP, ODG) `meta.xml` metadata.

use std::io::{self, Read, Seek};

use super::{Field, Metadata, node_text, parse_xml, read_entry};

/// Reads `meta.xml`; `ext` decides whether ODP page counts are slides.
pub fn read<R: Read + Seek>(archive: &mut zip::ZipArchive<R>, ext: &str) -> io::Result<Metadata> {
    let meta = read_entry(archive, "meta.xml")?;
    parse(meta.as_deref(), matches!(ext, "odp" | "otp"))
}

/// Maps `meta.xml` to metadata. In ODF `dc:creator` is the last editor and
/// `meta:initial-creator` the author.
pub fn parse(meta: Option<&str>, slides: bool) -> io::Result<Metadata> {
    let mut metadata = Metadata::default();
    metadata.text(Field::Format, "OpenDocument");
    let Some(meta) = meta else {
        return Ok(metadata);
    };
    let document = parse_xml(meta, "meta.xml")?;
    let root = document.root_element();
    if let Some(version) = root.attributes().find(|a| a.name() == "version") {
        metadata.text(Field::Format, &format!("OpenDocument {}", version.value()));
    }
    let Some(office_meta) = root
        .children()
        .find(|node| node.tag_name().name() == "meta")
    else {
        return Ok(metadata);
    };
    let mut keywords = Vec::new();
    for node in office_meta.children().filter(|n| n.is_element()) {
        let text = node_text(node);
        match node.tag_name().name() {
            "title" => metadata.text(Field::Title, &text),
            "subject" => metadata.text(Field::Subject, &text),
            "initial-creator" => metadata.text(Field::Author, &text),
            "creator" => metadata.text(Field::LastModifiedBy, &text),
            "keyword" => keywords.push(text),
            "description" => metadata.text(Field::Description, &text),
            "language" => metadata.text(Field::Language, &text),
            "creation-date" => metadata.date(Field::Created, &text),
            "date" => metadata.date(Field::Modified, &text),
            "generator" => metadata.text(Field::Application, &text),
            "editing-cycles" => metadata.text(Field::Revision, &text),
            "document-statistic" => {
                for attribute in node.attributes() {
                    let field = match attribute.name() {
                        "page-count" if slides => Field::Slides,
                        "page-count" => Field::Pages,
                        "word-count" => Field::Words,
                        "character-count" => Field::Characters,
                        "paragraph-count" => Field::Paragraphs,
                        _ => continue,
                    };
                    metadata.count(field, attribute.value());
                }
            }
            _ => {}
        }
    }
    metadata.list(Field::Keywords, keywords.iter().map(String::as_str));
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::formats::document::{Field, Value};

    const META: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-meta xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/" office:version="1.3">
 <office:meta>
  <meta:initial-creator>Ann</meta:initial-creator><dc:creator>Bob</dc:creator>
  <dc:title>Minutes</dc:title><meta:keyword>board</meta:keyword><meta:keyword>2024</meta:keyword>
  <meta:creation-date>2024-01-02T10:00:00.123456789</meta:creation-date>
  <dc:date>2024-02-03T11:00:00Z</dc:date><meta:editing-cycles>5</meta:editing-cycles>
  <meta:generator>LibreOffice/24.8</meta:generator>
  <meta:document-statistic meta:page-count="2" meta:word-count="300" meta:table-count="1"/>
 </office:meta>
</office:document-meta>"#;

    #[test]
    fn maps_meta_xml() {
        let metadata = parse(Some(META), false).unwrap();
        let text = |field| match metadata.get(field) {
            Some(Value::Text(text)) => text.as_str(),
            _ => "",
        };
        assert_eq!(text(Field::Format), "OpenDocument 1.3");
        assert_eq!(text(Field::Author), "Ann");
        assert_eq!(text(Field::LastModifiedBy), "Bob");
        assert_eq!(text(Field::Title), "Minutes");
        assert_eq!(text(Field::Keywords), "board; 2024");
        assert_eq!(text(Field::Revision), "5");
        assert_eq!(text(Field::Application), "LibreOffice/24.8");
        assert!(matches!(metadata.get(Field::Created), Some(Value::Time(_))));
        assert!(matches!(
            metadata.get(Field::Modified),
            Some(Value::Time(_))
        ));
        assert_eq!(metadata.get(Field::Pages), Some(&Value::Count(2)));
        assert_eq!(metadata.get(Field::Words), Some(&Value::Count(300)));
    }

    #[test]
    fn presentations_count_slides() {
        let metadata = parse(Some(META), true).unwrap();
        assert_eq!(metadata.get(Field::Slides), Some(&Value::Count(2)));
        assert_eq!(metadata.get(Field::Pages), None);
    }
}
