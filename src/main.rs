// Release builds on Windows should not open a console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// The Linux association modules stay compiled on Windows for their model tests.
#[cfg_attr(windows, allow(dead_code))]
mod apps;
mod archive;
mod bookmarks;
mod breadcrumbs;
pub mod column_filter;
mod columns;
mod commander;
mod conflict_view;
mod context_menu;
mod copy_path;
/// Pure contracts for file, metadata and contextual data providers.
pub mod data_providers;
#[cfg_attr(windows, allow(dead_code))]
mod desktop;
mod dirsize;
mod editor;
mod editor_view;
mod entry;
/// Static package manifests for provider extensions.
pub mod extensions;
mod formats;
mod fs_ops;
mod git_status;
mod glyphs;
mod grid;
mod icon_view;
mod icons;
mod image_zoom_view;
#[cfg_attr(windows, allow(dead_code))]
mod ini;
mod inspector_view;
mod jobs;
mod keymap;
mod link_badge;
mod links;
mod listing;
mod location;
mod location_codec;
mod location_view;
mod menu_bar;
mod menus;
#[cfg_attr(windows, allow(dead_code))]
mod mime;
#[cfg_attr(windows, allow(dead_code))]
mod mimeapps;
mod model;
mod navigation;
mod notebook_view;
mod openers;
mod palette;
mod palette_view;
mod panel;
mod panels;
mod pdf_layout;
mod places;
mod presentation_view;
mod preview;
mod preview_open;
/// Validated static display scenes for extension viewers.
pub mod preview_scene;
mod preview_scene_view;
mod preview_view;
mod preview_wheel;
pub mod properties;
mod properties_view;
mod raw_preview;
mod recognition;
mod remote;
mod remote_labels;
mod rename;
mod search;
mod settings;
mod svg_raster;
mod terminal;
mod theme_picker;
mod themes;
mod thumb_queue;
mod thumbnails;
mod tools;
mod tools_view;
mod transfer;
mod view_zoom;
mod window_chrome_view;
#[cfg(windows)]
mod windows_apps;
pub mod workspace;
mod xattr;
#[cfg_attr(windows, allow(dead_code))]
mod xdg;
mod zoom;

use std::path::PathBuf;

use gpui_kit::*;

use commander::Commander;
use themes::ThemeChoice;

fn main() {
    extensions::run_worker_if_requested();
    let (settings, settings_error) = settings::persistence::load();
    let config_directory =
        settings::persistence::path().and_then(|path| path.parent().map(PathBuf::from));
    let mut prepared_extensions =
        extensions::catalog::prepare(config_directory.as_deref(), &settings.extensions.enabled);
    let git = data_providers::git::Service::new();
    prepared_extensions.properties.register_git(git.clone());
    let mut preview_registry = preview::Registry::with_defaults();
    preview_registry.register_extensions(prepared_extensions.viewers);
    let registries = std::sync::Arc::new(commander::ProviderRegistries {
        columns: std::sync::Arc::new(prepared_extensions.catalog),
        git,
        properties: std::sync::Arc::new(prepared_extensions.properties),
        preview: std::sync::Arc::new(preview_registry),
    });
    let git_service = registries.git.clone();
    let supervisor = prepared_extensions.supervisor;
    let extension_diagnostics = prepared_extensions.diagnostics;

    // Command-line directories override the configured ones.
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let left = args
        .next()
        .or_else(|| settings.panels.left.clone())
        .unwrap_or_else(|| cwd.clone());
    let right = args
        .next()
        .or_else(|| settings.panels.right.clone())
        .or_else(std::env::home_dir)
        .unwrap_or_else(|| cwd.clone());
    // Breadcrumbs, history and Go to need absolute paths ("fyle src" → /…/src).
    // `absolute` preserves the user's symlink and `..` spelling; canonicalize
    // here would change the location identity before the panel lists it.
    let [left, right] = [left, right].map(|path| {
        if location::is_remote(&path) {
            return path;
        }
        std::path::absolute(&path).unwrap_or_else(|_| {
            if path.is_absolute() {
                path
            } else {
                cwd.join(path)
            }
        })
    });

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_global(window_chrome_view::StartupCustomTitlebar(
                settings.window.custom_titlebar,
            ));
            commander::bind_keys(cx);
            editor_view::bind_keys(cx);
            panel::bind_keys(cx);
            icon_view::bind_keys(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let size = size(px(settings.window.width), px(settings.window.height));
            let bounds = Bounds::centered(None, size, cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..window_chrome_view::window_options("Fyle".into(), cx)
            };
            let mut errors: Vec<String> = settings_error.into_iter().collect();
            errors.extend(
                extension_diagnostics
                    .into_iter()
                    .map(|diagnostic| match diagnostic {
                        extensions::catalog::StartupDiagnostic::Package(diagnostic) => {
                            format!("{}: {}", diagnostic.path.display(), diagnostic.error)
                        }
                        extensions::catalog::StartupDiagnostic::Operation { path, error } => {
                            format!("{}: {}", path.display(), error)
                        }
                        extensions::catalog::StartupDiagnostic::ConfigDirectoryUnavailable(
                            package,
                        ) => {
                            format!(
                                "extensions/{}: no configuration directory is available",
                                package.as_str()
                            )
                        }
                    }),
            );
            if let Err(keymap_errors) = commander::validate_user_keys(&settings.keymap, cx) {
                errors.extend(keymap_errors);
            }
            errors.extend(themes::register_all(cx));
            gpui_kit::open_window(options, cx, |window, cx| {
                let choice = ThemeChoice::parse(&settings.theme);
                if let Err(e) = themes::apply(&choice, window, cx) {
                    errors.push(e);
                }
                let error = (!errors.is_empty()).then(|| errors.join("; "));
                let commander = cx.new(|cx| {
                    Commander::new(
                        [left, right],
                        &settings,
                        error,
                        registries.clone(),
                        window,
                        cx,
                    )
                });
                commander.update(cx, |commander, cx| commander.init(window, cx));
                errors.extend(commander::bind_user_keys(&settings.keymap, cx));
                commander
            })
            .expect("failed to open window");
            cx.activate(true);
        });
    git_service.shutdown();
    if let Some(supervisor) = supervisor
        && let Err(error) = supervisor.shutdown()
    {
        eprintln!("extension worker shutdown failed: {error}");
    }
}
