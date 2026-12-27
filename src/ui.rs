//! The main window: filters, the queue and the selected transfer.
use crate::{
    add,
    engine::{Command, Event, Item, Source},
    fish::Fish,
    flow::{self, Flows},
    inspector::Inspector,
    kit::*,
    nav::{self, Filter, Nav},
    traffic::Settings,
};
use adw::{
    gtk::{self, gdk, gio, glib},
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};

struct TransferRow {
    id: usize,
    row: gtk::ListBoxRow,
    reveal: gtk::Revealer,
    state: gtk::Label,
    detail: gtk::Label,
    percentage: gtk::Label,
    bar: gtk::ProgressBar,
    toggle: gtk::Button,
    toggle_glyph: gtk::Image,
    tone: Cell<&'static str>,
}
impl TransferRow {
    fn new(item: &Item, tx: &Tx) -> Self {
        let line = row(13);
        line.add_css_class("transfer");
        let kind = glyph(item_kind(item), 20);
        kind.add_css_class("kind");
        kind.set_valign(gtk::Align::Center);
        line.append(&kind);
        let content = column(0);
        content.set_hexpand(true);
        let top = row(12);
        let name = label(&item.name, "filename");
        truncate(&name);
        name.set_tooltip_text(Some(&item.name));
        top.append(&name);
        let percentage = label("", "percent");
        top.append(&percentage);
        content.append(&top);
        let status = row(8);
        status.set_margin_top(3);
        let state = label("", "state");
        let detail = label("", "quiet");
        truncate(&detail);
        detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
        status.append(&state);
        status.append(&detail);
        content.append(&status);
        let bar = gtk::ProgressBar::new();
        bar.set_margin_top(9);
        content.append(&bar);
        line.append(&content);
        let toggle = icon("pause", "Pause");
        let toggle_glyph = toggle.child().and_downcast::<gtk::Image>().unwrap();
        let id = item.id;
        toggle.connect_clicked(glib::clone!(
            #[strong]
            tx,
            move |button| {
                // The next snapshot confirms the change and re-enables this.
                button.set_sensitive(false);
                let _ = tx.try_send(Command::Toggle(id));
            }
        ));
        line.append(&toggle);
        let reveal = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(240)
            .child(&line)
            .build();
        let row = gtk::ListBoxRow::builder().child(&reveal).build();
        Self {
            id,
            row,
            reveal,
            state,
            detail,
            percentage,
            bar,
            toggle,
            toggle_glyph,
            tone: Cell::new(""),
        }
    }
    fn update(&self, item: &Item, stop: bool) {
        let (down, up) = item.rates();
        let stats = &item.stats;
        let tone = Filter::of(item).tone();
        let previous = self.tone.replace(tone);
        if previous != tone {
            if !previous.is_empty() {
                self.row.remove_css_class(previous);
            }
            self.row.add_css_class(tone);
        }
        set_text(&self.state, item.status());
        let detail = if let Some(error) = &stats.error {
            error.clone()
        } else if stats.finished && item.active() {
            if up > 0 {
                format!("{} up", speed(up))
            } else {
                bytes(stats.total_bytes)
            }
        } else if stats.finished {
            bytes(stats.total_bytes)
        } else if down > 0 {
            match time_left(item) {
                Some(left) => format!("{}  ·  {left} left", speed(down)),
                None => speed(down),
            }
        } else {
            format!(
                "{} of {}",
                bytes(stats.progress_bytes),
                bytes(stats.total_bytes)
            )
        };
        set_text(&self.detail, &detail);
        set_text(&self.percentage, &percent(item));
        let fraction = fraction(item);
        if self.bar.fraction() != fraction {
            self.bar.set_fraction(fraction);
        }
        let (name, image) = toggle_action(item);
        describe(&self.toggle, name);
        set_glyph(&self.toggle_glyph, image);
        self.toggle.set_sensitive(true);
        self.toggle.set_visible(can_toggle(item, stop));
    }
}
/// What the pause button does next, and its glyph.
pub fn toggle_action(item: &Item) -> (&'static str, &'static str) {
    if item.active() {
        ("Pause", "pause")
    } else if item.stats.finished {
        ("Seed", "arrow-up")
    } else if item.stats.error.is_some() {
        ("Retry", "play")
    } else {
        ("Resume", "play")
    }
}
pub fn can_toggle(item: &Item, stop: bool) -> bool {
    !(item.stats.finished && stop && !item.active())
}

