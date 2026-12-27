use crate::{
    engine::{Command, Preview, Source},
    ui::*,
};
use adw::{
    gtk::{self, gio, glib},
    prelude::*,
};
use std::{cell::RefCell, path::PathBuf, rc::Rc};

pub fn choose(window: &adw::ApplicationWindow, tx: &Tx) {
    let window = window.clone();
    let tx = tx.clone();
    glib::spawn_future_local(async move {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Torrent files"));
        filter.add_suffix("torrent");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder()
            .title("Open torrent")
            .filters(&filters)
            .build();
        if let Ok(file) = dialog.open_future(Some(&window)).await {
            let _ = tx.try_send(Command::Review(source(&file)));
        }
    });
}

fn magnet_entry() -> gtk::Entry {
    gtk::Entry::builder()
        .placeholder_text("Paste a magnet link")
        .hexpand(true)
        .primary_icon_name("insert-link-symbolic")
        .activates_default(true)
        .build()
}
pub fn prompt(window: &adw::ApplicationWindow, tx: &Tx, initial: &str) {
    let entry = magnet_entry();
    let dialog = adw::AlertDialog::builder()
        .heading("Add torrent")
        .body("Opening a magnet contacts peers to fetch the file list.")
        .extra_child(&entry)
        .default_response("review")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[
        ("cancel", "Cancel"),
        ("file", "Open file…"),
        ("review", "Review"),
    ]);
    dialog.set_response_appearance("review", adw::ResponseAppearance::Suggested);
    dialog.set_response_enabled("review", false);
    entry.connect_changed(glib::clone!(
        #[weak]
        dialog,
        move |e| dialog.set_response_enabled("review", !e.text().trim().is_empty())
    ));
    entry.set_text(initial);
    let tx = tx.clone();
    let window = window.clone();
    glib::spawn_future_local(async move {
        match dialog.choose_future(Some(&window)).await.as_str() {
            "file" => choose(&window, &tx),
            "review" => {
                let _ = tx.try_send(Command::Review(Source::Magnet(entry.text().trim().into())));
            }
            _ => {}
        }
    });
}

pub fn empty(window: &adw::ApplicationWindow, tx: &Tx) -> gtk::Widget {
    let content = column(0);
    content.set_valign(gtk::Align::Center);
    let mark = fish(66);
    mark.add_css_class("emblem");
    mark.set_halign(gtk::Align::Center);
    content.append(&mark);
    let title = label("Add your first torrent", "title-1");
    title.set_halign(gtk::Align::Center);
    title.set_margin_top(20);
    content.append(&title);
    let text = label(
        "Drop a .torrent file here or open one from your computer.",
        "dim-label",
    );
    text.set_wrap(true);
    text.set_justify(gtk::Justification::Center);
    text.set_halign(gtk::Align::Center);
    text.set_margin_top(7);
    content.append(&text);
    let open = gtk::Button::new();
    open.set_child(Some(
        &adw::ButtonContent::builder()
            .icon_name("folder-open-symbolic")
            .label("Open torrent file")
            .build(),
    ));
    open.set_css_classes(&["suggested-action", "pill"]);
    open.set_halign(gtk::Align::Center);
    open.set_margin_top(24);
    open.connect_clicked(glib::clone!(
        #[weak]
        window,
        #[strong]
        tx,
        move |_| choose(&window, &tx)
    ));
    content.append(&open);
    let link = row(8);
    link.set_margin_top(24);
    let entry = magnet_entry();
    entry.set_activates_default(false);
    let go = icon("go-next-symbolic", "Review magnet and contact peers");
    go.set_sensitive(false);
    go.add_css_class("link-go");
    entry.connect_changed(glib::clone!(
        #[weak]
        go,
        move |e| go.set_sensitive(!e.text().trim().is_empty())
    ));
    go.connect_clicked(glib::clone!(
        #[weak]
        entry,
        move |_| entry.emit_activate()
    ));
    entry.connect_activate(glib::clone!(
        #[strong]
        tx,
        move |e| {
            let link = e.text();
            if !link.trim().is_empty() {
                let _ = tx.try_send(Command::Review(Source::Magnet(link.trim().into())));
            }
        }
    ));
    link.append(&entry);
    link.append(&go);
    content.append(&link);
    content.set_margin_bottom(24);
    let clamp = adw::Clamp::builder()
        .maximum_size(440)
        .tightening_threshold(400)
        .child(&content)
        .build();
    clamp.set_margin_start(18);
    clamp.set_margin_end(18);
    clamp.upcast()
}

