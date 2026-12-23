//! PDF document information read with Poppler's `pdfinfo`.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{Field, Metadata};

/// Longest `pdfinfo` run before it is killed.
const TIMEOUT: Duration = Duration::from_secs(10);
/// Most `pdfinfo` output read; the document information is a few lines.
const MAX_OUTPUT: u64 = 256 * 1024;

/// Runs `pdfinfo -isodates` (cancellable, with a timeout) and parses its output.
pub fn read(path: &Path, cancel: &AtomicBool) -> io::Result<Metadata> {
    let mut child = Command::new("pdfinfo")
        .arg("-isodates")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    let output = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.take(MAX_OUTPUT).read_to_string(&mut text);
        text
    });
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.take(4096).read_to_string(&mut text);
        text
    });
    let started = Instant::now();
    let status = loop {
        if cancel.load(Ordering::Relaxed) || started.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if cancel.load(Ordering::Relaxed) {
                io::Error::new(io::ErrorKind::Interrupted, "cancelled")
            } else {
                io::Error::new(io::ErrorKind::TimedOut, "pdfinfo took too long")
            });
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let text = output.join().unwrap_or_default();
    let message = errors.join().unwrap_or_default();
    if !status.success() {
        let message = message.lines().last().unwrap_or("").trim();
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            if message.is_empty() {
                "pdfinfo failed"
            } else {
                message
            },
        ));
    }
    Ok(parse(&text))
}

/// Maps the `Key: value` lines of `pdfinfo` output to metadata.
pub fn parse(text: &str) -> Metadata {
    let mut metadata = Metadata::default();
    metadata.text(Field::Format, "PDF");
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key {
            "Title" => metadata.text(Field::Title, value),
            "Subject" => metadata.text(Field::Subject, value),
            "Keywords" => metadata.text(Field::Keywords, value),
            "Author" => metadata.text(Field::Author, value),
            "Creator" => metadata.text(Field::Application, value),
            "Producer" => metadata.text(Field::Producer, value),
            "CreationDate" => metadata.date(Field::Created, value),
            "ModDate" => metadata.date(Field::Modified, value),
            "Pages" => metadata.count(Field::Pages, value),
            "PDF version" => metadata.text(Field::Format, &format!("PDF {}", value.trim())),
            "Encrypted" => {
                let value = value.trim();
                let mut chars = value.chars();
                if let Some(first) = chars.next() {
                    let capitalized: String = first.to_uppercase().chain(chars).collect();
                    metadata.text(Field::Encrypted, &capitalized);
                }
            }
            _ => {}
        }
    }
    metadata
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::formats::document::{Field, Value};

    #[test]
    fn maps_pdfinfo_output() {
        let text = "Title:           Quarterly Report\nSubject:         Finance\n\
                    Keywords:        q3, revenue\nAuthor:          Jana Nováková\n\
                    Creator:         Writer\nProducer:        LibreOffice 24.8\n\
                    CreationDate:    2024-01-02T10:00:00+01\nModDate:         2024-03-05T12:00:00Z\n\
                    Tagged:          no\nPages:           12\n\
                    Encrypted:       yes (print:yes copy:no)\nPage size:       595 x 842 pts (A4)\n\
                    PDF version:     1.7\n";
        let metadata = parse(text).finish();
        let text = |field| match metadata.get(field) {
            Some(Value::Text(text)) => text.as_str(),
            _ => "",
        };
        assert_eq!(text(Field::Format), "PDF 1.7");
        assert_eq!(text(Field::Title), "Quarterly Report");
        assert_eq!(text(Field::Author), "Jana Nováková");
        assert_eq!(text(Field::Keywords), "q3, revenue");
        assert_eq!(text(Field::Application), "Writer");
        assert_eq!(text(Field::Producer), "LibreOffice 24.8");
        assert_eq!(text(Field::Encrypted), "Yes (print:yes copy:no)");
        assert!(matches!(metadata.get(Field::Created), Some(Value::Time(_))));
        assert!(matches!(
            metadata.get(Field::Modified),
            Some(Value::Time(_))
        ));
        assert_eq!(metadata.get(Field::Pages), Some(&Value::Count(12)));
    }

    #[test]
    fn empty_values_are_left_out() {
        let metadata = parse("Title:           \nAuthor:\nPages:           x\n");
        assert_eq!(metadata.fields.len(), 1, "only the format");
    }
}
