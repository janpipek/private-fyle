//! PDF metadata, page sizes and on-demand page rendering through Poppler.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::{Content, Previewer, Probe};

/// Loads PDF metadata and supports on-demand page rendering through Poppler.
pub struct PdfPreviewer;

impl Previewer for PdfPreviewer {
    fn name(&self) -> &'static str {
        "PDF"
    }

    fn matches(&self, probe: &Probe) -> bool {
        !probe.is_dir && (probe.ext == "pdf" || probe.head.starts_with(b"%PDF-"))
    }

    fn load(&self, probe: &Probe) -> io::Result<Content> {
        // Check the renderer here so systems without Poppler keep the useful
        // installation hint instead of showing a page-load error later.
        match Command::new("pdftoppm").arg("-v").output() {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Content::Text {
                    text: "PDF preview needs pdftoppm from poppler (e.g. dnf install \
                           poppler-utils, apt install poppler-utils)."
                        .into(),
                    language: None,
                    truncated: false,
                });
            }
            Err(e) => return Err(e),
        }
        let metadata = Command::new("pdfinfo")
            .arg(&probe.path)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| parse_info(&String::from_utf8_lossy(&output.stdout)))
            .unwrap_or_default();
        let pages = page_count(&metadata).unwrap_or(1);
        let sizes = page_sizes(&probe.path, pages);
        Ok(Content::Pdf {
            path: probe.path.clone(),
            pages,
            sizes,
            metadata,
        })
    }
}

/// Number of pages reported by `pdfinfo`, when present and valid.
fn page_count(metadata: &[(String, String)]) -> Option<usize> {
    metadata
        .iter()
        .find(|(key, _)| key == "Pages")?
        .1
        .parse()
        .ok()
        .filter(|pages| *pages > 0)
}

/// Most pages whose sizes are read up front; later pages reuse the last one.
const SIZED_PAGES: usize = 5000;

/// Page sizes in points (rotation applied) for every page, padded to `pages`.
/// Falls back to A4 when `pdfinfo` gives nothing usable.
fn page_sizes(pdf: &Path, pages: usize) -> Vec<(f32, f32)> {
    let read = pages.min(SIZED_PAGES);
    let mut sizes = Command::new("pdfinfo")
        .args(["-f", "1", "-l", &read.to_string()])
        .arg(pdf)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| parse_page_sizes(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_default();
    let last = sizes.last().copied().unwrap_or((595.0, 842.0));
    sizes.resize(pages, last);
    sizes
}

/// Parses the `Page N size:` and `Page N rot:` lines of `pdfinfo -f -l`.
fn parse_page_sizes(text: &str) -> Vec<(f32, f32)> {
    let mut sizes: Vec<(f32, f32)> = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("Page") else {
            continue;
        };
        let mut words = rest.split_whitespace();
        let (Some(number), Some(what)) = (words.next(), words.next()) else {
            continue;
        };
        let Ok(number) = number.parse::<usize>() else {
            continue;
        };
        if number == 0 || number > SIZED_PAGES {
            continue;
        }
        match what {
            "size:" => {
                let width = words.next().and_then(|w| w.parse::<f32>().ok());
                let height = words.nth(1).and_then(|h| h.parse::<f32>().ok());
                if let (Some(w), Some(h)) = (width, height)
                    && w > 0.0
                    && h > 0.0
                {
                    sizes.resize(number.max(sizes.len()), (w, h));
                    sizes[number - 1] = (w, h);
                }
            }
            "rot:" => {
                let rotated = words
                    .next()
                    .and_then(|r| r.parse::<i32>().ok())
                    .is_some_and(|r| r.rem_euclid(180) == 90);
                if rotated && let Some(size) = sizes.get_mut(number - 1) {
                    *size = (size.1, size.0);
                }
            }
            _ => {}
        }
    }
    sizes
}

/// One rendered page as premultiplied BGRA pixels, ready for GPUI.
pub struct PageImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Renders page `page` (one based) `width` pixels wide into memory.
///
/// The `pdftoppm` process is killed soon after `cancel` is set, so pages
/// scrolled out of reach stop costing CPU.
pub fn render_page_image(
    pdf: &Path,
    page: usize,
    width: u32,
    cancel: &AtomicBool,
) -> io::Result<PageImage> {
    if page == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "PDF page numbers start at 1",
        ));
    }
    let mut child = Command::new("pdftoppm")
        .args([
            "-singlefile",
            "-f",
            &page.to_string(),
            "-l",
            &page.to_string(),
            "-scale-to-x",
            &width.to_string(),
            "-scale-to-y",
            "-1",
        ])
        .arg(pdf)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let pixels = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(8));
    };
    let bytes = pixels
        .join()
        .map_err(|_| io::Error::other("pdftoppm reader panicked"))??;
    let message = errors.join().unwrap_or_default();
    if !status.success() {
        let message = message.trim();
        return Err(io::Error::other(if message.is_empty() {
            "pdftoppm failed"
        } else {
            message
        }));
    }
    parse_ppm(&bytes)
}

