use crate::{engine::Item, ui::*};
use adw::{
    gtk::{self, glib},
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    time::Instant,
};

pub struct Inspector {
    pub root: gtk::Widget,
    pub toggle: gtk::Button,
    pub remove: gtk::Button,
    pub reveal: gtk::Button,
    title: gtk::Label,
    summary: gtk::Label,
    bar: gtk::ProgressBar,
    fill: adw::TimedAnimation,
    waiting: gtk::Label,
    tabs: gtk::Stack,
    chart: gtk::DrawingArea,
    history: Rc<RefCell<History>>,
    down: gtk::Label,
    up: gtk::Label,
    eta: gtk::Label,
    peers: gtk::Label,
    folder: gtk::Label,
    peer_values: Vec<gtk::Label>,
    files: gtk::StringList,
    current: Cell<Option<usize>>,
}

#[derive(Default)]
struct History {
    samples: VecDeque<(Instant, u64, u64)>,
}

fn chart(history: Rc<RefCell<History>>) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_height(112)
        .vexpand(true)
        .build();
    area.set_draw_func(move |_, ctx, w, h| {
        let history = history.borrow();
        let (w, h) = (w as f64, h as f64);
        let night = adw::StyleManager::default().is_dark();
        let fg = if night { 1. } else { 0. };
        ctx.set_source_rgba(fg, fg, fg, 0.1);
        ctx.set_line_width(1.);
        for i in 0..=4 {
            let y = ((h - 1.) * i as f64 / 4.).floor() + 0.5;
            ctx.move_to(0., y);
            ctx.line_to(w, y);
        }
        let _ = ctx.stroke();
        let Some(&(end, _, _)) = history.samples.back() else {
            return;
        };
        let peak = history
            .samples
            .iter()
            .map(|(_, d, u)| (*d).max(*u))
            .max()
            .unwrap_or(0)
            .max(1024) as f64;
        let colors = if night {
            [(0.51, 0.90, 0.69), (0.56, 0.79, 0.97)]
        } else {
            [(0.03, 0.46, 0.43), (0.14, 0.38, 0.60)]
        };
        for (idx, (r, g, b)) in colors.into_iter().enumerate() {
            let mut first = None;
            for &(t, d, u) in &history.samples {
                let x = w * (1. - end.duration_since(t).as_secs_f64() / 60.);
                let y = h - 2. - (h - 6.) * (if idx == 0 { d } else { u }) as f64 / peak;
                if first.is_none() {
                    first = Some(x);
                    ctx.move_to(x, y);
                } else {
                    ctx.line_to(x, y);
                }
            }
            ctx.set_line_width(2.);
            ctx.set_source_rgb(r, g, b);
            let _ = ctx.stroke_preserve();
            ctx.line_to(w, h);
            ctx.line_to(first.unwrap_or(w), h);
            let fill = gtk::cairo::LinearGradient::new(0., 0., 0., h);
            fill.add_color_stop_rgba(0., r, g, b, 0.22);
            fill.add_color_stop_rgba(1., r, g, b, 0.);
            let _ = ctx.set_source(fill);
            let _ = ctx.fill();
        }
    });
    area
}

fn fact(parent: &gtk::Box, name: &str) -> gtk::Label {
    let line = row(14);
    line.add_css_class("facts");
    line.append(&label(name, "quiet"));
    let value = label("", "body");
    truncate(&value);
    value.set_xalign(1.);
    line.append(&value);
    parent.append(&line);
    value
}
fn file_view() -> (gtk::ScrolledWindow, gtk::StringList) {
    let names = gtk::StringList::new(&[]);
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, o| {
        let value = label("", "facts");
        truncate(&value);
        o.downcast_ref::<gtk::ListItem>()
            .unwrap()
            .set_child(Some(&value));
    });
    factory.connect_bind(|_, o| {
        let item = o.downcast_ref::<gtk::ListItem>().unwrap();
        let value = item.child().and_downcast::<gtk::Label>().unwrap();
        let name = item
            .item()
            .and_downcast::<gtk::StringObject>()
            .unwrap()
            .string();
        value.set_label(&name);
        value.set_tooltip_text(Some(&name));
    });
    let list = gtk::ListView::new(
        Some(gtk::NoSelection::new(Some(names.clone()))),
        Some(factory),
    );
    list.add_css_class("background");
    (scroll(&list), names)
}

