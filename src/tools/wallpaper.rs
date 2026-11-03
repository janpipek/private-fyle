//! The "Set as wallpaper" tool: desktop detection, the commands for each
//! desktop and the job that runs them.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{Action, Facts, Invocation, Job, Requirement, Tool, ToolContext, file_name};
use crate::icons::FileIcon;

/// How a desktop environment takes its wallpaper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// GNOME, Unity, Budgie, Pantheon: `org.gnome.desktop.background`.
    Gnome,
    /// `org.cinnamon.desktop.background`.
    Cinnamon,
    /// `org.mate.background`.
    Mate,
    /// `plasma-apply-wallpaperimage`.
    Kde,
    /// `xfconf-query` on every backdrop of `xfce4-desktop`.
    Xfce,
}

impl Backend {
    /// Picks the backend from the lowercased parts of `XDG_CURRENT_DESKTOP`
    /// (`ubuntu:GNOME` → `["ubuntu", "gnome"]`); the first recognised part wins.
    pub fn detect(desktops: &[String]) -> Option<Self> {
        desktops
            .iter()
            .find_map(|d| match d.to_lowercase().as_str() {
                "gnome" | "gnome-classic" | "unity" | "budgie" | "pantheon" => Some(Self::Gnome),
                "x-cinnamon" | "cinnamon" => Some(Self::Cinnamon),
                "mate" => Some(Self::Mate),
                "kde" => Some(Self::Kde),
                "xfce" | "x-xfce" => Some(Self::Xfce),
                _ => None,
            })
    }

    /// The program that does the work.
    pub fn program(self) -> &'static str {
        match self {
            Self::Gnome | Self::Cinnamon | Self::Mate => "gsettings",
            Self::Kde => "plasma-apply-wallpaperimage",
            Self::Xfce => "xfconf-query",
        }
    }
}

/// One program invocation of a wallpaper change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub args: Vec<String>,
    /// A failure is ignored (the dark key does not exist on old GNOME).
    pub optional: bool,
}

fn step(args: &[&str], value: &str, optional: bool) -> Step {
    let mut args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    args.push(value.to_string());
    Step { args, optional }
}

/// Arguments (without the program) that set `path` as the wallpaper. `xfce_props`
/// is the output of `xfconf-query -c xfce4-desktop -l`; only Xfce reads it.
pub fn steps(backend: Backend, path: &Path, xfce_props: &str) -> Vec<Step> {
    let uri = gvariant_string(&file_uri(path));
    match backend {
        Backend::Gnome => vec![
            step(
                &["set", "org.gnome.desktop.background", "picture-uri"],
                &uri,
                false,
            ),
            step(
                &["set", "org.gnome.desktop.background", "picture-uri-dark"],
                &uri,
                true,
            ),
        ],
        Backend::Cinnamon => vec![step(
            &["set", "org.cinnamon.desktop.background", "picture-uri"],
            &uri,
            false,
        )],
        Backend::Mate => vec![step(
            &["set", "org.mate.background", "picture-filename"],
            &gvariant_string(&path.to_string_lossy()),
            false,
        )],
        Backend::Kde => vec![Step {
            args: vec![path.to_string_lossy().into_owned()],
            optional: false,
        }],
        Backend::Xfce => xfce_props
            .lines()
            .map(str::trim)
            .filter(|p| p.starts_with("/backdrop/") && p.ends_with("/last-image"))
            .map(|prop| Step {
                args: ["-c", "xfce4-desktop", "-p", prop, "-s"]
                    .iter()
                    .map(|a| a.to_string())
                    .chain([path.to_string_lossy().into_owned()])
                    .collect(),
                optional: false,
            })
            .collect(),
    }
}

/// `file://` URI with everything but unreserved characters and `/`
/// percent-encoded byte by byte (so non-UTF-8 names work too).
pub fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                uri.push(byte as char)
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