struct View {
    window: adw::ApplicationWindow,
    tx: Tx,
    default_folder: Rc<RefCell<PathBuf>>,
    settings: Cell<Settings>,
    toasts: adw::ToastOverlay,
    pages: gtk::Stack,
    drop: gtk::Revealer,
    greeting: Fish,
    outer: adw::OverlaySplitView,
    inner: adw::OverlaySplitView,
    list: gtk::ListBox,
    search: gtk::SearchEntry,
    menu: gtk::Button,
    add: gtk::Button,
    rows: RefCell<Vec<TransferRow>>,
    items: RefCell<Vec<Item>>,
    selection: Cell<Option<usize>>,
    loaded: Cell<bool>,
    offline: Cell<bool>,
    flows: Flows,
    nav: Nav,
    inspector: Inspector,
    reading: RefCell<Option<adw::AlertDialog>>,
}

/// Show or hide a side pane. libadwaita divides by the pane's width when it
/// animates, so skip the animation until the pane has been laid out once.
fn slide(split: &adw::OverlaySplitView, show: bool) {
    let blank = split.sidebar().is_none_or(|pane| pane.width() == 0);
    let settings = gtk::Settings::default().filter(|s| blank && s.is_gtk_enable_animations());
    if let Some(settings) = &settings {
        settings.set_gtk_enable_animations(false);
    }
    split.set_show_sidebar(show);
    if let Some(settings) = &settings {
        settings.set_gtk_enable_animations(true);
    }
}

