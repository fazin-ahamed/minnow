use crate::{
    engine::Command,
    kit::*,
    nav::setting,
    network::MultipathStats as Stats,
    network::{Link, Policy, Role, Routing},
};
use adw::{
    gtk::{self, glib},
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

fn activity(link: &Link) -> String {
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

fn choice(list: &gtk::ListBox, title: &str, subtitle: &str) -> (gtk::CheckButton, adw::ActionRow) {
    let button = gtk::CheckButton::builder()
        .valign(gtk::Align::Center)
        .build();
    let row = adw::ActionRow::builder()
        .title(title)
        .subtitle(subtitle)
        .activatable_widget(&button)
        .build();
    row.add_prefix(&button);
    list.append(&row);
    (button, row)
}
fn boxed() -> gtk::ListBox {
    gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build()
}

impl Connections {
    pub fn new(tx: &Tx) -> Self {
        let image = glyph("network", 17);
        let (button, name) = setting("Connections", "System", &image);
        describe(&button, "Choose which networks to use");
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
            "Waiting".into()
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
            "System".into()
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
        let icon = if offline { "wifi-off" } else { "network" };
        set_glyph(&self.image, icon);
        set_class(&self.button, "is-bad", offline);
        let detail = multipath.map(peer_status);
        if let Some(status) = self.status.upgrade() {
            set_text(&status, detail.as_deref().unwrap_or_default());
        }
        let hint = if limited {
            "Balanced is reducing traffic to leave room for other apps"
        } else {
            detail.as_deref().unwrap_or("Choose which networks to use")
        };
        describe(&self.button, hint);
        self.labels.borrow_mut().retain(|(name, weak)| {
            let Some(label) = weak.upgrade() else {
                return false;
            };
            let info = links
                .iter()
                .find(|link| link.name == *name)
                .map(activity)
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
        let content = column(14);
        let modes = boxed();
        let (system, _) = choice(
            &modes,
            "System default",
            "Your operating system chooses the route",
        );
        let (multi, multi_row) = choice(
            &modes,
            "Multipath TCP",
            "Combines Linux-configured paths for each compatible peer. Others use regular TCP.",
        );
        let (choose, choose_row) = choice(
            &modes,
            "Choose connections",
            "Spreads different peers across the networks you pick",
        );
        multi_row.set_visible(cfg!(target_os = "linux"));
        multi.set_group(Some(&system));
        choose.set_group(Some(&system));
        if multipath.is_some() {
            multi.set_active(true);
        } else if links.iter().any(|l| l.role.is_some()) {
            choose.set_active(true);
        } else {
            system.set_active(true);
        }
        choose_row.set_sensitive(!links.is_empty());
        content.append(&modes);
        let status = note(&multipath.map(peer_status).unwrap_or_default());
        status.add_css_class("live");
        if multipath.is_some() {
            multi
                .bind_property("active", &status, "visible")
                .sync_create()
                .build();
        } else {
            status.set_visible(false);
        }
        self.status.set(Some(&status));
        content.append(&status);
        let manual = column(10);
        let choices = boxed();
        let mut inputs = Vec::new();
        let mut labels = self.labels.borrow_mut();
        labels.clear();
        for link in links {
            let line = row(12);
            line.add_css_class("link-row");
            let summary = column(2);
            summary.set_hexpand(true);
            summary.set_valign(gtk::Align::Center);
            let name = label(&link.name, "heading");
            truncate(&name);
            name.set_tooltip_text(Some(&link.name));
            summary.append(&name);
            let detail = label(&activity(link), "caption");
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
            describe(&pick, &format!("Route for {}", link.name));
            line.append(&pick);
            inputs.push((link.name.clone(), pick));
            choices.append(
                &gtk::ListBoxRow::builder()
                    .activatable(false)
                    .child(&line)
                    .build(),
            );
        }
        choose
            .bind_property("active", &manual, "sensitive")
            .sync_create()
            .build();
        manual.append(&choices);
        manual.append(&note(
            "Use at least one link. Backups take over when every primary link goes offline.",
        ));
        manual.set_visible(!links.is_empty());
        content.append(&manual);
        content.append(&note(if cfg!(windows) {
            "Applying a change reconnects active transfers. Peers can see each route’s IP address and data charges may apply. HTTP trackers and DNS follow Windows routing."
        } else {
            "Applying a change reconnects active transfers. Peers can see each route’s IP address and data charges may apply. DNS follows system routing."
        }));
        let (dialog, apply) = sheet("Connections", &content, "Apply");
        let picks: Vec<_> = inputs.iter().map(|(_, p)| p.downgrade()).collect();
        let validate = glib::clone!(
            #[weak]
            choose,
            #[weak]
            apply,
            move || {
                apply.set_sensitive(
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
        apply.connect_clicked(glib::clone!(
            #[weak]
            dialog,
            move |_| {
                let mut policy = Policy::default();
                if choose.is_active() {
                    for (name, pick) in &inputs {
                        let role = match pick.selected() {
                            1 => Role::Use,
                            2 => Role::Backup,
                            _ => continue,
                        };
                        policy.insert(name.clone(), role);
                    }
                }
                let route = if multi.is_active() {
                    Routing::Multipath
                } else {
                    Routing::Links(policy)
                };
                let _ = tx.try_send(Command::Route(route));
                dialog.close();
            }
        ));
        dialog.present(Some(window));
    }
}