/// Quotes `text` as a GVariant string so `gsettings set` never reinterprets it.
fn gvariant_string(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// Sets the selected image as the desktop wallpaper.
pub struct SetWallpaper {
    backend: Option<Backend>,
    /// Lowercased `XDG_CURRENT_DESKTOP` parts, for the explanation.
    desktops: Vec<String>,
}

impl SetWallpaper {
    pub fn new(desktops: Vec<String>) -> Self {
        Self {
            backend: Backend::detect(&desktops),
            desktops,
        }
    }
}

impl Tool for SetWallpaper {
    fn id(&self) -> &str {
        "image.wallpaper"
    }

    fn group(&self) -> &str {
        "Image"
    }

    fn label(&self) -> &str {
        "Set as desktop wallpaper"
    }

    fn applies(&self, ctx: &ToolContext, _: &Facts) -> bool {
        matches!(ctx.targets.as_slice(), [t] if t.kind() == FileIcon::Image)
    }

    /// An unsupported desktop is reported as a requirement that is never met,
    /// so the offer is shown disabled with the explanation as its hint.
    fn requires(&self) -> Vec<Requirement> {
        let requirement = match self.backend {
            Some(backend) => Requirement::parse(backend.program()),
            None => {
                let detected = if self.desktops.is_empty() {
                    "unknown desktop".to_string()
                } else {
                    self.desktops.join(":")
                };
                Requirement::parse(&format!(
                    "fyle-unsupported-desktop (GNOME, KDE, Xfce, Cinnamon or MATE; \
                     detected {detected})"
                ))
            }
        };
        vec![requirement.expect("the requirement spec is well formed")]
    }

    fn plan(&self, inv: &Invocation) -> Result<Action, String> {
        let backend = self.backend.ok_or("Unsupported desktop")?;
        let target = inv.ctx.targets.first().ok_or("No image selected")?;
        let program = inv
            .programs
            .get(backend.program())
            .ok_or_else(|| format!("{} not found", backend.program()))?
            .clone();
        Ok(Action::Native(Box::new(WallpaperJob {
            backend,
            program,
            image: target.path.clone(),
        })))
    }
}

/// Runs the desktop's command(s) for one image.
pub struct WallpaperJob {
    pub backend: Backend,
    pub program: PathBuf,
    pub image: PathBuf,
}

impl WallpaperJob {
    fn run_step(&self, step: &Step) -> Result<(), String> {
        let output = Command::new(&self.program)
            .args(&step.args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("{}: {e}", self.backend.program()))?;
        if output.status.success() || step.optional {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let last = stderr.lines().rev().find(|l| !l.trim().is_empty());
        Err(format!(
            "{} failed ({}){}",
            self.backend.program(),
            output.status,
            last.map(|l| format!(": {l}")).unwrap_or_default()
        ))
    }

    fn xfce_properties(&self) -> Result<String, String> {
        let output = Command::new(&self.program)
            .args(["-c", "xfce4-desktop", "-l"])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("xfconf-query: {e}"))?;
        if !output.status.success() {
            return Err(format!("xfconf-query failed ({})", output.status));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

impl Job for WallpaperJob {
    fn describe(&self) -> String {
        format!(
            "Set {} as the {:?} desktop wallpaper",
            self.image.display(),
            self.backend
        )
    }

    fn run(self: Box<Self>) -> Result<String, String> {
        let shown = self.image.display().to_string();
        let props = if self.backend == Backend::Xfce {
            self.xfce_properties()
                .map_err(|e| format!("{shown}: {e}"))?
        } else {
            String::new()
        };
        let steps = steps(self.backend, &self.image, &props);
        if steps.is_empty() {
            return Err(format!("{shown}: no Xfce desktop backdrop is configured"));
        }
        for step in &steps {
            self.run_step(step).map_err(|e| format!("{shown}: {e}"))?;
        }
        Ok(format!("Wallpaper set to {}", file_name(&self.image)))
    }

    fn refresh(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Backend, SetWallpaper, Step, file_uri, steps};
    use crate::tools::{Facts, Target, Tool, ToolContext};

    fn desktops(value: &str) -> Vec<String> {
        value.split(':').map(str::to_lowercase).collect()
    }

    #[test]
    fn detects_desktops() {
        let detect = |v: &str| Backend::detect(&desktops(v));
        assert_eq!(detect("ubuntu:GNOME"), Some(Backend::Gnome));
        assert_eq!(detect("Unity"), Some(Backend::Gnome));
        assert_eq!(detect("Budgie:GNOME"), Some(Backend::Gnome));
        assert_eq!(detect("KDE"), Some(Backend::Kde));
        assert_eq!(detect("XFCE"), Some(Backend::Xfce));
        assert_eq!(detect("X-Cinnamon"), Some(Backend::Cinnamon));
        assert_eq!(detect("MATE"), Some(Backend::Mate));
        assert_eq!(detect("sway"), None);
        assert_eq!(Backend::detect(&[]), None);
    }

    #[test]
    fn file_uri_encodes_unsafe_bytes() {
        assert_eq!(
            file_uri(Path::new("/home/a b/ü'x#.png")),
            "file:///home/a%20b/%C3%BC%27x%23.png"
        );
    }

    #[test]
    fn gnome_sets_light_and_optional_dark_keys() {
        let got = steps(Backend::Gnome, Path::new("/p/a b.png"), "");
        let uri = "'file:///p/a%20b.png'".to_string();
        assert_eq!(
            got,
            [
                Step {
                    args: ["set", "org.gnome.desktop.background", "picture-uri"]
                        .map(String::from)
                        .into_iter()
                        .chain([uri.clone()])
                        .collect(),
                    optional: false
                },
                Step {
                    args: ["set", "org.gnome.desktop.background", "picture-uri-dark"]
                        .map(String::from)
                        .into_iter()
                        .chain([uri])
                        .collect(),
                    optional: true
                },
            ]
        );
    }

    #[test]
    fn mate_cinnamon_and_kde_arguments() {
        let path = Path::new("/p/it's.png");
        assert_eq!(
            steps(Backend::Mate, path, "")[0].args,
            [
                "set",
                "org.mate.background",
                "picture-filename",
                "'/p/it\\'s.png'"
            ]
        );
        assert_eq!(
            steps(Backend::Cinnamon, path, "")[0].args[..3],
            ["set", "org.cinnamon.desktop.background", "picture-uri"]
        );
        assert_eq!(steps(Backend::Kde, path, "")[0].args, ["/p/it's.png"]);
    }

    #[test]
    fn xfce_sets_every_last_image_property() {
        let listing = "/backdrop/screen0/monitoreDP-1/workspace0/last-image\n\
                       /backdrop/screen0/monitoreDP-1/workspace0/image-style\n\
                       /backdrop/screen0/monitorHDMI-1/workspace0/last-image\n";
        let got = steps(Backend::Xfce, Path::new("/p/a.png"), listing);
        assert_eq!(got.len(), 2);
        assert_eq!(
            got[1].args,
            [
                "-c",
                "xfce4-desktop",
                "-p",
                "/backdrop/screen0/monitorHDMI-1/workspace0/last-image",
                "-s",
                "/p/a.png"
            ]
        );
        assert!(steps(Backend::Xfce, Path::new("/p/a.png"), "").is_empty());
    }

    #[test]
    fn applies_to_one_image_and_explains_unsupported_desktops() {
        let ctx = |names: &[&str]| ToolContext {
            dir: "/d".into(),
            targets: names
                .iter()
                .map(|n| Target::new(format!("/d/{n}"), false))
                .collect(),
            other_dir: None,
        };
        let tool = SetWallpaper::new(desktops("sway"));
        let facts = Facts::default();
        assert!(tool.applies(&ctx(&["a.png"]), &facts));
        assert!(!tool.applies(&ctx(&["a.png", "b.png"]), &facts));
        assert!(!tool.applies(&ctx(&["a.txt"]), &facts));
        assert!(!tool.applies(&ctx(&[]), &facts));
        assert!(tool.requires()[0].hint.contains("detected sway"));
        assert!(
            SetWallpaper::new(vec![]).requires()[0]
                .hint
                .contains("unknown desktop")
        );
        assert_eq!(
            SetWallpaper::new(desktops("KDE")).requires()[0].alias,
            "plasma-apply-wallpaperimage"
        );
    }
}
