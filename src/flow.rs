//! Sixty seconds of traffic, kept per transfer so switching never loses the graph.
use adw::{
    gtk::{self, cairo, glib},
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
    time::Instant,
};

const WINDOW: f64 = 60.;
/// The key for the sum of every transfer.
pub const TOTAL: usize = usize::MAX;

#[derive(Clone, Default)]
pub struct Flows(Rc<RefCell<HashMap<usize, VecDeque<(Instant, [u64; 2])>>>>);

impl Flows {
    pub fn record(&self, key: usize, rates: [u64; 2]) {
        let now = Instant::now();
        let mut flows = self.0.borrow_mut();
        let samples = flows.entry(key).or_default();
        // An action can trigger an extra snapshot between two regular ones.
        if samples
            .back()
            .is_some_and(|(t, _)| now.duration_since(*t).as_millis() < 400)
        {
            samples.pop_back();
        }
        samples.push_back((now, rates));
        while samples
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t).as_secs_f64() > WINDOW)
        {
            samples.pop_front();
        }
    }
    pub fn retain(&self, keep: impl Fn(usize) -> bool) {
        self.0
            .borrow_mut()
            .retain(|&key, _| key == TOTAL || keep(key));
    }
    pub fn peak(&self, key: usize) -> u64 {
        self.0.borrow().get(&key).map_or(0, |samples| {
            samples
                .iter()
                .flat_map(|(_, rates)| *rates)
                .max()
                .unwrap_or(0)
        })
    }
}

pub fn chart(flows: &Flows, key: &Rc<Cell<usize>>, height: i32, grid: bool) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder().content_height(height).build();
    area.set_draw_func(glib::clone!(
        #[strong]
        flows,
        #[strong]
        key,
        move |_, ctx, w, h| draw(ctx, w as f64, h as f64, &flows, key.get(), grid)
    ));
    area
}

fn draw(ctx: &cairo::Context, w: f64, h: f64, flows: &Flows, key: usize, grid: bool) {
    let night = adw::StyleManager::default().is_dark();
    if grid {
        let ink = if night { 1. } else { 0. };
        ctx.set_source_rgba(ink, ink, ink, 0.09);
        ctx.set_line_width(1.);
        for i in 0..=3 {
            let y = ((h - 1.) * i as f64 / 3.).floor() + 0.5;
            ctx.move_to(0., y);
            ctx.line_to(w, y);
        }
        let _ = ctx.stroke();
    }
    let peak = flows.peak(key).max(1024) as f64;
    let flows = flows.0.borrow();
    let Some(samples) = flows.get(&key) else {
        return;
    };
    let Some(&(end, _)) = samples.back() else {
        return;
    };
    let colors = if night {
        [(1.0, 0.541, 0.275), (0.561, 0.722, 0.91)]
    } else {
        [(0.886, 0.337, 0.094), (0.173, 0.4, 0.659)]
    };
    // Draw upload first so the download line stays on top.
    for (index, (r, g, b)) in colors.into_iter().enumerate().rev() {
        if samples.iter().all(|(_, rates)| rates[index] == 0) {
            continue;
        }
        let mut points = samples.iter().map(|(t, rates)| {
            let x = w * (1. - end.duration_since(*t).as_secs_f64() / WINDOW);
            (x, h - 1. - (h - 8.) * rates[index] as f64 / peak)
        });
        let Some((first, mut y0)) = points.next() else {
            continue;
        };
        let mut x0 = first;
        ctx.new_path();
        ctx.move_to(x0, y0);
        for (x, y) in points {
            // Level tangents smooth the line without inventing new peaks.
            let middle = (x0 + x) / 2.;
            ctx.curve_to(middle, y0, middle, y, x, y);
            (x0, y0) = (x, y);
        }
        ctx.set_line_width(2.);
        ctx.set_line_join(cairo::LineJoin::Round);
        ctx.set_source_rgb(r, g, b);
        let _ = ctx.stroke_preserve();
        ctx.line_to(w, h);
        ctx.line_to(first, h);
        let fill = cairo::LinearGradient::new(0., 0., 0., h);
        fill.add_color_stop_rgba(0., r, g, b, if index == 0 { 0.34 } else { 0.2 });
        fill.add_color_stop_rgba(1., r, g, b, 0.02);
        let _ = ctx.set_source(&fill);
        let _ = ctx.fill();
    }
}