impl View {
    fn send(&self, cmd: Command) {
        let _ = self.tx.try_send(cmd);
    }
    fn notice(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::new(text));
    }
    fn current(&self, action: impl FnOnce(&Item)) {
        if let Some(item) = self
            .items
            .borrow()
            .iter()
            .find(|i| Some(i.id) == self.selection.get())
        {
            action(item);
        }
    }
    fn display(&self) {
        self.current(|i| self.inspector.update(i, self.settings.get().stop_when_done));
    }
    /// Choose the page and whether the inspector belongs beside it.
    fn arrange(&self) {
        let empty = self.items.borrow().is_empty();
        let page = if self.offline.get() {
            "offline"
        } else if empty {
            "empty"
        } else {
            "queue"
        };
        self.pages.set_visible_child_name(page);
        let queue = page == "queue";
        self.search.set_visible(queue);
        self.add.set_visible(queue);
        if !queue {
            slide(&self.inner, false);
        } else if !self.inner.is_collapsed() {
            slide(&self.inner, true);
        }
    }
    fn toggle(&self) {
        self.current(|i| {
            if self.inspector.toggle.is_sensitive() && self.inspector.toggle.is_visible() {
                self.inspector.toggle.set_sensitive(false);
                self.send(Command::Toggle(i.id));
            }
        });
    }
    fn remove(&self) {
        self.current(|item| {
            let id = item.id;
            let dialog = adw::AlertDialog::builder()
                .heading("Remove transfer?")
                .body(format!(
                    "{} will leave the queue. Downloaded files will stay on disk.",
                    item.name
                ))
                .close_response("cancel")
                .default_response("cancel")
                .build();
            dialog.add_responses(&[("cancel", "Cancel"), ("remove", "Remove")]);
            dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
            let tx = self.tx.clone();
            dialog.choose(
                Some(&self.window),
                None::<&gio::Cancellable>,
                move |value| {
                    if value == "remove" {
                        let _ = tx.try_send(Command::Remove(id));
                    }
                },
            );
        });
    }
    fn filter(&self) {
        let query = self.search.text().trim().to_lowercase();
        let filter = Nav::chosen(self.nav.filters.selected_row().as_ref());
        for (row, item) in self.rows.borrow().iter().zip(self.items.borrow().iter()) {
            let show = filter.accepts(item)
                && (query.is_empty() || item.name.to_lowercase().contains(&query));
            if row.row.is_visible() != show {
                row.row.set_visible(show);
            }
        }
    }
    /// Keep the inspector on a transfer the new filter shows.
    fn follow_filter(&self) {
        let selected = self.list.selected_row();
        if selected.is_some_and(|row| row.is_visible()) {
            return;
        }
        let first = self
            .rows
            .borrow()
            .iter()
            .map(|entry| entry.row.clone())
            .find(|row| row.is_visible());
        if let Some(row) = first {
            self.list.select_row(Some(&row));
        }
    }
    fn focus_row(&self) {
        if let Some(row) = self.list.selected_row() {
            row.grab_focus();
        }
    }
    fn queue(&self, items: Vec<Item>) {
        let stop = self.settings.get().stop_when_done;
        let mut rows = self.rows.borrow_mut();
        let changed = !rows.iter().map(|r| r.id).eq(items.iter().map(|i| i.id));
        if changed {
            // Both snapshots are sorted by stable transfer ID. Leave existing
            // rows in place so a single add/remove preserves focus and scroll.
            rows.retain(|entry| {
                let keep = items
                    .binary_search_by_key(&entry.id, |item| item.id)
                    .is_ok();
                if !keep {
                    self.list.remove(&entry.row);
                }
                keep
            });
            for (index, item) in items.iter().enumerate() {
                if rows.get(index).is_none_or(|entry| entry.id != item.id) {
                    let entry = TransferRow::new(item, &self.tx);
                    entry.update(item, stop);
                    self.list.insert(&entry.row, index as i32);
                    // Restored rows appear at once. Only later additions slide in.
                    if !self.loaded.get() {
                        entry.reveal.set_transition_duration(0);
                    }
                    entry.reveal.set_reveal_child(true);
                    rows.insert(index, entry);
                }
            }
            self.flows
                .retain(|key| items.binary_search_by_key(&key, |i| i.id).is_ok());
        }
        self.loaded.set(true);
        let mut total = [0; 2];
        for (entry, item) in rows.iter().zip(&items) {
            entry.update(item, stop);
            let (down, up) = item.rates();
            total[0] += down;
            total[1] += up;
            self.flows.record(item.id, [down, up]);
        }
        self.flows.record(flow::TOTAL, total);
        self.nav.traffic(total[0], total[1]);
        self.nav.update(&items);
        let index = items
            .iter()
            .position(|i| Some(i.id) == self.selection.get())
            .unwrap_or(0);
        self.selection.set(items.get(index).map(|i| i.id));
        let target = rows.get(index).map(|r| r.row.clone());
        drop(rows);
        self.items.replace(items);
        self.filter();
        if changed {
            self.arrange();
        }
        if let Some(target) = target {
            if !target.is_selected() {
                self.list.select_row(Some(&target));
            }
            self.display();
        } else {
            self.inspector.clear();
        }
    }
    fn event(&self, event: Event) {
        if matches!(event, Event::Error(_) | Event::Review(_) | Event::Select(_))
            && let Some(dialog) = self.reading.take()
        {
            dialog.force_close();
        }
        match event {
            Event::Connections {
                links,
                multipath,
                open,
                limited,
            } => {
                let waiting = self.nav.connections.update(&links, limited, multipath);
                if waiting {
                    self.nav.traffic(0, 0);
                }
                if self.offline.replace(waiting) != waiting {
                    self.arrange();
                }
                if open {
                    self.nav
                        .connections
                        .open(&self.window, &self.tx, &links, multipath);
                }
            }
            Event::Queue(items) => self.queue(items),
            Event::Settings(settings) => {
                self.settings.set(settings);
                self.nav.settings(settings);
            }
            Event::Select(id) => {
                self.search.set_text("");
                self.nav.reset();
                self.selection.set(Some(id));
                slide(&self.inner, true);
            }
            Event::Reading(magnet) => {
                if magnet {
                    let dialog = adw::AlertDialog::new(
                        Some("Fetching the file list"),
                        Some("Waiting for peers to share it…"),
                    );
                    let spinner = adw::Spinner::builder().height_request(32).build();
                    dialog.set_extra_child(Some(&spinner));
                    dialog.add_response("cancel", "Cancel");
                    dialog.set_close_response("cancel");
                    let tx = self.tx.clone();
                    dialog.connect_response(Some("cancel"), move |_, _| {
                        let _ = tx.try_send(Command::Cancel);
                    });
                    dialog.present(Some(&self.window));
                    self.reading.replace(Some(dialog));
                }
            }
            Event::Review(preview) => add::review(
                &self.window,
                &self.tx,
                preview,
                &self.default_folder,
                self.settings.get().stop_when_done,
            ),
            Event::Notice(msg) => self.notice(&msg),
            Event::Error(error) => {
                let dialog =
                    adw::AlertDialog::new(Some("Couldn’t complete the request"), Some(&error));
                dialog.add_response("close", "Close");
                dialog.present(Some(&self.window));
            }
        }
    }
    fn limits(&self) {
        let conf = self.settings.get();
        let body = column(14);
        let rates = gtk::ListBox::new();
        rates.set_selection_mode(gtk::SelectionMode::None);
        rates.add_css_class("boxed-list");
        let cap = |name: &str, value: u32| {
            let input = adw::SpinRow::with_range(0., 4_000., 0.5);
            input.set_title(name);
            input.set_subtitle("MB/s");
            input.set_digits(1);
            input.set_value(value as f64 / 1e6);
            rates.append(&input);
            input
        };
        let down = cap("Download", conf.down);
        let up = cap("Upload", conf.up);
        body.append(&rates);
        body.append(&note("Use 0 for unlimited."));
        let sharing = gtk::ListBox::new();
        sharing.set_selection_mode(gtk::SelectionMode::None);
        sharing.add_css_class("boxed-list");
        let seed = adw::SwitchRow::builder()
            .title("Stop seeding when complete")
            .subtitle("Finished transfers stop uploading to peers")
            .active(conf.stop_when_done)
            .build();
        sharing.append(&seed);
        body.append(&sharing);
        let (dialog, save) = sheet("Limits", &body, "Save");
        let tx = self.tx.clone();
        save.connect_clicked(glib::clone!(
            #[weak]
            dialog,
            move |_| {
                // Commit text still being typed before reading the values.
                down.update();
                up.update();
                let _ = tx.try_send(Command::Configure(Settings {
                    mode: conf.mode,
                    down: (down.value() * 1e6).round() as u32,
                    up: (up.value() * 1e6).round() as u32,
                    stop_when_done: seed.is_active(),
                }));
                dialog.close();
            }
        ));
        dialog.present(Some(&self.window));
    }
}