impl Inspector {
    pub fn new() -> Self {
        let body = column(12);
        margins(&body, 22);
        body.add_css_class("detail");
        let top = row(8);
        let title = label("", "title-2");
        truncate(&title);
        top.append(&title);
        let toggle = icon("media-playback-pause-symbolic", "Pause");
        toggle.set_css_classes(&["circular"]);
        let reveal = icon("folder-open-symbolic", "Show in folder");
        let remove = icon("list-remove-symbolic", "Remove from Transfers");
        for button in [&toggle, &reveal, &remove] {
            top.append(button);
        }
        body.append(&top);
        let summary = label("", "quiet");
        summary.set_wrap(true);
        summary.set_lines(3);
        summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
        body.append(&summary);
        let bar = gtk::ProgressBar::new();
        let target = adw::CallbackAnimationTarget::new(glib::clone!(
            #[weak]
            bar,
            move |value| bar.set_fraction(value)
        ));
        let fill = adw::TimedAnimation::new(&bar, 0., 0., 200, target);
        fill.set_easing(adw::Easing::Linear);
        body.append(&bar);
        let tabs = stack();
        let switch = gtk::StackSwitcher::new();
        switch.add_css_class("tabs");
        switch.set_stack(Some(&tabs));
        switch.set_margin_top(8);
        body.append(&switch);
        body.append(&tabs);

        let activity = column(6);
        let rates = row(18);
        rates.set_homogeneous(true);
        let metric = |name: &str, class: &str| {
            let group = column(5);
            group.add_css_class(class);
            group.append(&label(name, "body"));
            let speed = label("", "rate");
            group.append(&speed);
            rates.append(&group);
            speed
        };
        let down = metric("↓  Download", "download");
        let up = metric("↑  Upload", "upload");
        activity.append(&rates);
        let history = Rc::new(RefCell::new(History::default()));
        let chart = chart(history.clone());
        let plot = gtk::Overlay::new();
        plot.set_margin_top(6);
        plot.set_child(Some(&chart));
        let waiting = label("No recent traffic", "quiet");
        waiting.set_halign(gtk::Align::Center);
        waiting.set_valign(gtk::Align::Center);
        waiting.add_css_class("waiting");
        plot.add_overlay(&waiting);
        activity.append(&plot);
        let timeline = row(10);
        timeline.append(&label("60 s ago", "caption"));
        let now = label("Now", "caption");
        now.set_xalign(1.);
        now.set_hexpand(true);
        timeline.append(&now);
        timeline.add_css_class("quiet");
        activity.append(&timeline);
        let eta = fact(&activity, "Time left");
        let peers = fact(&activity, "Connected peers");
        let folder = fact(&activity, "Save to");
        tabs.add_titled(&scroll(&activity), Some("activity"), "Activity");
        let (file_list, files) = file_view();
        tabs.add_titled(&file_list, Some("files"), "Files");
        let peer_box = column(4);
        let peer_values = [
            "Connected",
            "Seeders",
            "Connecting",
            "Peers seen",
            "Uploaded",
            "Info hash",
        ]
        .iter()
        .map(|s| fact(&peer_box, s))
        .collect();
        tabs.add_titled(&scroll(&peer_box), Some("peers"), "Peers");
        Self {
            root: body.upcast(),
            title,
            summary,
            bar,
            fill,
            waiting,
            tabs,
            toggle,
            reveal,
            remove,
            down,
            up,
            eta,
            peers,
            folder,
            chart,
            history,
            current: Cell::new(None),
            files,
            peer_values,
        }
    }

