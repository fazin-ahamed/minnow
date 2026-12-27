//! Everything about the selected transfer, led by its fish.
use crate::{
    engine::Item,
    fish::Fish,
    flow::{self, Flows},
    kit::*,
    nav::Filter,
    ui::{can_toggle, toggle_action},
};
use adw::{
    gtk::{self, glib},
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

struct FileRow {
    kind: gtk::Image,
    name: gtk::Label,
    detail: gtk::Label,
    bar: gtk::ProgressBar,
}

#[derive(Clone)]
struct FileEntry {
    index: usize,
    name: String,
    size: u64,
    skipped: bool,
}

pub struct Inspector {
    pub root: adw::ToolbarView,
    pub toggle: gtk::Button,
    pub remove: gtk::Button,
    pub reveal: gtk::Button,
    pub copy: gtk::Button,
    pub close: gtk::Button,
    toggle_text: gtk::Label,
    toggle_glyph: gtk::Image,
    fish: Fish,
    title: gtk::Label,
    percentage: gtk::Label,
    amount: gtk::Label,
    pieces: gtk::Label,
    state: gtk::Label,
    error: gtk::Label,
    tabs: gtk::Stack,
    chart: gtk::DrawingArea,
    flows: Flows,
    key: Rc<Cell<usize>>,
    waiting: gtk::Label,
    peak: gtk::Label,
    down: gtk::Label,
    up: gtk::Label,
    eta: gtk::Label,
    peers: gtk::Label,
    details: Vec<gtk::Label>,
    files: gtk::StringList,
    entries: Rc<RefCell<Vec<FileEntry>>>,
    progress: Rc<RefCell<Vec<u64>>>,
    visible: Rc<RefCell<HashMap<u32, FileRow>>>,
    current: Cell<Option<usize>>,
    tone: Cell<&'static str>,
}

fn fact(parent: &gtk::Box, name: &str) -> gtk::Label {
    let line = row(14);
    line.add_css_class("fact");
    line.append(&label(name, "quiet"));
    let value = label("", "body");
    truncate(&value);
    value.set_xalign(1.);
    line.append(&value);
    parent.append(&line);
    value
}

fn show_file(row: &FileRow, entry: &FileEntry, done: u64) {
    let detail = if entry.skipped {
        "Skipped".to_owned()
    } else if done >= entry.size {
        bytes(entry.size)
    } else {
        format!("{} of {}", bytes(done), bytes(entry.size))
    };
    set_text(&row.detail, &detail);
    let fraction = if entry.skipped {
        0.
    } else {
        (done as f64 / entry.size.max(1) as f64).min(1.)
    };
    if row.bar.fraction() != fraction {
        row.bar.set_fraction(fraction);
    }
}

impl Inspector {
    pub fn new(flows: &Flows) -> Self {
        let header = adw::HeaderBar::builder().show_title(false).build();
        let close = icon("x", "Close details");
        close.set_visible(false);
        let reveal = icon("folder-open", "Show in folder");
        let remove = icon("list-x", "Remove from Transfers");
        for button in [&close, &reveal, &remove] {
            header.pack_start(button);
        }

        let body = column(0);
        body.add_css_class("detail");
        let fish = Fish::new(300);
        fish.area.set_hexpand(true);
        body.append(&fish.area);

        let figures = row(12);
        figures.set_margin_top(18);
        let percentage = label("", "figure");
        figures.append(&percentage);
        let measure = column(1);
        measure.set_valign(gtk::Align::Center);
        measure.set_hexpand(true);
        let amount = label("", "body");
        amount.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let pieces = label("", "caption");
        pieces.set_ellipsize(gtk::pango::EllipsizeMode::End);
        measure.append(&amount);
        measure.append(&pieces);
        figures.append(&measure);
        let toggle_line = row(7);
        let toggle_glyph = glyph("pause", 16);
        let toggle_text = gtk::Label::new(Some("Pause"));
        toggle_line.append(&toggle_glyph);
        toggle_line.append(&toggle_text);
        let toggle = gtk::Button::builder()
            .child(&toggle_line)
            .css_classes(["primary"])
            .valign(gtk::Align::Center)
            .build();
        figures.append(&toggle);
        body.append(&figures);

        let title = label("", "title-3");
        title.set_wrap(true);
        title.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        title.set_lines(2);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);
        title.set_margin_top(14);
        body.append(&title);
        let state = label("", "state");
        state.set_margin_top(3);
        body.append(&state);
        let error = label("", "problem");
        error.set_wrap(true);
        error.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        error.set_lines(4);
        error.set_ellipsize(gtk::pango::EllipsizeMode::End);
        error.set_margin_top(10);
        body.append(&error);

        let tabs = stack();
        tabs.set_vhomogeneous(false);
        let switch = adw::ToggleGroup::builder()
            .homogeneous(true)
            .css_classes(["tabs"])
            .build();
        for (name, text) in [
            ("activity", "Activity"),
            ("files", "Files"),
            ("details", "Details"),
        ] {
            switch.add(adw::Toggle::builder().name(name).label(text).build());
        }
        switch.set_margin_top(18);
        switch.set_margin_bottom(14);
        body.append(&switch);

        let activity = column(0);
        let rates = row(18);
        rates.set_homogeneous(true);
        let metric = |image: &str, name: &str, class: &str| {
            let group = column(2);
            group.add_css_class(class);
            let heading = row(5);
            heading.append(&glyph(image, 14));
            heading.append(&label(name, "metric"));
            group.append(&heading);
            let speed = label("", "rate");
            group.append(&speed);
            rates.append(&group);
            speed
        };
        let down = metric("arrow-down", "Download", "tint-down");
        let up = metric("arrow-up", "Upload", "tint-up");
        activity.append(&rates);
        let key = Rc::new(Cell::new(0));
        let chart = flow::chart(flows, &key, 104, true);
        let plot = gtk::Overlay::new();
        plot.set_margin_top(12);
        plot.set_child(Some(&chart));
        let waiting = label("No recent traffic", "quiet waiting");
        waiting.set_halign(gtk::Align::Center);
        waiting.set_valign(gtk::Align::Center);
        plot.add_overlay(&waiting);
        activity.append(&plot);
        let timeline = row(10);
        timeline.set_margin_top(5);
        timeline.set_margin_bottom(8);
        timeline.append(&label("60 s ago", "caption"));
        let peak = label("", "caption");
        peak.set_hexpand(true);
        peak.set_xalign(0.5);
        timeline.append(&peak);
        timeline.append(&label("Now", "caption"));
        activity.append(&timeline);
        let eta = fact(&activity, "Time left");
        let peers = fact(&activity, "Connected peers");
        tabs.add_named(&activity, Some("activity"));

        let files = gtk::StringList::new(&[]);
        let entries: Rc<RefCell<Vec<FileEntry>>> = Default::default();
        let progress: Rc<RefCell<Vec<u64>>> = Default::default();
        let visible: Rc<RefCell<HashMap<u32, FileRow>>> = Default::default();
        tabs.add_named(
            &file_list(&files, &entries, &progress, &visible),
            Some("files"),
        );

        let about = column(0);
        let details = [
            "Save to",
            "Size",
            "Uploaded",
            "Share ratio",
            "Seeders connected",
            "Peers seen",
            "Info hash",
        ]
        .iter()
        .map(|name| fact(&about, name))
        .collect();
        let copy = icon("copy", "Copy info hash");
        about
            .last_child()
            .and_downcast::<gtk::Box>()
            .unwrap()
            .append(&copy);
        tabs.add_named(&about, Some("details"));
        switch.connect_active_name_notify(glib::clone!(
            #[weak]
            tabs,
            move |group| if let Some(name) = group.active_name() {
                tabs.set_visible_child_name(&name);
            }
        ));
        body.append(&tabs);

        let root = adw::ToolbarView::new();
        root.add_css_class("inspector");
        root.add_top_bar(&header);
        root.set_content(Some(&scroll(&body)));
        Self {
            root,
            toggle,
            remove,
            reveal,
            copy,
            close,
            toggle_text,
            toggle_glyph,
            fish,
            title,
            percentage,
            amount,
            pieces,
            state,
            error,
            tabs,
            chart,
            flows: flows.clone(),
            key,
            waiting,
            peak,
            down,
            up,
            eta,
            peers,
            details,
            files,
            entries,
            progress,
            visible,
            current: Cell::new(None),
            tone: Cell::new(""),
        }
    }

    pub fn clear(&self) {
        self.current.set(None);
        self.files.splice(0, self.files.n_items(), &[]);
    }

    fn list_files(&self, item: &Item) {
        let entries: Vec<_> = item
            .meta
            .file_infos
            .iter()
            .enumerate()
            .filter(|(_, file)| !file.attrs.padding)
            .map(|(index, file)| FileEntry {
                index,
                name: file.relative_filename.display().to_string(),
                size: file.len,
                skipped: item
                    .selected
                    .as_ref()
                    .is_some_and(|ids| ids.binary_search(&index).is_err()),
            })
            .collect();
        // Clear first so rows never bind against the previous transfer's files.
        self.files.splice(0, self.files.n_items(), &[]);
        self.entries.replace(entries);
        let entries = self.entries.borrow();
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        self.files.splice(0, 0, &names);
    }

    pub fn update(&self, item: &Item, stop: bool) {
        let changed = self.current.replace(Some(item.id)) != Some(item.id);
        let s = &item.stats;
        self.progress.replace(s.file_progress.clone());
        let saved = home(&item.folder);
        if changed {
            self.title.set_label(&item.name);
            self.title.set_tooltip_text(Some(&item.name));
            self.key.set(item.id);
            self.list_files(item);
        } else {
            let entries = self.entries.borrow();
            let progress = self.progress.borrow();
            for (position, row) in self.visible.borrow().iter() {
                if let Some(entry) = entries.get(*position as usize) {
                    show_file(row, entry, progress.get(entry.index).copied().unwrap_or(0));
                }
            }
        }
        let filter = Filter::of(item);
        self.fish.show(
            item.id,
            &item.pieces,
            fraction(item),
            item.active() || s.finished,
            s.finished,
        );
        let previous = self.tone.replace(filter.tone());
        if previous != filter.tone() {
            if !previous.is_empty() {
                self.root.remove_css_class(previous);
            }
            self.root.add_css_class(filter.tone());
        }
        set_text(&self.percentage, &percent(item));
        set_text(
            &self.amount,
            &if s.finished {
                bytes(s.total_bytes)
            } else {
                format!("{} of {}", bytes(s.progress_bytes), bytes(s.total_bytes))
            },
        );
        let pieces = match &item.pieces {
            Some(map) => format!(
                "{} of {}",
                map.iter().filter(|&&have| have).count(),
                count(map.len(), "piece", "pieces")
            ),
            None if item.active() => "Checking files".into(),
            None => String::new(),
        };
        set_text(&self.pieces, &pieces);
        self.fish.area.set_tooltip_text(Some(&format!(
            "Each scale is part of the torrent. {pieces}"
        )));
        self.fish
            .area
            .update_property(&[gtk::accessible::Property::Label(&format!(
                "{} complete, {pieces}",
                percent(item)
            ))]);
        set_text(&self.state, item.status());
        set_text(&self.error, s.error.as_deref().unwrap_or_default());
        self.error.set_visible(s.error.is_some());

        let (action, image) = toggle_action(item);
        self.toggle.set_visible(can_toggle(item, stop));
        self.toggle.set_sensitive(true);
        set_text(&self.toggle_text, action);
        set_glyph(&self.toggle_glyph, image);
        set_class(
            &self.toggle,
            "suggested-action",
            !item.active() && !s.finished,
        );

        let (d, u) = item.rates();
        let peak = self.flows.peak(item.id);
        self.waiting.set_visible(peak == 0);
        set_text(
            &self.peak,
            &if peak == 0 {
                String::new()
            } else {
                format!("Peak {}", speed(peak))
            },
        );
        if self.tabs.visible_child_name().as_deref() == Some("activity") {
            self.chart.queue_draw();
        }
        set_text(&self.down, &speed(d));
        set_text(&self.up, &speed(u));
        let time = if s.finished {
            "Complete".to_owned()
        } else if !item.active() {
            item.status().to_owned()
        } else {
            time_left(item).unwrap_or_else(|| "Estimating".into())
        };
        set_text(&self.eta, &time);
        let stats = s.live.as_ref().map(|l| &l.snapshot.peer_stats);
        let [live, seeds, connecting, seen] =
            stats.map_or([0; 4], |p| [p.live, p.live_seeders, p.connecting, p.seen]);
        set_text(
            &self.peers,
            &if connecting > 0 {
                format!("{live}, {connecting} connecting")
            } else {
                live.to_string()
            },
        );
        for (label, value) in self.details.iter().zip([
            saved,
            bytes(s.total_bytes),
            bytes(s.uploaded_bytes),
            format!(
                "{:.2}",
                s.uploaded_bytes as f64 / s.progress_bytes.max(1) as f64
            ),
            seeds.to_string(),
            seen.to_string(),
            item.hash.clone(),
        ]) {
            if label.text() != value {
                label.set_label(&value);
                label.set_tooltip_text(Some(&value));
            }
        }
    }
}