fn bind(view: &Rc<View>, app: &adw::Application) {
    let v = view;
    view.add.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| add::prompt(&v.window, &v.tx, "")
    ));
    view.menu.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| slide(&v.outer, !v.outer.shows_sidebar())
    ));
    view.search.connect_search_changed(glib::clone!(
        #[weak]
        v,
        move |_| v.filter()
    ));
    view.search.connect_stop_search(glib::clone!(
        #[weak]
        v,
        move |search| {
            search.set_text("");
            v.focus_row();
        }
    ));
    view.nav.filters.connect_row_selected(glib::clone!(
        #[weak]
        v,
        move |_, _| {
            // A queue update can reset the filter and refresh the rows itself.
            if v.rows.try_borrow().is_ok() {
                v.filter();
                v.follow_filter();
            }
        }
    ));
    view.nav.filters.connect_row_activated(glib::clone!(
        #[weak]
        v,
        move |_, _| {
            if v.outer.is_collapsed() {
                slide(&v.outer, false);
            }
        }
    ));
    view.nav.modes.connect_active_name_notify(glib::clone!(
        #[weak]
        v,
        move |_| {
            let settings = v.settings.get();
            if let Some(mode) = v.nav.mode()
                && mode != settings.mode
            {
                v.send(Command::Configure(Settings { mode, ..settings }));
            }
        }
    ));
    view.nav.limits.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.limits()
    ));
    view.list.connect_row_selected(glib::clone!(
        #[weak]
        v,
        move |_, row| {
            if let Some(row) = row
                && let Ok(rows) = v.rows.try_borrow()
                && let Some(id) = rows.get(row.index() as usize).map(|r| r.id)
                && v.selection.replace(Some(id)) != Some(id)
            {
                v.display();
            }
        }
    ));
    view.list.connect_row_activated(glib::clone!(
        #[weak]
        v,
        move |_, _| slide(&v.inner, true)
    ));
    view.outer.connect_collapsed_notify(glib::clone!(
        #[weak]
        v,
        move |split| {
            v.menu.set_visible(split.is_collapsed());
            slide(split, !split.is_collapsed());
        }
    ));
    view.inner.connect_collapsed_notify(glib::clone!(
        #[weak]
        v,
        move |split| {
            v.inspector.close.set_visible(split.is_collapsed());
            slide(split, false);
            v.arrange();
        }
    ));
    view.inspector.close.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| slide(&v.inner, false)
    ));
    view.inspector.toggle.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.toggle()
    ));
    view.inspector.remove.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.remove()
    ));
    view.inspector.copy.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.current(|item| {
            v.window.clipboard().set_text(&item.hash);
            v.notice("Info hash copied");
        })
    ));
    view.inspector.reveal.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| v.current(|item| {
            if let Err(err) = gio::AppInfo::launch_default_for_uri(
                &gio::File::for_path(&item.folder).uri(),
                None::<&gio::AppLaunchContext>,
            ) {
                v.notice(&err.to_string());
            }
        })
    ));
    let (modifier, primary) = if cfg!(target_os = "macos") {
        ("<Meta>", gdk::ModifierType::META_MASK)
    } else {
        ("<Control>", gdk::ModifierType::CONTROL_MASK)
    };
    for (name, key) in [("open", "o"), ("quit", "q"), ("find", "f"), ("add", "n")] {
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(glib::clone!(
            #[weak]
            v,
            move |_, _| {
                if v.window.visible_dialog().is_some() {
                    return;
                }
                match name {
                    "open" => add::choose(&v.window, &v.tx),
                    "add" => add::prompt(&v.window, &v.tx, ""),
                    "find" if v.search.is_visible() => {
                        if v.inner.is_collapsed() {
                            slide(&v.inner, false);
                        }
                        v.search.grab_focus();
                    }
                    "quit" => v.window.close(),
                    _ => {}
                }
            }
        ));
        view.window.add_action(&action);
        app.set_accels_for_action(&format!("win.{name}"), &[&format!("{modifier}{key}")]);
    }
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        v,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, mods| {
            if v.window.visible_dialog().is_some() {
                return glib::Propagation::Proceed;
            }
            if key == gdk::Key::v
                && mods.contains(primary)
                && !gtk::prelude::GtkWindowExt::focus(&v.window)
                    .is_some_and(|f| f.is::<gtk::Editable>())
            {
                let window = v.window.clone();
                let tx = v.tx.clone();
                glib::spawn_future_local(async move {
                    if let Ok(Some(text)) = window.clipboard().read_text_future().await
                        && window.visible_dialog().is_none()
                    {
                        add::prompt(&window, &tx, text.trim());
                    }
                });
                return glib::Propagation::Stop;
            }
            if !mods.intersects(primary | gdk::ModifierType::ALT_MASK) {
                // Space on a row toggles it. Space on its button presses the button.
                if key == gdk::Key::space
                    && gtk::prelude::GtkWindowExt::focus(&v.window)
                        .is_some_and(|f| f.parent().as_ref() == Some(v.list.upcast_ref()))
                {
                    v.toggle();
                    return glib::Propagation::Stop;
                }
                if key == gdk::Key::Escape {
                    for split in [&v.outer, &v.inner] {
                        if split.is_collapsed() && split.shows_sidebar() {
                            slide(split, false);
                            return glib::Propagation::Stop;
                        }
                    }
                }
            }
            glib::Propagation::Proceed
        }
    ));
    view.window.add_controller(keys);
    let hover = glib::clone!(
        #[weak]
        v,
        move |on: bool| {
            let empty = v.pages.visible_child_name().as_deref() == Some("empty");
            v.drop.set_reveal_child(on && !empty);
            set_class(&v.pages, "dragging", on && empty);
            v.greeting.fill(if on { 1. } else { add::GREETING });
        }
    );
    let drop = gtk::DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
    drop.set_types(&[gio::File::static_type(), String::static_type()]);
    drop.connect_enter(glib::clone!(
        #[strong]
        hover,
        move |_, _, _| {
            hover(true);
            gdk::DragAction::COPY
        }
    ));
    drop.connect_leave(glib::clone!(
        #[strong]
        hover,
        move |_| hover(false)
    ));
    drop.connect_drop(glib::clone!(
        #[weak]
        v,
        #[upgrade_or]
        false,
        move |_, value, _, _| {
            hover(false);
            if let Ok(f) = value.get::<gio::File>() {
                v.send(Command::Review(source(&f)));
            } else if let Ok(text) = value.get::<String>() {
                v.send(Command::Review(Source::Magnet(text.trim().into())));
            } else {
                return false;
            }
            true
        }
    ));
    view.pages.add_controller(drop);
}

