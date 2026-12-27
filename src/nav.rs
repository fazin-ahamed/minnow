//! The sidebar: filters on top, live traffic and speed controls below.
use crate::{
    connections::Connections,
    engine::Item,
    fish::Fish,
    flow::{self, Flows},
    kit::*,
    traffic::{Mode, Settings},
};
use adw::{gtk, prelude::*};
use librqbit::TorrentStatsState as State;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Filter {
    #[default]
    All,
    Downloading,
    Seeding,
    Paused,
    Finished,
    Attention,
}
impl Filter {
    const EVERY: [(Self, &str, &str); 6] = [
        (Self::All, "All transfers", "layers"),
        (Self::Downloading, "Downloading", "arrow-down"),
        (Self::Seeding, "Seeding", "arrow-up"),
        (Self::Paused, "Paused", "pause"),
        (Self::Finished, "Finished", "check"),
        (Self::Attention, "Needs attention", "circle-alert"),
    ];
    pub fn of(item: &Item) -> Self {
        match (&item.stats.state, item.stats.finished) {
            (State::Error, _) => Self::Attention,
            (State::Paused, true) => Self::Finished,
            (State::Paused, false) => Self::Paused,
            (State::Live, true) => Self::Seeding,
            _ => Self::Downloading,
        }
    }
    pub fn accepts(self, item: &Item) -> bool {
        self == Self::All || self == Self::of(item)
    }
    /// The CSS class that colours this state everywhere it appears.
    pub fn tone(self) -> &'static str {
        match self {
            Self::Downloading | Self::All => "is-down",
            Self::Seeding => "is-seed",
            Self::Paused => "is-idle",
            Self::Finished => "is-done",
            Self::Attention => "is-bad",
        }
    }
}

const MODES: [(Mode, &str, &str); 3] = [
    (Mode::Balanced, "scale", "Eases off for other apps"),
    (Mode::Maximum, "zap", "Uses all available speed"),
    (Mode::Quiet, "moon", "1 MB/s down for 30 min"),
];

pub struct Nav {
    pub root: adw::ToolbarView,
    pub filters: gtk::ListBox,
    pub modes: adw::ToggleGroup,
    pub limits: gtk::Button,
    pub connections: Connections,
    limit_text: gtk::Label,
    counts: Vec<gtk::Label>,
    rows: Vec<gtk::ListBoxRow>,
    mode_name: gtk::Label,
    mode_note: gtk::Label,
    chart: gtk::DrawingArea,
    down: gtk::Label,
    up: gtk::Label,
}

/// One line in the lower menu: glyph, name and current value.
pub fn setting(name: &str, value: &str, icon: &gtk::Image) -> (gtk::Button, gtk::Label) {
    let line = row(10);
    line.append(icon);
    line.append(&label(name, "body"));
    let value = label(value, "value");
    value.set_hexpand(true);
    value.set_xalign(1.);
    value.set_ellipsize(gtk::pango::EllipsizeMode::End);
    line.append(&value);
    let button = gtk::Button::builder()
        .child(&line)
        .css_classes(["flat", "setting"])
        .build();
    (button, value)
}

impl Nav {
    pub fn new(tx: &Tx, flows: &Flows) -> Self {
        let brand = row(9);
        brand.set_margin_start(8);
        let mark = Fish::new(38);
        mark.fill(1.);
        mark.area.set_valign(gtk::Align::Center);
        brand.append(&mark.area);
        brand.append(&label("Minnow", "brand"));
        let header = adw::HeaderBar::builder().show_title(false).build();
        header.pack_start(&brand);

        let filters = gtk::ListBox::new();
        filters.add_css_class("filters");
        let mut counts = Vec::new();
        let mut rows = Vec::new();
        for (filter, name, image) in Filter::EVERY {
            let line = row(11);
            line.append(&glyph(image, 17));
            let text = label(name, "body");
            text.set_hexpand(true);
            line.append(&text);
            let count = label("", "count");
            line.append(&count);
            let entry = gtk::ListBoxRow::builder()
                .child(&line)
                .visible(filter != Filter::Attention)
                .build();
            filters.append(&entry);
            counts.push(count);
            rows.push(entry);
        }
        filters.select_row(rows.first());

        let traffic = column(0);
        let rates = row(8);
        rates.add_css_class("rates");
        let rate = |image: &str, class: &str, name: &str| {
            let group = row(5);
            group.add_css_class(class);
            group.append(&glyph(image, 15));
            let value = label("0 B/s", "rate");
            group.append(&value);
            group.set_tooltip_text(Some(name));
            rates.append(&group);
            value
        };
        let down = rate("arrow-down", "tint-down", "Total download speed");
        let up = rate("arrow-up", "tint-up", "Total upload speed");
        down.set_hexpand(true);
        traffic.append(&rates);
        let chart = flow::chart(flows, &Rc::new(Cell::new(flow::TOTAL)), 46, false);
        traffic.append(&chart);

        let modes = adw::ToggleGroup::builder().homogeneous(true).build();
        for (mode, image, detail) in MODES {
            modes.add(
                adw::Toggle::builder()
                    .name(mode.name())
                    .tooltip(format!("{}: {}", mode.name(), detail.to_lowercase()))
                    .child(&glyph(image, 17))
                    .build(),
            );
        }
        let mode_name = label("", "heading");
        let mode_note = label("", "caption");
        mode_note.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let speed = column(2);
        speed.add_css_class("speed");
        speed.append(&modes);
        mode_name.set_margin_top(8);
        speed.append(&mode_name);
        speed.append(&mode_note);

        let connections = Connections::new(tx);
        let (limits, limit_text) = setting("Limits", "Unlimited", &glyph("sliders-horizontal", 17));
        describe(&limits, "Change speed limits and seeding");
        let menu = column(1);
        menu.add_css_class("menu");
        menu.append(&connections.button);
        menu.append(&limits);

        let lower = column(0);
        lower.append(&traffic);
        lower.append(&speed);
        lower.append(&menu);
        let root = adw::ToolbarView::new();
        root.add_css_class("nav");
        root.add_top_bar(&header);
        root.set_content(Some(&scroll(&filters)));
        root.add_bottom_bar(&lower);
        Self {
            root,
            filters,
            modes,
            limits,
            connections,
            limit_text,
            counts,
            rows,
            mode_name,
            mode_note,
            chart,
            down,
            up,
        }
    }

