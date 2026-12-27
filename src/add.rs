//! Adding a torrent: the empty page, the prompt and the review.
use crate::{
    engine::{Command, Preview, Source},
    fish::Fish,
    kit::*,
};
use adw::{
    gtk::{self, gio, glib},
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};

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

/// A magnet field with its own button, shared by the prompt and the empty page.
fn magnet_field(tx: &Tx) -> (gtk::Box, gtk::Entry, gtk::Button) {
    let field = row(6);
    field.add_css_class("magnet");
    let image = glyph("magnet", 17);
    image.add_css_class("quiet");
    field.append(&image);
    let entry = gtk::Entry::builder()
        .placeholder_text("Paste a magnet link")
        .hexpand(true)
        .build();
    let go = gtk::Button::with_label("Review");
    go.set_valign(gtk::Align::Center);
    go.set_tooltip_text(Some("Contacts peers to fetch the file list"));
    go.set_sensitive(false);
    entry.connect_changed(glib::clone!(
        #[weak]
        go,
        move |entry| {
            let ready = !entry.text().trim().is_empty();
            go.set_sensitive(ready);
            set_class(&go, "suggested-action", ready);
        }
    ));
    go.connect_clicked(glib::clone!(
        #[weak]
        entry,
        move |_| entry.emit_activate()
    ));
    entry.connect_activate(glib::clone!(
        #[strong]
        tx,
        move |entry| {
            let link = entry.text();
            if !link.trim().is_empty() {
                let _ = tx.try_send(Command::Review(Source::Magnet(link.trim().into())));
            }
        }
    ));
    field.append(&entry);
    field.append(&go);
    (field, entry, go)
}

pub fn prompt(window: &adw::ApplicationWindow, tx: &Tx, initial: &str) {
    let body = column(14);
    let (field, entry, _) = magnet_field(tx);
    body.append(&field);
    body.append(&note(
        "Opening a magnet contacts peers to fetch its file list. Nothing downloads until you confirm.",
    ));
    let open = action("folder-open", "Open a torrent file", "quiet-button wide");
    body.append(&open);
    body.add_css_class("sheet");
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&body));
    let dialog = adw::Dialog::builder()
        .title("Add torrent")
        .content_width(460)
        .child(&view)
        .focus_widget(&entry)
        .build();
    entry.connect_activate(glib::clone!(
        #[weak]
        dialog,
        move |entry| if !entry.text().trim().is_empty() {
            dialog.close();
        }
    ));
    open.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        window,
        #[strong]
        tx,
        move |_| {
            dialog.close();
            choose(&window, &tx);
        }
    ));
    entry.set_text(initial);
    dialog.present(Some(window));
}

/// How much of the fish is filled while the queue is empty.
pub const GREETING: f64 = 0.45;

pub fn empty(window: &adw::ApplicationWindow, tx: &Tx) -> (gtk::Widget, Fish) {
    let content = column(0);
    content.set_valign(gtk::Align::Center);
    let fish = Fish::new(340);
    // Shrinks to fit the narrowest window.
    fish.area.set_content_width(260);
    content.append(&fish.area);
    fish.fill(GREETING);
    let title = label("Drop a torrent to start", "title-1");
    title.set_wrap(true);
    title.set_justify(gtk::Justification::Center);
    title.set_halign(gtk::Align::Center);
    title.set_margin_top(28);
    content.append(&title);
    let text = note("Open a file or paste a magnet link. The scales fill in as pieces arrive.");
    text.set_justify(gtk::Justification::Center);
    text.set_halign(gtk::Align::Center);
    text.set_margin_top(6);
    content.append(&text);
    let open = action(
        "folder-open",
        "Open a torrent file",
        "suggested-action large",
    );
    open.set_halign(gtk::Align::Center);
    open.set_margin_top(26);
    open.connect_clicked(glib::clone!(
        #[weak]
        window,
        #[strong]
        tx,
        move |_| choose(&window, &tx)
    ));
    content.append(&open);
    let (field, _, _) = magnet_field(tx);
    field.set_margin_top(14);
    content.append(&field);
    let clamp = adw::Clamp::builder()
        .maximum_size(430)
        .tightening_threshold(400)
        .child(&content)
        .build();
    margins(&clamp, 20);
    (scroll(&clamp).upcast(), fish)
}