fn message(image: &str, title: &str, detail: &str) -> gtk::Box {
    let page = column(6);
    page.set_valign(gtk::Align::Center);
    page.set_halign(gtk::Align::Center);
    margins(&page, 24);
    page.add_css_class("message");
    let image = glyph(image, 28);
    image.set_margin_bottom(10);
    page.append(&image);
    for (text, class) in [(title, "title-3"), (detail, "note")] {
        let text = label(text, class);
        text.set_wrap(true);
        text.set_max_width_chars(38);
        text.set_xalign(0.5);
        text.set_justify(gtk::Justification::Center);
        page.append(&text);
    }
    page
}

pub fn build(
    app: &adw::Application,
    tx: Tx,
    inbox: async_channel::Receiver<Event>,
    downloads: PathBuf,
) {
    let css = gtk::CssProvider::new();
    css.load_from_string(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().unwrap(),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Minnow")
        .width_request(360)
        .height_request(480)
        .default_width(1120)
        .default_height(720)
        .build();
    window.add_css_class("minnow");
    #[cfg(not(target_os = "macos"))] // macOS loads the app's Fonts folder via Info.plist.
    nav::fonts(&window);
    let theme = adw::StyleManager::default();
    let follow = glib::clone!(
        #[weak]
        window,
        move |t: &adw::StyleManager| {
            set_class(&window, "night", t.is_dark());
            window.queue_draw();
        }
    );
    follow(&theme);
    theme.connect_dark_notify(follow);

    let flows = Flows::default();
    let nav = Nav::new(&tx, &flows);
    let inspector = Inspector::new(&flows);

    let header = adw::HeaderBar::new();
    let menu = icon("panel-left", "Show filters and speed controls");
    menu.set_visible(false);
    header.pack_start(&menu);
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Search transfers")
        // Ask for more than there is, so the field fills the header.
        .width_chars(6)
        .max_width_chars(120)
        .build();
    header.set_title_widget(Some(&search));
    let add = action("plus", "Add torrent", "suggested-action");
    describe(&add, "Add torrent");
    header.pack_end(&add);

    let list = gtk::ListBox::new();
    list.add_css_class("transfers");
    list.set_placeholder(Some(&message(
        "search",
        "Nothing here",
        "No transfers match this filter.",
    )));
    let pages = stack();
    let (empty, greeting) = add::empty(&window, &tx);
    pages.add_named(&empty, Some("empty"));
    pages.add_named(&scroll(&list), Some("queue"));
    pages.add_named(
        &message(
            "wifi-off",
            "Waiting for a selected connection",
            "Transfers resume when a link returns. Open Connections to choose another one.",
        ),
        Some("offline"),
    );
    let drop = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(140)
        .can_target(false)
        .child(&{
            let hint = message("plus", "Drop to add", "You can review it before it starts.");
            hint.set_valign(gtk::Align::Fill);
            hint.set_halign(gtk::Align::Fill);
            hint.add_css_class("drop");
            hint.first_child().unwrap().set_vexpand(true);
            hint.first_child().unwrap().set_valign(gtk::Align::End);
            hint.last_child().unwrap().set_vexpand(true);
            hint.last_child().unwrap().set_valign(gtk::Align::Start);
            hint
        })
        .build();
    let overlay = gtk::Overlay::builder().child(&pages).build();
    overlay.add_overlay(&drop);
    let center = adw::ToolbarView::new();
    center.add_css_class("center");
    center.add_top_bar(&header);
    center.set_content(Some(&overlay));

    let inner = adw::OverlaySplitView::builder()
        .content(&center)
        .sidebar(&inspector.root)
        .sidebar_position(gtk::PackType::End)
        .min_sidebar_width(330.)
        .max_sidebar_width(400.)
        .sidebar_width_fraction(0.42)
        .pin_sidebar(true)
        .show_sidebar(false)
        .build();
    let outer = adw::OverlaySplitView::builder()
        .content(&inner)
        .sidebar(&nav.root)
        .min_sidebar_width(216.)
        .max_sidebar_width(216.)
        .pin_sidebar(true)
        .build();
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&outer));
    window.set_content(Some(&toasts));

    let small = |width: i32| {
        adw::Breakpoint::new(
            adw::BreakpointCondition::parse(&format!("max-width: {width}px")).unwrap(),
        )
    };
    let medium = small(900);
    medium.add_setter(&inner, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(medium);
    // Only the last matching breakpoint applies, so this one repeats the first.
    let narrow = small(640);
    narrow.add_setter(&inner, "collapsed", Some(&true.to_value()));
    narrow.add_setter(&outer, "collapsed", Some(&true.to_value()));
    let plus = glyph("plus", 18);
    narrow.add_setter(&add, "child", Some(&plus.to_value()));
    window.add_breakpoint(narrow);

    let view = Rc::new(View {
        window,
        tx,
        default_folder: Rc::new(RefCell::new(downloads)),
        settings: Cell::default(),
        toasts,
        pages,
        drop,
        greeting,
        outer,
        inner,
        list,
        search,
        menu,
        add,
        rows: RefCell::default(),
        items: RefCell::default(),
        selection: Cell::new(None),
        loaded: Cell::new(false),
        offline: Cell::new(false),
        flows,
        nav,
        inspector,
        reading: RefCell::default(),
    });
    view.nav.settings(Settings::default());
    view.arrange();
    bind(&view, app);
    view.send(Command::Load);
    glib::spawn_future_local(async move {
        while let Ok(event) = inbox.recv().await {
            view.event(event);
        }
    });
}
