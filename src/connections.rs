use crate::{
    engine::Command,
    network::MultipathStats as Stats,
    network::{Link, Policy, Role, Routing},
    ui::*,
};
use adw::{
    gtk::{self, gio, glib},
    prelude::*,
};
use std::cell::RefCell;

pub struct Connections {
    pub button: gtk::Button,
    pub name: gtk::Label,
    image: gtk::Image,
    status: glib::WeakRef<gtk::Label>,
    labels: RefCell<Vec<(String, glib::WeakRef<gtk::Label>)>>,
}

fn describe(link: &Link) -> String {
    if !link.online {
        return "Offline".into();
    }
    if !link.enabled {
        return if link.role == Some(Role::Backup) {
            "On standby"
        } else {
            "Available"
        }
        .into();
    }
    if link.peers == 0 {
        return "Ready".into();
    }
    let mut text = format!(
        "{} {}   ↓ {}   ↑ {}",
        link.peers,
        if link.peers == 1 { "peer" } else { "peers" },
        speed(link.rate[0]),
        speed(link.rate[1])
    );
    if link.delay_ms > 0 {
        text.push_str(&format!("   +{} ms", link.delay_ms));
    }
    text
}

fn peer_status(stats: Stats) -> String {
    match (stats.multipath, stats.tcp) {
        (0, 0) => "No connected TCP peers".into(),
        (0, 1) => "1 peer using regular TCP".into(),
        (0, n) => format!("{n} peers using regular TCP"),
        (n, tcp) => {
            let paths = stats.max_paths;
            let detail = match (n, paths) {
                (1, 0) => "1 idle MPTCP peer".into(),
                (1, 1) => "1 MPTCP peer on one active path".into(),
                (1, _) => format!("1 MPTCP peer on {paths} active paths"),
                (_, 0) => format!("{n} idle MPTCP peers"),
                (_, 1) => format!("{n} MPTCP peers · 1 path per active peer"),
                _ => format!("{n} MPTCP peers with up to {paths} active paths each"),
            };
            if tcp == 0 {
                detail
            } else {
                format!("{detail}  ·  {tcp} TCP")
            }
        }
    }
}

fn choice(title: &str, subtitle: &str) -> gtk::CheckButton {
    let button = gtk::CheckButton::new();
    let text = column(3);
    text.set_margin_start(6);
    text.append(&label(title, "heading"));
    let note = label(subtitle, "caption");
    note.set_wrap(true);
    note.add_css_class("quiet");
    text.append(&note);
    button.set_child(Some(&text));
    button
}

impl Connections {
    pub fn new(tx: &Tx) -> Self {
        let button = gtk::Button::builder()
            .css_classes(["flat"])
            .tooltip_text("Connections")
            .build();
        let content = row(6);
        let image = gtk::Image::from_icon_name("network-wired-symbolic");
        content.append(&image);
        let name = label("Connections", "body");
        content.append(&name);
        button.set_child(Some(&content));
        button.connect_clicked(glib::clone!(
            #[strong]
            tx,
            move |_| {
                let _ = tx.try_send(Command::Connections);
            }
        ));
        Self {
            button,
            name,
            image,
            labels: Default::default(),
            status: Default::default(),
        }
    }

    pub fn update(&self, links: &[Link], limited: bool, multipath: Option<Stats>) -> bool {
        let manual = links.iter().any(|l| l.role.is_some());
        let limited = limited || links.iter().any(|l| l.managing_delay);
        let enabled = links.iter().filter(|l| l.enabled).count();
        let offline = manual && enabled == 0;
        let title = if offline {
            "Waiting for network".into()
        } else if limited {
            "Easing traffic".into()
        } else if let Some(stats) = multipath {
            if stats.max_paths > 1 {
                format!("{} paths", stats.max_paths)
            } else if stats.max_paths == 1 {
                "1 path".into()
            } else if stats.multipath == 0 && stats.tcp > 0 {
                "TCP fallback".into()
            } else {
                "Multipath TCP".into()
            }
        } else if !manual {
            "Connections".into()
        } else if enabled == 1
            && links
                .iter()
                .any(|l| l.enabled && l.role == Some(Role::Backup))
        {
            "Using backup".into()
        } else if enabled == 1 {
            "1 link".into()
        } else {
            format!("{enabled} links")
        };
        set_text(&self.name, &title);
        let icon = if offline {
            "network-offline-symbolic"
        } else {
            "network-wired-symbolic"
        };
        if self.image.icon_name().as_deref() != Some(icon) {
            self.image.set_icon_name(Some(icon));
        }
        let detail = multipath.map(peer_status);
        if let Some(status) = self.status.upgrade() {
            set_text(&status, detail.as_deref().unwrap_or_default());
        }
        let hint = if limited {
            "Balanced is reducing traffic to leave room for other apps"
        } else {
            detail.as_deref().unwrap_or("Connections")
        };
        if self.button.tooltip_text().as_deref() != Some(hint) {
            self.button.set_tooltip_text(Some(hint));
        }
        self.labels.borrow_mut().retain(|(name, weak)| {
            let Some(label) = weak.upgrade() else {
                return false;
            };
            let info = links
                .iter()
                .find(|link| link.name == *name)
                .map(describe)
                .unwrap_or_else(|| "Offline".into());
            set_text(&label, &info);
            true
        });
        offline
    }