    pub fn clear(&self) {
        self.current.set(None);
        self.history.borrow_mut().samples.clear();
        self.files.splice(0, self.files.n_items(), &[]);
    }
    pub fn update(&self, item: &Item, stop: bool) {
        let changed = self.current.replace(Some(item.id)) != Some(item.id);
        let s = &item.stats;
        if changed {
            self.title.set_label(&item.name);
            self.title.set_tooltip_text(Some(&item.name));
            self.folder.set_label(&item.folder.display().to_string());
            self.folder
                .set_tooltip_text(Some(&item.folder.display().to_string()));
            self.history.borrow_mut().samples.clear();
            let names: Vec<String> = item
                .meta
                .file_infos
                .iter()
                .enumerate()
                .filter(|(_, file)| !file.attrs.padding)
                .map(|(i, file)| {
                    let suffix = if item
                        .selected
                        .as_ref()
                        .is_some_and(|ids| ids.binary_search(&i).is_err())
                    {
                        "  ·  Skipped"
                    } else {
                        ""
                    };
                    format!(
                        "{}   ·   {}{}",
                        file.relative_filename.display(),
                        bytes(file.len),
                        suffix
                    )
                })
                .collect();
            self.files.splice(
                0,
                self.files.n_items(),
                &names.iter().map(String::as_str).collect::<Vec<_>>(),
            );
        }
        let pct = fraction(item);
        let summary = if let Some(err) = &s.error {
            err.clone()
        } else {
            format!(
                "{}   ·   {} of {}   ·   {}%",
                item.status(),
                bytes(s.progress_bytes),
                bytes(s.total_bytes),
                (pct * 100.) as u32
            )
        };
        set_text(&self.summary, &summary);
        self.summary.set_tooltip_text(s.error.as_deref());
        if changed || !item.active() || !self.bar.is_mapped() || pct <= self.bar.fraction() {
            if self.fill.state() == adw::AnimationState::Playing {
                self.fill.pause();
            }
            progress(&self.bar, item);
        } else if self.fill.value_to() != pct || self.fill.state() != adw::AnimationState::Playing {
            self.bar.remove_css_class("stopped");
            self.fill.set_value_from(self.bar.fraction());
            self.fill.set_value_to(pct);
            self.fill.play();
        }
        let (action, icon) = if item.active() {
            ("Pause", "media-playback-pause-symbolic")
        } else if s.finished {
            ("Start seeding", "media-playback-start-symbolic")
        } else {
            ("Resume", "media-playback-start-symbolic")
        };
        self.toggle
            .set_visible(!(s.finished && stop && !item.active()));
        if self.toggle.icon_name().as_deref() != Some(icon) {
            self.toggle.set_icon_name(icon);
        }
        self.toggle.set_tooltip_text(Some(action));
        self.toggle.set_sensitive(true);
        let (d, u) = item.rates();
        let mut history = self.history.borrow_mut();
        let now = Instant::now();
        if history
            .samples
            .back()
            .is_some_and(|(t, _, _)| now.duration_since(*t).as_millis() < 400)
        {
            history.samples.pop_back();
        }
        history.samples.push_back((now, d, u));
        while history
            .samples
            .front()
            .is_some_and(|(t, _, _)| now.duration_since(*t).as_secs() > 60)
        {
            history.samples.pop_front();
        }
        self.waiting.set_visible(
            history
                .samples
                .iter()
                .all(|&(_, down, up)| down == 0 && up == 0),
        );
        if self.tabs.visible_child_name().as_deref() == Some("activity") && self.chart.is_mapped() {
            self.chart.queue_draw();
        }
        set_text(&self.down, &speed(d));
        set_text(&self.up, &speed(u));
        let time = if s.finished {
            "Complete".to_owned()
        } else if !item.active() {
            "—".to_owned()
        } else if d == 0 {
            "Estimating".to_owned()
        } else {
            let sec = (s.total_bytes.saturating_sub(s.progress_bytes)).div_ceil(d);
            if sec >= 3600 {
                format!("{} h {} min", sec / 3600, sec / 60 % 60)
            } else if sec >= 60 {
                format!("{} min {} s", sec / 60, sec % 60)
            } else {
                format!("{sec} s")
            }
        };
        set_text(&self.eta, &time);
        let stats = s.live.as_ref().map(|l| &l.snapshot.peer_stats);
        let [live, seeds, connecting, seen] =
            stats.map_or([0; 4], |p| [p.live, p.live_seeders, p.connecting, p.seen]);
        set_text(&self.peers, &live.to_string());
        for (label, value) in self.peer_values.iter().zip([
            live.to_string(),
            seeds.to_string(),
            connecting.to_string(),
            seen.to_string(),
            bytes(s.uploaded_bytes),
            item.hash.clone(),
        ]) {
            set_text(label, &value);
            label.set_tooltip_text(Some(&value));
        }
    }
}