/// Decodes a binary PPM (`P6`, 8 bit) into BGRA pixels.
fn parse_ppm(bytes: &[u8]) -> io::Result<PageImage> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "unexpected pdftoppm output");
    let mut at = 0;
    let mut token = || -> Option<&[u8]> {
        while bytes.get(at)?.is_ascii_whitespace() {
            at += 1;
        }
        let start = at;
        while !bytes.get(at)?.is_ascii_whitespace() {
            at += 1;
        }
        let word = &bytes[start..at];
        at += 1;
        Some(word)
    };
    let number =
        |word: Option<&[u8]>| -> Option<u32> { std::str::from_utf8(word?).ok()?.parse().ok() };
    if token() != Some(b"P6") {
        return Err(bad());
    }
    let width = number(token()).ok_or_else(bad)?;
    let height = number(token()).ok_or_else(bad)?;
    if number(token()) != Some(255) || width == 0 || height == 0 {
        return Err(bad());
    }
    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(3))
        .ok_or_else(bad)?;
    let rgb = bytes.get(at..at + len).ok_or_else(bad)?;
    let mut bgra = Vec::with_capacity(len / 3 * 4);
    for pixel in rgb.as_chunks::<3>().0 {
        bgra.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
    }
    Ok(PageImage {
        width,
        height,
        bgra,
    })
}

/// The interesting lines of `pdfinfo` output.
fn parse_info(text: &str) -> Vec<(String, String)> {
    const KEYS: &[&str] = &[
        "Title",
        "Author",
        "Creator",
        "Producer",
        "CreationDate",
        "Pages",
        "Page size",
    ];
    let mut info: Vec<(String, String)> = text
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            let value = value.trim();
            (KEYS.contains(&key) && !value.is_empty()).then(|| (key.to_string(), value.to_string()))
        })
        .collect();
    info.sort_by_key(|(key, _)| KEYS.iter().position(|k| k == key));
    info
}

#[cfg(test)]
mod tests {
    use super::{PdfPreviewer, page_count, parse_info, parse_page_sizes, parse_ppm};
    use crate::preview::{Previewer, Probe};
    use std::path::PathBuf;

    #[test]
    fn parses_pdfinfo_and_page_count() {
        let text = "Producer:        LibreOffice 7.6\nTagged:          no\n\
                    Pages:           3\nTitle:           Report\nAuthor:          \n\
                    Page size:       595 x 842 pts (A4)\n";
        let info = parse_info(text);
        assert_eq!(page_count(&info), Some(3));
        assert_eq!(
            info,
            [
                ("Title".to_string(), "Report".to_string()),
                ("Producer".to_string(), "LibreOffice 7.6".to_string()),
                ("Pages".to_string(), "3".to_string()),
                ("Page size".to_string(), "595 x 842 pts (A4)".to_string()),
            ]
        );
    }

    #[test]
    fn invalid_page_counts_are_ignored() {
        for value in ["0", "many", ""] {
            assert_eq!(page_count(&[("Pages".into(), value.into())]), None);
        }
        assert_eq!(page_count(&[]), None);
    }

    #[test]
    fn matches_by_extension_or_magic() {
        let probe = |ext: &str, head: &[u8]| Probe {
            path: PathBuf::new(),
            name: String::new(),
            ext: ext.into(),
            is_dir: false,
            is_file: true,
            size: 0,
            head: head.to_vec(),
        };
        assert!(PdfPreviewer.matches(&probe("pdf", b"")));
        assert!(PdfPreviewer.matches(&probe("", b"%PDF-1.7\n")));
        assert!(!PdfPreviewer.matches(&probe("txt", b"hello")));
    }

    #[test]
    fn page_sizes_apply_rotation_and_fractions() {
        let text = "Pages:           3\nPage    1 size: 595.276 x 841.89 pts (A4)\n\
                    Page    1 rot:  0\nPage    2 size: 200 x 100 pts\nPage    2 rot:  90\n\
                    Page    3 size: nonsense\n";
        assert_eq!(parse_page_sizes(text), [(595.276, 841.89), (100.0, 200.0)]);
        assert!(parse_page_sizes("").is_empty());
    }

    #[test]
    fn ppm_becomes_opaque_bgra() {
        let mut ppm = b"P6\n2 1\n255\n".to_vec();
        ppm.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
        let image = parse_ppm(&ppm).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.bgra, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn malformed_ppm_is_rejected() {
        for bytes in [
            &b""[..],
            b"P5\n1 1\n255\nx",
            b"P6\n2 2\n255\nabc",
            b"P6\n0 1\n255\n",
        ] {
            assert!(parse_ppm(bytes).is_err());
        }
    }
}
