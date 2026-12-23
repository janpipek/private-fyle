//! Document metadata (PDF, Office, OpenDocument, EPUB) mapped to one Properties group.

use std::io;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::formats::document::{self, Field, Format, Metadata, Value};
use crate::properties::{
    GroupId, GroupStatus, Probe, PropertyField, PropertyGroup, PropertyProvider, PropertyValue,
};

/// Document metadata provider for the Properties registry.
pub struct Provider;

impl PropertyProvider for Provider {
    fn id(&self) -> &'static str {
        "document"
    }

    fn matches(&self, probe: &Probe) -> bool {
        probe.is_file && document::candidate(&probe.ext).is_some()
    }

    fn read(&self, probe: &Probe, cancel: &Arc<AtomicBool>) -> io::Result<Vec<PropertyGroup>> {
        let format = document::candidate(&probe.ext)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a document format"))?;
        match document::read(&probe.path, format, cancel) {
            Ok(metadata) => Ok(vec![group(metadata)]),
            Err(error) if error.kind() == io::ErrorKind::NotFound && format == Format::Pdf => {
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "PDF details need pdfinfo from poppler (e.g. dnf install poppler-utils, \
                     apt install poppler-utils)",
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Err(error),
            Err(error) => Err(io::Error::new(
                error.kind(),
                format!("{}: {error}", probe.path.display()),
            )),
        }
    }
}

/// Descriptive fields first, statistics in a nested group.
fn group(metadata: Metadata) -> PropertyGroup {
    let (statistics, fields): (Vec<_>, Vec<_>) = metadata
        .fields
        .into_iter()
        .partition(|(field, _)| field.is_statistic());
    PropertyGroup {
        id: GroupId("document".into()),
        status: if metadata.truncated {
            GroupStatus::Truncated {
                reason: "Values limited to 4,096 characters and lists to 64 items".into(),
            }
        } else {
            GroupStatus::Available
        },
        fields: fields.into_iter().map(field).collect(),
        groups: if statistics.is_empty() {
            Vec::new()
        } else {
            vec![PropertyGroup {
                id: GroupId("statistics".into()),
                status: GroupStatus::Available,
                fields: statistics.into_iter().map(field).collect(),
                groups: Vec::new(),
                tables: Vec::new(),
            }]
        },
        tables: Vec::new(),
    }
}

fn field((field, value): (Field, Value)) -> PropertyField {
    PropertyField {
        id: field.id().into(),
        value: match value {
            Value::Text(text) => PropertyValue::Text(text),
            Value::Count(count) => PropertyValue::Unsigned(count),
            Value::Time(time) => PropertyValue::Time(time),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::group;
    use crate::formats::document::{Field, Metadata, Value};
    use crate::properties::{GroupStatus, PropertyValue};

    #[test]
    fn statistics_form_a_nested_group() {
        let result = group(Metadata {
            fields: vec![
                (Field::Title, Value::Text("Plan".into())),
                (Field::Pages, Value::Count(3)),
            ],
            truncated: false,
        });
        assert_eq!(result.id.0, "document");
        assert_eq!(result.status, GroupStatus::Available);
        assert_eq!(result.fields.len(), 1);
        assert_eq!(result.fields[0].id, "title");
        assert_eq!(result.groups[0].id.0, "statistics");
        assert_eq!(result.groups[0].fields[0].value, PropertyValue::Unsigned(3));
    }

    #[test]
    fn truncation_is_visible_and_empty_statistics_are_omitted() {
        let result = group(Metadata {
            fields: vec![(Field::Format, Value::Text("PDF".into()))],
            truncated: true,
        });
        assert!(matches!(result.status, GroupStatus::Truncated { .. }));
        assert!(result.groups.is_empty());
    }
}
