//! EPUB package document (OPF) metadata.

use std::io::{self, Read, Seek};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Field, Metadata, node_text, parse_xml, read_entry};

/// Follows `META-INF/container.xml` to the package document and reads it.
pub fn read<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    cancel: &AtomicBool,
) -> io::Result<Metadata> {
    let container = read_entry(archive, "META-INF/container.xml")?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "META-INF/container.xml is missing",
        )
    })?;
    let package = package_path(&container)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    let opf = read_entry(archive, &package)?.ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, format!("{package} is missing"))
    })?;
    parse(&opf, &package)
}

/// The first rootfile's `full-path` in `container.xml`.
fn package_path(container: &str) -> io::Result<String> {
    let document = parse_xml(container, "META-INF/container.xml")?;
    document
        .descendants()
        .find(|node| node.tag_name().name() == "rootfile")
        .and_then(|node| node.attribute("full-path"))
        .map(str::to_string)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "META-INF/container.xml names no package document",
            )
        })
}

/// Maps the OPF `<metadata>` element; `name` labels parse errors.
pub fn parse(opf: &str, name: &str) -> io::Result<Metadata> {
    let document = parse_xml(opf, name)?;
    let root = document.root_element();
    let mut metadata = Metadata::default();
    metadata.text(
        Field::Format,
        &match root.attribute("version") {
            Some(version) => format!("EPUB {version}"),
            None => "EPUB".into(),
        },
    );
    let Some(meta) = root
        .children()
        .find(|node| node.tag_name().name() == "metadata")
    else {
        return Ok(metadata);
    };
    let (mut authors, mut subjects) = (Vec::new(), Vec::new());
    for node in meta.children().filter(|n| n.is_element()) {
        let text = node_text(node);
        match node.tag_name().name() {
            "title" if metadata.get(Field::Title).is_none() => metadata.text(Field::Title, &text),
            "creator" => authors.push(text),
            "subject" => subjects.push(text),
            "description" => metadata.text(Field::Description, &text),
            "language" if metadata.get(Field::Language).is_none() => {
                metadata.text(Field::Language, &text)
            }
            "publisher" => metadata.text(Field::Publisher, &text),
            "date" if metadata.get(Field::Published).is_none() => {
                metadata.date(Field::Published, &text)
            }
            "meta" if node.attribute("property") == Some("dcterms:modified") => {
                metadata.date(Field::Modified, &text)
            }
            _ => {}
        }
    }
    metadata.list(Field::Author, authors.iter().map(String::as_str));
    metadata.list(Field::Keywords, subjects.iter().map(String::as_str));
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::{package_path, parse};
    use crate::formats::document::{Field, Value};

    #[test]
    fn finds_the_package_document() {
        let container = r#"<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
        assert_eq!(package_path(container).unwrap(), "OEBPS/content.opf");
        assert!(package_path("<container/>").is_err());
    }

    #[test]
    fn maps_dublin_core_metadata() {
        let opf = r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
 <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:title>Main title</dc:title><dc:title>Subtitle</dc:title>
  <dc:creator>Ann</dc:creator><dc:creator>Bob</dc:creator>
  <dc:subject>Fiction</dc:subject><dc:language>en</dc:language>
  <dc:publisher>Press</dc:publisher><dc:date>2020</dc:date>
  <meta property="dcterms:modified">2024-01-02T10:00:00Z</meta>
 </metadata>
</package>"#;
        let metadata = parse(opf, "content.opf").unwrap();
        let text = |field| match metadata.get(field) {
            Some(Value::Text(text)) => text.as_str(),
            _ => "",
        };
        assert_eq!(text(Field::Format), "EPUB 3.0");
        assert_eq!(text(Field::Title), "Main title");
        assert_eq!(text(Field::Author), "Ann; Bob");
        assert_eq!(text(Field::Keywords), "Fiction");
        assert_eq!(text(Field::Language), "en");
        assert_eq!(text(Field::Publisher), "Press");
        assert_eq!(text(Field::Published), "2020");
        assert!(matches!(
            metadata.get(Field::Modified),
            Some(Value::Time(_))
        ));
    }
}
