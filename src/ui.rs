use crate::{
    add,
    connections::Connections,
    engine::{Command, Event, Item, Source},
    inspector::Inspector,
    traffic::{Mode, Settings},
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

pub type Tx = async_channel::Sender<Command>;
pub fn source(f: &gio::File) -> Source {
    f.path()
        .map(Source::File)
        .unwrap_or_else(|| Source::Magnet(f.uri().to_string()))
}
pub fn row(gap: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, gap)
}
pub fn column(gap: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, gap)
}
pub fn margins(widget: &impl IsA<gtk::Widget>, n: i32) {
    widget.set_margin_top(n);
    widget.set_margin_bottom(n);
    widget.set_margin_start(n);
    widget.set_margin_end(n);
}
pub fn label(value: &str, class: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(value)
        .xalign(0.)
        .css_classes([class])
        .build()
}
pub fn truncate(label: &gtk::Label) {
    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    label.set_hexpand(true);
    label.set_width_chars(1);
}
pub fn set_text(label: &gtk::Label, text: &str) {
    if label.text() != text {
        label.set_label(text);
    }
}
pub fn icon(name: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(name)
        .tooltip_text(tooltip)
        .css_classes(["flat"])
        .valign(gtk::Align::Center)
        .build()
}
pub fn stack() -> gtk::Stack {
    gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(160)
        .vexpand(true)
        .build()
}
pub fn scroll(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(child)
        .build()
}
pub fn bytes(value: u64) -> String {
    let mut size = value as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if size < 1000. || unit == "TB" {
            return if size.fract() < 0.05 || size >= 100. {
                format!("{size:.0} {unit}")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1000.;
    }
    unreachable!()
}
pub fn speed(rate: u64) -> String {
    format!("{}/s", bytes(rate))
}
pub fn fraction(item: &Item) -> f64 {
    (item.stats.progress_bytes as f64 / item.stats.total_bytes.max(1) as f64).min(1.)
}
pub fn progress(bar: &gtk::ProgressBar, item: &Item) {
    let fraction = fraction(item);
    if bar.fraction() != fraction {
        bar.set_fraction(fraction);
    }
    if item.active() || item.stats.finished {
        bar.remove_css_class("stopped")
    } else {
        bar.add_css_class("stopped")
    }
}

pub fn fish(size: i32) -> gtk::Image {
    let img = gtk::Image::new();
    img.set_pixel_size(size);
    let update = glib::clone!(
        #[weak]
        img,
        move |theme: &adw::StyleManager| {
            let text = include_str!("fish.svg").replace(
                "currentColor",
                if theme.is_dark() {
                    "#83e6b1"
                } else {
                    "#08766e"
                },
            );
            let svg = gtk::Svg::from_bytes(&glib::Bytes::from_owned(text.into_bytes()));
            img.set_paintable(Some(&svg));
        }
    );
    let theme = adw::StyleManager::default();
    update(&theme);
    theme.connect_dark_notify(update);
    img
}

struct TransferRow {
    id: usize,
    row: gtk::ListBoxRow,
    status: gtk::Label,
    percentage: gtk::Label,
    bar: gtk::ProgressBar,
}
impl TransferRow {
    fn new(item: &Item) -> Self {
        let content = column(7);
        let name = label(&item.name, "filename");
        truncate(&name);
        name.set_tooltip_text(Some(&item.name));
        content.append(&name);
        let line = row(4);
        let status = label("", "quiet");
        truncate(&status);
        status.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let percentage = label("", "quiet");
        line.append(&status);
        line.append(&percentage);
        content.append(&line);
        let bar = gtk::ProgressBar::new();
        content.append(&bar);
        let row = gtk::ListBoxRow::builder().child(&content).build();
        Self {
            id: item.id,
            row,
            status,
            percentage,
            bar,
        }
    }
    fn update(&self, item: &Item) {
        let (down, up) = item.rates();
        if item.active() && (down > 0 || up > 0) {
            let rate = if item.stats.finished {
                format!("↑ {}", speed(up))
            } else {
                format!("↓ {}", speed(down))
            };
            set_text(&self.status, &format!("{}   ·   {rate}", item.status()));
        } else {
            set_text(&self.status, item.status());
        }
        set_text(
            &self.percentage,
            &format!("{}%", (fraction(item) * 100.) as u32),
        );
        progress(&self.bar, item);
    }
}

struct View {
    window: adw::ApplicationWindow,
    tx: Tx,
    default_folder: Rc<RefCell<PathBuf>>,
    settings: Cell<Settings>,
    toasts: adw::ToastOverlay,
    pages: gtk::Stack,
    split: adw::NavigationSplitView,
    list: gtk::ListBox,
    search: gtk::SearchEntry,
    count: gtk::Label,
    add: gtk::Button,
    rows: RefCell<Vec<TransferRow>>,
    items: RefCell<Vec<Item>>,
    selection: Cell<Option<usize>>,
    inspector: Inspector,
    menu: gtk::MenuButton,
    modes: Vec<gtk::Button>,
    connections: Connections,
    totals: gtk::Label,
    reading: RefCell<Option<adw::AlertDialog>>,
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
        for (row, item) in self.rows.borrow().iter().zip(self.items.borrow().iter()) {
            row.row
                .set_visible(query.is_empty() || item.name.to_lowercase().contains(&query));
        }
    }
    fn queue(&self, items: Vec<Item>) {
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
                    let entry = TransferRow::new(item);
                    self.list.insert(&entry.row, index as i32);
                    rows.insert(index, entry);
                }
            }
            self.count.set_label(&items.len().to_string());
            self.add.set_visible(!items.is_empty());
            self.pages
                .set_visible_child_name(if items.is_empty() { "empty" } else { "queue" });
        }
        let (mut down, mut up) = (0, 0);
        for (entry, item) in rows.iter().zip(&items) {
            entry.update(item);
            let (d, u) = item.rates();
            down += d;
            up += u;
        }
        set_text(
            &self.totals,
            &format!("↓  {}     ↑  {}", speed(down), speed(up)),
        );
        let index = items
            .iter()
            .position(|i| Some(i.id) == self.selection.get())
            .unwrap_or(0);
        self.selection.set(items.get(index).map(|i| i.id));
        let target = rows.get(index).map(|r| r.row.clone());
        drop(rows);
        self.items.replace(items);
        if changed {
            self.filter();
        }
        if let Some(target) = target {
            if !target.is_selected() {
                self.list.select_row(Some(&target));
            }
            self.display();
        } else {
            self.inspector.clear();
            self.split.set_show_content(false);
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
                let waiting = self.connections.update(&links, limited, multipath);
                if waiting {
                    self.pages.set_visible_child_name("offline");
                    self.add.set_visible(false);
                    set_text(&self.totals, "↓  0 B/s     ↑  0 B/s");
                } else if self.pages.visible_child_name().as_deref() == Some("offline") {
                    let empty = self.items.borrow().is_empty();
                    self.pages
                        .set_visible_child_name(if empty { "empty" } else { "queue" });
                    self.add.set_visible(!empty);
                }
                if open {
                    self.connections
                        .open(&self.window, &self.tx, &links, multipath);
                }
            }
            Event::Queue(items) => self.queue(items),
            Event::Settings(settings) => {
                self.settings.set(settings);
                self.menu.set_label(settings.mode.name());
                for button in &self.modes {
                    if button.widget_name() == settings.mode.name() {
                        button.add_css_class("chosen");
                    } else {
                        button.remove_css_class("chosen");
                    }
                }
            }
            Event::Select(id) => {
                self.search.set_text("");
                self.selection.set(Some(id));
                self.split.set_show_content(true);
            }
            Event::Reading(magnet) => {
                if magnet {
                    let dialog = adw::AlertDialog::new(
                        Some("Fetching file list"),
                        Some("Waiting for peers to share torrent metadata…"),
                    );
                    let spinner = gtk::Spinner::builder()
                        .spinning(true)
                        .height_request(28)
                        .build();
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
        let content = column(12);
        let cap = |name: &str, value: u32| {
            let line = row(12);
            let label = label(name, "body");
            label.set_hexpand(true);
            line.append(&label);
            let input = gtk::SpinButton::with_range(0., 4_000., 0.1);
            input.set_digits(1);
            input.set_value(value as f64 / 1e6);
            line.append(&input);
            content.append(&line);
            input
        };
        let down = cap("Download", conf.down);
        let up = cap("Upload", conf.up);
        let seed = gtk::CheckButton::with_label("Stop seeding when complete");
        seed.set_active(conf.stop_when_done);
        content.append(&seed);
        let dialog = adw::AlertDialog::builder()
            .heading("Transfer limits")
            .body("Set maximum rates in MB/s. Use 0 for unlimited.")
            .extra_child(&content)
            .default_response("save")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        let tx = self.tx.clone();
        dialog.choose(
            Some(&self.window),
            None::<&gio::Cancellable>,
            move |value| {
                if value == "save" {
                    let _ = tx.try_send(Command::Configure(Settings {
                        mode: conf.mode,
                        down: (down.value() * 1e6).round() as u32,
                        up: (up.value() * 1e6).round() as u32,
                        stop_when_done: seed.is_active(),
                    }));
                }
            },
        );
    }
}