    pub fn open(
        &self,
        window: &adw::ApplicationWindow,
        tx: &Tx,
        links: &[Link],
        multipath: Option<Stats>,
    ) {
        let content = column(12);
        let system = choice(
            "System default",
            "Let your operating system choose the route.",
        );
        let multi = choice(
            "Multipath TCP",
            "Combine Linux-configured paths for each compatible peer. Other peers use regular TCP.",
        );
        let choose = choice(
            "Choose connections",
            "Spread different peers across your selected networks.",
        );
        multi.set_visible(cfg!(target_os = "linux"));
        multi.set_group(Some(&system));
        choose.set_group(Some(&system));
        if multipath.is_some() {
            multi.set_active(true);
        } else if links.iter().any(|l| l.role.is_some()) {
            choose.set_active(true);
        } else {
            system.set_active(true);
        }
        content.append(&system);
        content.append(&multi);
        let status = label(&multipath.map(peer_status).unwrap_or_default(), "caption");
        status.set_margin_start(30);
        if multipath.is_some() {
            multi
                .bind_property("active", &status, "visible")
                .sync_create()
                .build();
        } else {
            status.set_visible(false);
        }
        status.set_wrap(true);
        status.add_css_class("accent");
        self.status.set(Some(&status));
        content.append(&status);
        choose.set_sensitive(!links.is_empty());
        content.append(&choose);
        let manual = column(8);
        let choices = column(0);
        let mut inputs = Vec::new();
        let mut labels = self.labels.borrow_mut();
        labels.clear();
        for link in links {
            let line = row(8);
            line.add_css_class("facts");
            let summary = column(3);
            summary.set_hexpand(true);
            let name = label(&link.name, "heading");
            truncate(&name);
            name.set_tooltip_text(Some(&link.name));
            summary.append(&name);
            let detail = label(&describe(link), "caption");
            detail.add_css_class("quiet");
            detail.set_wrap(true);
            detail.set_tooltip_text(Some(
                "Outgoing TCP peers, download, upload and estimated added delay",
            ));
            summary.append(&detail);
            labels.push((link.name.clone(), detail.downgrade()));
            line.append(&summary);
            let pick = gtk::DropDown::from_strings(&["Off", "Use", "Backup"]);
            pick.set_valign(gtk::Align::Center);
            pick.set_selected(match link.role {
                None => 0,
                Some(Role::Use) => 1,
                Some(Role::Backup) => 2,
            });
            pick.set_tooltip_text(Some(&format!("Route for {}", link.name)));
            line.append(&pick);
            inputs.push((link.name.clone(), pick));
            choices.append(&line);
        }
        choose
            .bind_property("active", &manual, "visible")
            .sync_create()
            .build();
        // AlertDialog scrolls its body and keeps the action buttons visible.
        manual.append(&choices);
        let hint = label(
            "Select at least one link to use. Backups take over when all primary links go offline.",
            "caption",
        );
        hint.set_wrap(true);
        manual.append(&hint);
        content.append(&manual);
        let privacy = label(
            if cfg!(windows) {
                "Peers can see each route’s IP address. Data charges may apply. HTTP trackers and DNS follow Windows routing."
            } else {
                "Peers can see each route’s IP address. Data charges may apply. DNS follows system routing."
            },
            "caption",
        );
        privacy.set_wrap(true);
        privacy.add_css_class("quiet");
        content.append(&privacy);
        let dialog = adw::AlertDialog::builder()
            .heading("Connections")
            .body("Changing routes reconnects active transfers.")
            .extra_child(&content)
            .prefer_wide_layout(true)
            .default_response("apply")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("apply", "Apply")]);
        dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
        let picks: Vec<_> = inputs.iter().map(|(_, p)| p.downgrade()).collect();
        let validate = glib::clone!(
            #[weak]
            choose,
            #[weak]
            dialog,
            move || {
                dialog.set_response_enabled(
                    "apply",
                    !choose.is_active()
                        || picks
                            .iter()
                            .any(|p| p.upgrade().is_some_and(|p| p.selected() == 1)),
                );
            }
        );
        validate();
        choose.connect_toggled(glib::clone!(
            #[strong]
            validate,
            move |_| validate()
        ));
        for (_, pick) in &inputs {
            pick.connect_selected_notify(glib::clone!(
                #[strong]
                validate,
                move |_| validate()
            ));
        }
        let tx = tx.clone();
        dialog.choose(Some(window), None::<&gio::Cancellable>, move |action| {
            if action == "apply" {
                let mut policy = Policy::default();
                if choose.is_active() {
                    for (name, pick) in inputs {
                        let role = match pick.selected() {
                            1 => Role::Use,
                            2 => Role::Backup,
                            _ => continue,
                        };
                        policy.insert(name, role);
                    }
                }
                let route = if multi.is_active() {
                    Routing::Multipath
                } else {
                    Routing::Links(policy)
                };
                let _ = tx.try_send(Command::Route(route));
            }
        });
    }
}