/// Files the review will download, with their running total.
struct Choice {
    included: RefCell<Vec<bool>>,
    sizes: Vec<u64>,
    total: Cell<u64>,
    refresh: RefCell<Option<Box<dyn Fn()>>>,
}
impl Choice {
    fn set(&self, index: usize, on: bool) {
        let mut included = self.included.borrow_mut();
        if included.get(index).is_none_or(|&current| current == on) {
            return;
        }
        included[index] = on;
        drop(included);
        let size = self.sizes[index];
        self.total.set(if on {
            self.total.get() + size
        } else {
            self.total.get() - size
        });
        self.refresh();
    }
    fn refresh(&self) {
        if let Some(refresh) = &*self.refresh.borrow() {
            refresh();
        }
    }
}

// Only visible file rows get widgets, even for large collections.
fn checklist(preview: &Preview, choice: &Rc<Choice>) -> gtk::ListView {
    let names = gtk::StringList::new(
        &preview
            .files
            .iter()
            .map(|file| file.name.as_str())
            .collect::<Vec<_>>(),
    );
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(glib::clone!(
        #[strong]
        choice,
        move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let line = row(10);
            line.set_margin_start(7);
            line.append(&glyph("file", 17));
            let name = label("", "body");
            truncate(&name);
            line.append(&name);
            line.append(&label("", "caption"));
            let check = gtk::CheckButton::builder().child(&line).build();
            line.set_hexpand(true);
            check.connect_toggled(glib::clone!(
                #[weak]
                item,
                #[strong]
                choice,
                move |check| choice.set(item.position() as usize, check.is_active())
            ));
            item.set_child(Some(&check));
        }
    ));
    factory.connect_bind(glib::clone!(
        #[strong]
        choice,
        move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let check = item.child().and_downcast::<gtk::CheckButton>().unwrap();
            let text = item
                .item()
                .and_downcast::<gtk::StringObject>()
                .unwrap()
                .string();
            let line = check.child().unwrap();
            let image = line.first_child().and_downcast::<gtk::Image>().unwrap();
            let name = image.next_sibling().and_downcast::<gtk::Label>().unwrap();
            let size = line.last_child().and_downcast::<gtk::Label>().unwrap();
            set_glyph(&image, kind(&text));
            name.set_label(&text);
            check.set_tooltip_text(Some(&text));
            let position = item.position() as usize;
            size.set_label(&bytes(choice.sizes[position]));
            let enabled = choice.included.borrow()[position];
            check.set_active(enabled);
        }
    ));
    let list = gtk::ListView::new(Some(gtk::NoSelection::new(Some(names))), Some(factory));
    list.add_css_class("checklist");
    list
}