    pub fn chosen(row: Option<&gtk::ListBoxRow>) -> Filter {
        row.and_then(|row| Filter::EVERY.get(row.index() as usize))
            .map(|entry| entry.0)
            .unwrap_or_default()
    }
    pub fn reset(&self) {
        self.filters.select_row(self.rows.first());
    }

    pub fn update(&self, items: &[Item]) {
        for ((filter, ..), (count, row)) in Filter::EVERY
            .into_iter()
            .zip(self.counts.iter().zip(&self.rows))
        {
            let total = items.iter().filter(|item| filter.accepts(item)).count();
            set_text(
                count,
                &if total == 0 {
                    String::new()
                } else {
                    total.to_string()
                },
            );
            if filter == Filter::Attention {
                row.set_visible(total > 0);
                if total == 0 && row.is_selected() {
                    self.reset();
                }
            }
        }
    }
    pub fn traffic(&self, down: u64, up: u64) {
        set_text(&self.down, &speed(down));
        set_text(&self.up, &speed(up));
        if self.chart.is_mapped() {
            self.chart.queue_draw();
        }
    }
    pub fn settings(&self, settings: Settings) {
        let name = settings.mode.name();
        if self.modes.active_name().as_deref() != Some(name) {
            self.modes.set_active_name(Some(name));
        }
        set_text(&self.mode_name, name);
        if let Some((.., detail)) = MODES.iter().find(|entry| entry.0 == settings.mode) {
            set_text(&self.mode_note, detail);
        }
        set_text(
            &self.limit_text,
            &match (settings.down, settings.up) {
                (0, 0) => "Unlimited".into(),
                (0, up) => format!("{} up", speed(up.into())),
                (down, _) => format!("{} down", speed(down.into())),
            },
        );
    }
    pub fn mode(&self) -> Option<Mode> {
        let name = self.modes.active_name()?;
        MODES
            .iter()
            .map(|entry| entry.0)
            .find(|mode| mode.name() == name)
    }
}

/// Load the bundled typeface, falling back to the system face if that fails.
#[cfg(not(target_os = "macos"))]
pub fn fonts(widget: &impl IsA<gtk::Widget>) {
    let Some(map) = widget.pango_context().font_map() else {
        return;
    };
    let folder = gtk::glib::user_cache_dir().join("minnow/fonts");
    let _ = std::fs::create_dir_all(&folder);
    macro_rules! load {
        ($($name:literal)*) => {$(
            let data = include_bytes!(concat!("fonts/", $name, ".ttf"));
            let path = folder.join(concat!($name, ".ttf"));
            if std::fs::metadata(&path).map_or(true, |m| m.len() != data.len() as u64) {
                let _ = std::fs::write(&path, data);
            }
            if let Err(err) = pango::prelude::FontMapExt::add_font_file(&map, &path) {
                eprintln!("Cannot load {}: {err}", $name);
            }
        )*};
    }
    load!("FunnelSans-Regular" "FunnelSans-Medium" "FunnelSans-SemiBold" "FunnelSans-Bold"
          "FunnelDisplay-SemiBold" "FunnelDisplay-Bold");
}