fn bind(view: &Rc<View>, app: &adw::Application) {
    let v = view;
    view.add.connect_clicked(glib::clone!(
        #[weak]
        v,
        move |_| add::prompt(&v.window, &v.tx, "")
    ));
    view.search.connect_search_changed(glib::clone!(
        #[weak]
        v,
        move |_| v.filter()
    ));
    view.list.connect_row_selected(glib::clone!(
        #[weak]
        v,
        move |_, row| {
            if let Some(row) = row
                && let Ok(rows) = v.rows.try_borrow()
                && let Some(id) = rows.get(row.index() as usize).map(|r| r.id)
            {
                if v.selection.replace(Some(id)) != Some(id) {
                    v.display();
                }
            }
        }
    ));
    view.list.connect_row_activated(glib::clone!(
        #[weak]
        v,
        move |_, _| v.split.set_show_content(true)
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
                    "find" if !v.items.borrow().is_empty() => {
                        v.split.set_show_content(false);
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
                if key == gdk::Key::space && v.list.focus_child().is_some() {
                    v.toggle();
                    return glib::Propagation::Stop;
                }
                if key == gdk::Key::Escape && v.split.is_collapsed() && v.split.shows_content() {
                    v.split.set_show_content(false);
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        }
    ));
    view.window.add_controller(keys);
    let drop = gtk::DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
    drop.set_types(&[gio::File::static_type(), String::static_type()]);
    drop.connect_enter(glib::clone!(
        #[weak]
        v,
        #[upgrade_or]
        gdk::DragAction::empty(),
        move |_, _, _| {
            v.pages.add_css_class("dragging");
            gdk::DragAction::COPY
        }
    ));
    drop.connect_leave(glib::clone!(
        #[weak]
        v,
        move |_| v.pages.remove_css_class("dragging")
    ));
    drop.connect_drop(glib::clone!(
        #[weak]
        v,
        #[upgrade_or]
        false,
        move |_, value, _, _| {
            v.pages.remove_css_class("dragging");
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
        .width_request(380)
        .height_request(480)
        .default_width(990)
        .default_height(658)
        .build();
    window.add_css_class("minnow");
    let theme = adw::StyleManager::default();
    let follow = glib::clone!(
        #[weak]
        window,
        move |t: &adw::StyleManager| {
            if t.is_dark() {
                window.add_css_class("night");
            } else {
                window.remove_css_class("night");
            }
            window.queue_draw();
        }
    );
    follow(&theme);
    theme.connect_dark_notify(follow);
    let toasts = adw::ToastOverlay::new();
    window.set_content(Some(&toasts));
    let layout = adw::ToolbarView::new();
    toasts.set_child(Some(&layout));
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
    let brand = row(9);
    brand.append(&fish(32));
    let wordmark = label("Minnow", "brand");
    brand.append(&wordmark);
    header.pack_start(&brand);
    let settings = icon("preferences-system-symbolic", "Transfer limits");
    header.pack_end(&settings);
    let add = gtk::Button::new();
    add.set_tooltip_text(Some("Add torrent"));
    add.set_child(Some(
        &adw::ButtonContent::builder()
            .label("Add torrent")
            .icon_name("list-add-symbolic")
            .build(),
    ));
    add.add_css_class("suggested-action");
    add.set_visible(false);
    header.pack_end(&add);
    layout.add_top_bar(&header);
    let pages = stack();
    layout.set_content(Some(&pages));
    pages.add_named(&add::empty(&window, &tx), Some("empty"));
    let offline=adw::StatusPage::builder().icon_name("network-offline-symbolic")
        .title("Waiting for a selected connection")
        .description("Transfers will resume when a link returns. You can also change your connections below.").build();
    pages.add_named(&offline, Some("offline"));
    let side = column(10);
    let headings = row(9);
    margins(&headings, 20);
    headings.set_margin_bottom(4);
    headings.append(&label("Transfers", "title-2"));
    let count = label("", "quiet");
    headings.append(&count);
    side.append(&headings);
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Find a transfer")
        .margin_start(18)
        .margin_end(18)
        .build();
    side.append(&search);
    let list = gtk::ListBox::new();
    list.add_css_class("transfer-list");
    list.set_placeholder(Some(&label("No matching transfers", "quiet")));
    side.append(&scroll(&list));
    let inspector = Inspector::new();
    let split = adw::NavigationSplitView::builder()
        .min_sidebar_width(275.)
        .max_sidebar_width(425.)
        .sidebar_width_fraction(0.36)
        .sidebar(&adw::NavigationPage::new(&side, "Transfers"))
        .content(&adw::NavigationPage::new(&inspector.root, "Details"))
        .build();
    let small = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 740px").unwrap());
    small.add_setter(&split, "collapsed", Some(&true.to_value()));
    small.add_setter(&wordmark, "visible", Some(&false.to_value()));
    let plus = gtk::Image::from_icon_name("list-add-symbolic");
    small.add_setter(&add, "child", Some(&plus.to_value()));
    let back = icon("go-previous-symbolic", "Back to transfers");
    header.pack_start(&back);
    let update = glib::clone!(
        #[weak]
        back,
        #[weak]
        split,
        #[weak]
        pages,
        move || back.set_visible(
            split.is_collapsed()
                && split.shows_content()
                && pages.visible_child_name().as_deref() == Some("queue")
        )
    );
    back.connect_clicked(glib::clone!(
        #[weak]
        split,
        move |_| split.set_show_content(false)
    ));
    update();
    split.connect_collapsed_notify(glib::clone!(
        #[strong]
        update,
        move |_| update()
    ));
    split.connect_show_content_notify(glib::clone!(
        #[strong]
        update,
        move |_| update()
    ));
    pages.connect_visible_child_name_notify(move |_| update());
    pages.add_named(&split, Some("queue"));

    let footer = row(12);
    footer.add_css_class("footer");
    let options = column(3);
    options.add_css_class("modes");
    let popover = gtk::Popover::builder().child(&options).build();
    let menu = gtk::MenuButton::builder()
        .label("Balanced")
        .direction(gtk::ArrowType::Up)
        .popover(&popover)
        .build();
    footer.append(&menu);
    let connections = Connections::new(&tx);
    footer.append(&connections.button);
    small.add_setter(&connections.name, "visible", Some(&false.to_value()));
    window.add_breakpoint(small);
    let totals = label("↓  0 B/s     ↑  0 B/s", "quiet");
    truncate(&totals);
    totals.set_xalign(1.);
    totals.set_hexpand(true);
    footer.append(&totals);
    layout.add_bottom_bar(&footer);
    let modes = vec![gtk::Button::new(), gtk::Button::new(), gtk::Button::new()];
    let view = Rc::new(View {
        window,
        tx,
        default_folder: Rc::new(RefCell::new(downloads)),
        settings: Cell::default(),
        toasts,
        pages,
        split,
        list,
        search,
        count,
        add,
        rows: RefCell::default(),
        items: RefCell::default(),
        selection: Cell::new(None),
        inspector,
        menu,
        modes,
        connections,
        totals,
        reading: RefCell::default(),
    });
    for ((mode, detail), button) in [
        (Mode::Balanced, "Ease off when other traffic rises"),
        (Mode::Maximum, "Use bandwidth up to your limits"),
        (Mode::Quiet, "1 MB/s down, 128 KB/s up for 30 minutes"),
    ]
    .into_iter()
    .zip(&view.modes)
    {
        button.set_widget_name(mode.name());
        button.add_css_class("flat");
        let group = column(3);
        group.append(&label(mode.name(), "heading"));
        group.append(&label(detail, "caption"));
        button.set_child(Some(&group));
        button.connect_clicked(glib::clone!(
            #[weak]
            view,
            move |_| {
                view.menu.popdown();
                view.send(Command::Configure(Settings {
                    mode,
                    ..view.settings.get()
                }));
            }
        ));
        options.append(button);
    }
    settings.connect_clicked(glib::clone!(
        #[weak]
        view,
        move |_| view.limits()
    ));
    bind(&view, app);
    view.send(Command::Load);
    glib::spawn_future_local(async move {
        while let Ok(event) = inbox.recv().await {
            view.event(event);
        }
    });
}
