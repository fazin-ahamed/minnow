#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod add;
mod bencode;
mod connections;
mod engine;
mod inspector;
#[cfg(target_os = "linux")]
mod mptcp;
mod network;
mod traffic;
mod ui;

use adw::gtk::{gio, glib};
use adw::prelude::*;

fn main() -> glib::ExitCode {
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
    let app = adw::Application::builder()
        .application_id("io.github.minnow.Torrents")
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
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
    let worker = runtime.spawn(engine::run(receiver, events, data));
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
            let _ = tx.try_send(engine::Command::Review(ui::source(file)));
        }
    });
    let code = app.run();
    let _ = commands.try_send(engine::Command::Stop);
    if let Err(err) = runtime.block_on(worker) {
        eprintln!("Transfer worker stopped: {err}");
    }
    code
}