// Only visible file rows get widgets, even for large collections.
fn checklist(
    preview: &Preview,
    dialog: &adw::AlertDialog,
    body: &gtk::Box,
) -> Rc<RefCell<Vec<bool>>> {
    let included = Rc::new(RefCell::new(vec![true; preview.files.len()]));
    let total: u64 = preview.files.iter().map(|f| f.size).sum();
    let count = label(&format!("{} selected", bytes(total)), "dim-label");
    if preview.files.len() == 1 {
        count.set_label(&bytes(total));
        body.append(&count);
        return included;
    }
    let names = gtk::StringList::new(&[]);
    for f in &preview.files {
        names.append(&format!("{}   ·   {}", f.name, bytes(f.size)));
    }
    let sizes: Rc<Vec<_>> = Rc::new(preview.files.iter().map(|f| f.size).collect());
    let current = Rc::new(std::cell::Cell::new(total));
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(glib::clone!(
        #[strong]
        included,
        #[strong]
        sizes,
        #[strong]
        current,
        #[weak]
        count,
        #[weak]
        dialog,
        move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let check = gtk::CheckButton::new();
            let name = label("", "body");
            truncate(&name);
            check.set_child(Some(&name));
            check.connect_toggled(glib::clone!(
                #[weak]
                item,
                #[weak]
                count,
                #[weak]
                dialog,
                #[strong]
                included,
                #[strong]
                sizes,
                #[strong]
                current,
                move |b| {
                    let index = item.position() as usize;
                    let mut flags = included.borrow_mut();
                    if index >= flags.len() || flags[index] == b.is_active() {
                        return;
                    }
                    flags[index] = b.is_active();
                    let sum = if b.is_active() {
                        current.get() + sizes[index]
                    } else {
                        current.get() - sizes[index]
                    };
                    current.set(sum);
                    count.set_label(&format!("{} selected", bytes(sum)));
                    dialog.set_response_enabled("start", sum > 0);
                }
            ));
            item.set_child(Some(&check));
        }
    ));
    factory.connect_bind(glib::clone!(
        #[strong]
        included,
        move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let check = item.child().and_downcast::<gtk::CheckButton>().unwrap();
            let text = item
                .item()
                .and_downcast::<gtk::StringObject>()
                .unwrap()
                .string();
            check
                .child()
                .and_downcast::<gtk::Label>()
                .unwrap()
                .set_label(&text);
            check.set_tooltip_text(Some(&text));
            let enabled = included.borrow()[item.position() as usize];
            check.set_active(enabled);
        }
    ));
    let list = gtk::ListView::new(Some(gtk::NoSelection::new(Some(names))), Some(factory));
    list.set_css_classes(&["checklist"]);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .height_request((preview.files.len().min(5) * 42) as i32)
        .build();
    body.append(&scroll);
    body.append(&count);
    included
}

fn available(path: &Rc<RefCell<PathBuf>>, space: &gtk::Label) {
    let requested = path.borrow().clone();
    space.set_visible(false);
    glib::spawn_future_local(glib::clone!(
        #[weak]
        space,
        #[strong]
        path,
        async move {
            let file = gio::File::for_path(&requested);
            let key = "filesystem::free";
            if let Ok(info) = file
                .query_filesystem_info_future(key, glib::Priority::DEFAULT)
                .await
                && info.has_attribute(key)
                && requested == *path.borrow()
            {
                space.set_label(&format!("{} available", bytes(info.attribute_uint64(key))));
                space.set_visible(true);
            }
        }
    ));
}

pub fn review(
    window: &adw::ApplicationWindow,
    tx: &Tx,
    preview: Preview,
    default: &Rc<RefCell<PathBuf>>,
    stop: bool,
) {
    let body = column(12);
    let name = label(&preview.name, "heading");
    truncate(&name);
    name.set_tooltip_text(Some(&preview.name));
    body.append(&name);
    let dialog = adw::AlertDialog::builder()
        .heading("Review torrent")
        .extra_child(&body)
        .default_response("start")
        .close_response("cancel")
        .prefer_wide_layout(true)
        .build();
    dialog.add_responses(&[("cancel", "Cancel"), ("start", "Start download")]);
    dialog.set_response_appearance("start", adw::ResponseAppearance::Suggested);
    let included = checklist(&preview, &dialog, &body);
    let path = Rc::new(RefCell::new(default.borrow().clone()));
    let destination = row(10);
    destination.append(&label("Save to", "dim-label"));
    let folder = gtk::Button::new();
    let text = label(&path.borrow().display().to_string(), "body");
    truncate(&text);
    folder.set_child(Some(&text));
    folder.set_hexpand(true);
    let space = label("", "quiet");
    space.set_xalign(1.);
    available(&path, &space);
    folder.connect_clicked(glib::clone!(
        #[weak]
        window,
        #[weak]
        text,
        #[weak]
        space,
        #[strong]
        path,
        move |_| {
            let path = path.clone();
            glib::spawn_future_local(async move {
                let chooser = gtk::FileDialog::builder()
                    .title("Choose destination")
                    .initial_folder(&gio::File::for_path(&*path.borrow()))
                    .build();
                if let Ok(folder) = chooser.select_folder_future(Some(&window)).await
                    && let Some(p) = folder.path()
                {
                    text.set_label(&p.display().to_string());
                    path.replace(p);
                    available(&path, &space);
                }
            });
        }
    ));
    destination.append(&folder);
    body.append(&destination);
    body.append(&space);
    let seed = label(
        if stop {
            "Stops sharing when complete."
        } else {
            "Continues seeding after download. Change this in Limits."
        },
        "caption",
    );
    seed.set_wrap(true);
    body.append(&seed);
    let window = window.clone();
    let tx = tx.clone();
    let default = default.clone();
    glib::spawn_future_local(async move {
        if dialog.choose_future(Some(&window)).await == "start" {
            let ids = preview
                .files
                .iter()
                .zip(included.borrow().iter())
                .filter_map(|(f, &yes)| yes.then_some(f.id))
                .collect();
            default.replace(path.borrow().clone());
            let _ = tx.try_send(Command::Start(preview, path.borrow().clone(), ids));
        }
    });
}
