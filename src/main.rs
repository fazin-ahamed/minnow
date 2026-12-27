#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod add;
mod bencode;
mod connections;
mod engine;
mod fish;
mod flow;
mod inspector;
mod kit;
#[cfg(target_os = "linux")]
mod mptcp;
mod nav;
mod network;
mod traffic;
mod ui;

use adw::gtk::{gio, glib};
use adw::prelude::*;

// The Linux launcher sets these paths before starting the dynamic loader.
#[cfg(any(windows, target_os = "macos"))]
fn bundled_resources() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(root) = exe.parent().and_then(std::path::Path::parent) else {
        return;
    };
    #[cfg(windows)]
    let share = root.join("share");
    #[cfg(target_os = "macos")]
    let share = root.join("Resources/share");
    let schemas = share.join("glib-2.0/schemas");
    if schemas.join("gschemas.compiled").is_file() {
        // SAFETY: called once on entry to main, before GTK or worker threads.
        unsafe {
            std::env::set_var("GSETTINGS_SCHEMA_DIR", schemas);
            std::env::set_var("XDG_DATA_DIRS", share);
        }
    }
}

fn bundled_fonts_available(window: &adw::gtk::Window) -> bool {
    let Some(map) = window.pango_context().font_map() else {
        return false;
    };
    for family in ["Funnel Sans", "Funnel Display"] {
        if pango::prelude::FontMapExt::family(&map, family).is_none() {
            eprintln!("Missing bundled font family: {family}");
            return false;
        }
    }
    true
}

fn main() -> glib::ExitCode {
    #[cfg(any(windows, target_os = "macos"))]
    bundled_resources();
    let args: Vec<_> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--inspect") {
        return match args
            .get(2)
            .ok_or_else(|| anyhow::anyhow!("Expected a .torrent file"))
            .and_then(|p| engine::inspect_file(p.as_ref()))
        {
            Ok(preview) => {
                println!("{}  ·  {}", preview.name, preview.hash);
                for f in preview.files {
                    println!("{}  {} bytes", f.name, f.size);
                }
                glib::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e:#}");
                glib::ExitCode::FAILURE
            }
        };
    }
    let check = args.get(1).is_some_and(|arg| arg == "--check-install");
    let app = adw::Application::builder()
        .application_id("io.github.minnow.Torrents")
        .flags(if check {
            gio::ApplicationFlags::NON_UNIQUE
        } else {
            gio::ApplicationFlags::HANDLES_OPEN
        })
        .build();
    let (commands, receiver) = async_channel::unbounded();
    let (events, inbox) = async_channel::unbounded();
    let data = glib::user_data_dir().join("minnow");
    let downloads = glib::user_special_dir(glib::UserDirectory::Downloads)
        .unwrap_or_else(|| glib::home_dir().join("Downloads"));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("Cannot start transfer workers");
    // Package verification must never restore a user's torrents.
    let worker = (!check).then(|| runtime.spawn(engine::run(receiver, events, data)));
    let tx = commands.clone();
    app.connect_startup(move |app| ui::build(app, tx.clone(), inbox.clone(), downloads.clone()));
    app.connect_activate(|app| {
        if let Some(window) = app.windows().first() {
            window.present();
        }
    });
    let tx = commands.clone();
    app.connect_open(move |app, files, _| {
        app.activate();
        if let Some(file) = files.first() {
            let _ = tx.try_send(engine::Command::Review(kit::source(file)));
        }
    });
    if check {
        let ready = std::rc::Rc::new(std::cell::Cell::new(false));
        let result = ready.clone();
        app.connect_activate(move |app| {
            let app = app.clone();
            let result = result.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
                result.set(
                    app.windows().iter().any(|w| {
                        w.is_mapped()
                            && bundled_fonts_available(w)
                            && adw::gtk::IconTheme::for_display(
                                &adw::gtk::prelude::WidgetExt::display(w),
                            )
                            .has_icon("network-wired-symbolic")
                    }) && gio::SettingsSchemaSource::default().is_some_and(|s| {
                        s.lookup("org.gtk.gtk4.Settings.FileChooser", true)
                            .is_some()
                    }),
                );
                app.quit();
            });
        });
        let code = app.run_with_args(&["minnow"]);
        return if ready.get() {
            code
        } else {
            glib::ExitCode::FAILURE
        };
    }
    let code = app.run();
    let _ = commands.try_send(engine::Command::Stop);
    if let Some(worker) = worker
        && let Err(err) = runtime.block_on(worker)
    {
        eprintln!("Transfer worker stopped: {err}");
    }
    code
}