pub fn review(
    window: &adw::ApplicationWindow,
    tx: &Tx,
    preview: Preview,
    default: &Rc<RefCell<PathBuf>>,
    stop: bool,
) {
    let choice = Rc::new(Choice {
        included: RefCell::new(vec![true; preview.files.len()]),
        sizes: preview.files.iter().map(|file| file.size).collect(),
        total: Cell::new(preview.files.iter().map(|file| file.size).sum()),
        refresh: Default::default(),
    });
    let body = column(0);
    let top = row(13);
    let image = glyph(
        if preview.files.len() == 1 {
            kind(&preview.files[0].name)
        } else {
            "folder"
        },
        20,
    );
    image.add_css_class("kind");
    image.set_valign(gtk::Align::Center);
    top.append(&image);
    let heading = column(2);
    let name = label(&preview.name, "title-4");
    truncate(&name);
    name.set_tooltip_text(Some(&preview.name));
    heading.append(&name);
    let summary = label("", "quiet");
    heading.append(&summary);
    top.append(&heading);
    body.append(&top);

    if preview.files.len() > 1 {
        let list = checklist(&preview, &choice);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(230)
            .css_classes(["well"])
            .margin_top(16)
            .build();
        body.append(&scroll);
        let bulk = row(6);
        bulk.set_margin_top(8);
        for (text, on) in [("Select all", true), ("Select none", false)] {
            let button = gtk::Button::with_label(text);
            button.set_css_classes(&["flat", "small"]);
            button.connect_clicked(glib::clone!(
                #[strong]
                choice,
                #[weak]
                list,
                move |_| {
                    choice.included.borrow_mut().fill(on);
                    choice
                        .total
                        .set(if on { choice.sizes.iter().sum() } else { 0 });
                    // Rebinding the model is the only way to refresh visible checks.
                    let model = list.model();
                    list.set_model(None::<&gtk::NoSelection>);
                    list.set_model(model.as_ref());
                    choice.refresh();
                }
            ));
            bulk.append(&button);
        }
        body.append(&bulk);
    }

    let path = Rc::new(RefCell::new(default.borrow().clone()));
    let line = row(11);
    let image = glyph("folder", 17);
    line.append(&image);
    let place = column(1);
    let text = label(&home(&path.borrow()), "body");
    truncate(&text);
    place.append(&text);
    let space = label("", "caption");
    place.append(&space);
    line.append(&place);
    line.append(&label("Change", "link"));
    let folder = gtk::Button::builder()
        .child(&line)
        .css_classes(["well", "destination"])
        .margin_top(14)
        .tooltip_text("Choose where to save")
        .build();
    body.append(&folder);
    let sharing = note(if stop {
        "Stops sharing when complete."
    } else {
        "Keeps seeding after the download. Change this in Limits."
    });
    sharing.set_margin_top(12);
    body.append(&sharing);

    let (dialog, start) = sheet("Review torrent", &body, "Download");
    let free = Rc::new(Cell::new(None::<u64>));
    let files = preview.files.len();
    choice.refresh.replace(Some(Box::new(glib::clone!(
        #[weak]
        start,
        #[weak]
        summary,
        #[weak]
        space,
        #[strong]
        free,
        #[weak]
        choice,
        move || {
            let total = choice.total.get();
            let picked = choice.included.borrow().iter().filter(|&&on| on).count();
            set_text(
                &summary,
                &if picked == files {
                    format!("{}  ·  {}", count(files, "file", "files"), bytes(total))
                } else {
                    format!("{picked} of {files} files  ·  {}", bytes(total))
                },
            );
            start.set_label(&if total > 0 {
                format!("Download {}", bytes(total))
            } else {
                "Download".into()
            });
            start.set_sensitive(total > 0);
            let short = free.get().and_then(|free| total.checked_sub(free));
            set_class(&space, "problem", short.is_some_and(|gap| gap > 0));
            let text = match (free.get(), short) {
                (_, Some(gap)) if gap > 0 => {
                    format!("Free {} more to fit this download", bytes(gap))
                }
                (Some(free), _) => format!("{} available", bytes(free)),
                _ => "Checking free space".into(),
            };
            set_text(&space, &text);
        }
    ))));
    choice.refresh();
    let measure = glib::clone!(
        #[strong]
        path,
        #[strong]
        free,
        #[strong]
        choice,
        move || {
            let requested = path.borrow().clone();
            free.set(None);
            let (path, free, choice) = (path.clone(), free.clone(), choice.clone());
            glib::spawn_future_local(async move {
                let key = "filesystem::free";
                if let Ok(info) = gio::File::for_path(&requested)
                    .query_filesystem_info_future(key, glib::Priority::DEFAULT)
                    .await
                    && info.has_attribute(key)
                    && requested == *path.borrow()
                {
                    free.set(Some(info.attribute_uint64(key)));
                    choice.refresh();
                }
            });
        }
    );
    measure();
    folder.connect_clicked(glib::clone!(
        #[weak]
        window,
        #[weak]
        text,
        #[strong]
        path,
        #[strong]
        measure,
        move |_| {
            let (path, measure) = (path.clone(), measure.clone());
            glib::spawn_future_local(async move {
                let initial = gio::File::for_path(&*path.borrow());
                let chooser = gtk::FileDialog::builder()
                    .title("Choose destination")
                    .initial_folder(&initial)
                    .build();
                if let Ok(folder) = chooser.select_folder_future(Some(&window)).await
                    && let Some(chosen) = folder.path()
                {
                    text.set_label(&home(&chosen));
                    path.replace(chosen);
                    measure();
                }
            });
        }
    ));
    let preview = RefCell::new(Some(preview));
    let tx = tx.clone();
    let default = default.clone();
    start.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            let Some(preview) = preview.take() else {
                return;
            };
            let ids = preview
                .files
                .iter()
                .zip(choice.included.borrow().iter())
                .filter_map(|(file, &on)| on.then_some(file.id))
                .collect();
            default.replace(path.borrow().clone());
            let _ = tx.try_send(Command::Start(preview, path.borrow().clone(), ids));
            dialog.close();
        }
    ));
    dialog.present(Some(window));
}