/// Only visible files get widgets, even in torrents with thousands of them.
fn file_list(
    names: &gtk::StringList,
    entries: &Rc<RefCell<Vec<FileEntry>>>,
    progress: &Rc<RefCell<Vec<u64>>>,
    visible: &Rc<RefCell<HashMap<u32, FileRow>>>,
) -> gtk::ScrolledWindow {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        let line = row(11);
        line.add_css_class("file");
        let image = glyph("file", 17);
        image.set_valign(gtk::Align::Center);
        line.append(&image);
        let text = column(4);
        text.set_hexpand(true);
        let top = row(10);
        let name = label("", "body");
        truncate(&name);
        // A nested file's own name matters more than its folders.
        name.set_ellipsize(gtk::pango::EllipsizeMode::Start);
        top.append(&name);
        top.append(&label("", "caption"));
        text.append(&top);
        text.append(&gtk::ProgressBar::new());
        line.append(&text);
        object
            .downcast_ref::<gtk::ListItem>()
            .unwrap()
            .set_child(Some(&line));
    });
    factory.connect_bind(glib::clone!(
        #[strong]
        entries,
        #[strong]
        progress,
        #[strong]
        visible,
        move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let entries = entries.borrow();
            let Some(entry) = entries.get(item.position() as usize) else {
                return;
            };
            let line = item.child().unwrap();
            let text = line.last_child().unwrap();
            let top = text.first_child().unwrap();
            let row = FileRow {
                kind: line.first_child().and_downcast().unwrap(),
                name: top.first_child().and_downcast().unwrap(),
                detail: top.last_child().and_downcast().unwrap(),
                bar: text.last_child().and_downcast().unwrap(),
            };
            set_glyph(&row.kind, kind(&entry.name));
            row.name.set_label(&entry.name);
            row.name.set_tooltip_text(Some(&entry.name));
            set_class(&line, "skipped", entry.skipped);
            let done = progress.borrow().get(entry.index).copied().unwrap_or(0);
            show_file(&row, entry, done);
            visible.borrow_mut().insert(item.position(), row);
        }
    ));
    factory.connect_unbind(glib::clone!(
        #[strong]
        visible,
        move |_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            visible.borrow_mut().remove(&item.position());
        }
    ));
    let list = gtk::ListView::new(
        Some(gtk::NoSelection::new(Some(names.clone()))),
        Some(factory),
    );
    list.add_css_class("files");
    let scroll = scroll(&list);
    scroll.set_min_content_height(230);
    scroll
}
