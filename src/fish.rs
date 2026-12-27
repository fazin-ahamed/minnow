//! The minnow. Its scales are the torrent's pieces, filling from tail to head.
use crate::engine::Pieces;
use adw::{
    gtk::{self, cairo, glib},
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

type Rgb = [f64; 3];
/// Back, flank and belly.
type Skin = [Rgb; 3];

const EMBER: Skin = [[0.847, 0.263, 0.165], [1.0, 0.478, 0.2], [1.0, 0.769, 0.42]];
const SILVER: Skin = [
    [0.361, 0.42, 0.494],
    [0.576, 0.639, 0.71],
    [0.827, 0.863, 0.902],
];
const SPARK: Rgb = [1.0, 0.95, 0.8];
const EYE: Rgb = [0.07, 0.1, 0.14];

const WIDTH: f64 = 340.;
const HEIGHT: f64 = 130.;
const BODY: &str = "M50 58C100 33 160 16 222 17C276 18 312 42 332 63C335 66 335 69 332 71C308 93 268 109 214 109C156 109 98 90 50 72Z";
const HEAD: &str = "M262 14C247 42 247 84 262 114L340 114L340 14Z";
const TAIL: &str =
    "M62 65C50 48 32 30 6 16C15 36 20 50 21 65C20 80 15 96 8 114C32 100 50 83 62 65Z";
const FINS: [&str; 3] = [
    "M150 32C156 14 172 2 196 1C194 8 200 14 210 20Z",
    "M112 88C108 104 116 116 134 122C134 112 142 104 154 100Z",
    "M196 104C194 118 204 126 222 128C220 118 226 110 236 105Z",
];
const MOUTH: &str = "M325 73C320 75 315 75 311 74";

const RADIUS: f64 = 6.6;
/// How long a scale takes to fill, and how long its glint lasts.
const FILL: f64 = 0.28;
const GLINT: f64 = 0.5;
/// Fills are short and small, so half the usual frame rate looks the same.
const FRAME: f64 = 1. / 32.;

fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}
fn shade(skin: &Skin, t: f64) -> Rgb {
    if t < 0.5 {
        mix(skin[0], skin[1], t * 2.)
    } else {
        mix(skin[1], skin[2], t * 2. - 1.)
    }
}

/// Scale centres, tail to head. Each column overlaps the one behind it.
fn layout() -> Vec<(f64, f64)> {
    let mut scales = Vec::new();
    for column in 0..32 {
        let x = 53. + 6.9 * column as f64;
        let reach = 8. + 38. * (((x - 46.) / 170.).min(1.) * std::f64::consts::FRAC_PI_2).sin();
        let start = if column % 2 == 0 { 0. } else { RADIUS };
        for step in 0..10 {
            let y = 4. + start + 2. * RADIUS * step as f64;
            if (y - 64.).abs() < reach + RADIUS && x < 270. {
                scales.push((x, y));
            }
        }
    }
    scales
}

struct Scale {
    x: f64,
    y: f64,
    target: f64,
    from: f64,
    level: f64,
    /// Seconds since the level last changed. Negative values wait their turn.
    age: f64,
    glint: bool,
    /// Changed since the last paint.
    moved: bool,
}

struct State {
    scales: Vec<Scale>,
    skin: f64,
    skin_target: f64,
}

#[derive(Clone)]
pub struct Fish {
    pub area: gtk::DrawingArea,
    state: Rc<RefCell<State>>,
    ticking: Rc<Cell<bool>>,
    key: Rc<Cell<Option<usize>>>,
    seen: Rc<RefCell<Pieces>>,
    complete: Rc<Cell<bool>>,
}

impl Fish {
    pub fn new(width: i32) -> Self {
        let height = (width as f64 * HEIGHT / WIDTH) as i32;
        let area = gtk::DrawingArea::builder()
            .content_width(width)
            .content_height(height)
            .accessible_role(gtk::AccessibleRole::Img)
            .css_classes(["fish"])
            .build();
        let scales = layout()
            .into_iter()
            .map(|(x, y)| Scale {
                x,
                y,
                target: 0.,
                from: 0.,
                level: 0.,
                age: 9.,
                glint: false,
                moved: false,
            })
            .collect();
        let state = Rc::new(RefCell::new(State {
            scales,
            skin: 1.,
            skin_target: 1.,
        }));
        let paths: Vec<_> = [TAIL, BODY, HEAD, MOUTH]
            .iter()
            .chain(&FINS)
            .map(|p| gtk::gsk::Path::parse(p).unwrap())
            .collect();
        let canvas = Rc::new(RefCell::new(None));
        area.set_draw_func(glib::clone!(
            #[strong]
            state,
            #[strong]
            canvas,
            move |area, ctx, w, h| {
                let _ = draw(
                    area,
                    ctx,
                    (w, h),
                    &mut state.borrow_mut(),
                    &mut canvas.borrow_mut(),
                    &paths,
                );
            }
        ));
        Self {
            area,
            state,
            ticking: Default::default(),
            key: Default::default(),
            seen: Default::default(),
            complete: Default::default(),
        }
    }

    /// Show one transfer. `lit` is false while it is paused or failed.
    pub fn show(&self, id: usize, pieces: &Pieces, fraction: f64, lit: bool, complete: bool) {
        let same = self.key.replace(Some(id)) == Some(id);
        let unchanged = match (&*self.seen.borrow(), pieces) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        {
            let mut state = self.state.borrow_mut();
            let finished = same && complete && !self.complete.get();
            self.complete.set(complete);
            state.skin_target = if lit { 1. } else { 0. };
            if !same || !unchanged || finished {
                self.seen.replace(pieces.clone());
                let count = state.scales.len();
                for (i, scale) in state.scales.iter_mut().enumerate() {
                    let target = match pieces {
                        Some(have) if !have.is_empty() => level(have, i, count),
                        _ => ((fraction * count as f64) - i as f64).clamp(0., 1.),
                    };
                    let glint = same && (finished || target > scale.target);
                    if target != scale.target || glint {
                        scale.from = scale.level;
                        scale.target = target;
                        // Completion runs one wave from tail to head.
                        scale.age = if finished { -(i as f64) / 220. } else { 0. };
                        scale.glint = glint;
                    }
                }
            }
        }
        self.animate();
    }

    /// Fill evenly, without a transfer. Used by the empty page.
    pub fn fill(&self, fraction: f64) {
        self.key.set(None);
        {
            let mut state = self.state.borrow_mut();
            let count = state.scales.len() as f64;
            for (i, scale) in state.scales.iter_mut().enumerate() {
                let target = (fraction * count - i as f64).clamp(0., 1.);
                if scale.target != target {
                    scale.from = scale.level;
                    scale.target = target;
                    scale.age = -(i as f64) / 500.;
                    scale.glint = false;
                }
            }
        }
        self.animate();
    }

    fn animate(&self) {
        if !self.area.is_mapped() || !adw::is_animations_enabled(&self.area) {
            settle(&mut self.state.borrow_mut());
            self.area.queue_draw();
            return;
        }
        if self.ticking.get() || step(&mut self.state.borrow_mut(), 0.) {
            return;
        }
        self.ticking.set(true);
        let last = Cell::new(None);
        let state = self.state.clone();
        let ticking = self.ticking.clone();
        self.area.add_tick_callback(move |area, clock| {
            let now = clock.frame_time();
            let elapsed = (now - last.get().unwrap_or(now)) as f64 / 1e6;
            if last.get().is_some() && elapsed < FRAME * 0.8 {
                return glib::ControlFlow::Continue;
            }
            last.set(Some(now));
            let done = step(&mut state.borrow_mut(), elapsed.min(0.1));
            area.queue_draw();
            if done {
                ticking.set(false);
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }
}

/// How much of one scale is verified.
fn level(have: &[bool], scale: usize, scales: usize) -> f64 {
    // A small torrent has fewer pieces than the fish has scales.
    let start = scale * have.len() / scales;
    let end = ((scale + 1) * have.len() / scales).max(start + 1);
    let part = &have[start..end];
    part.iter().filter(|&&piece| piece).count() as f64 / part.len() as f64
}

fn settle(state: &mut State) {
    state.skin = state.skin_target;
    for scale in &mut state.scales {
        scale.level = scale.target;
        scale.moved |= scale.age < GLINT;
        scale.age = 9.;
    }
}

/// Advance every moving part and report whether all of them have settled.
fn step(state: &mut State, elapsed: f64) -> bool {
    let mut done = true;
    let gap = state.skin_target - state.skin;
    let stride = elapsed / 0.3;
    state.skin = if gap.abs() <= stride {
        state.skin_target
    } else {
        state.skin + gap.signum() * stride
    };
    done &= state.skin == state.skin_target;
    for scale in &mut state.scales {
        if scale.age >= GLINT {
            continue;
        }
        scale.age += elapsed;
        scale.moved = true;
        let t = 1. - (scale.age / FILL).clamp(0., 1.);
        scale.level = scale.target + (scale.from - scale.target) * t.powi(3);
        done &= scale.age >= if scale.glint { GLINT } else { FILL };
    }
    done
}

fn trace(ctx: &cairo::Context, path: &gtk::gsk::Path) {
    ctx.new_path();
    path.to_cairo(ctx);
}

/// The last frame. Later frames repaint only the scales that moved.
struct Canvas {
    surface: cairo::ImageSurface,
    look: Look,
}

#[derive(Clone, Copy, PartialEq)]
struct Look {
    size: (i32, i32, i32),
    ground: Rgb,
    empty: Rgb,
    skin: f64,
    mirrored: bool,
}

fn draw(
    area: &gtk::DrawingArea,
    ctx: &cairo::Context,
    (w, h): (i32, i32),
    state: &mut State,
    canvas: &mut Option<Canvas>,
    paths: &[gtk::gsk::Path],
) -> Result<(), cairo::Error> {
    // The gaps between scales take the colour of whatever is behind the fish.
    let ground = area.color();
    let factor = area.scale_factor();
    let look = Look {
        size: (w, h, factor),
        ground: [ground.red(), ground.green(), ground.blue()].map(f64::from),
        empty: if adw::StyleManager::default().is_dark() {
            [0.157, 0.192, 0.247]
        } else {
            [0.839, 0.871, 0.906]
        },
        skin: state.skin,
        mirrored: area.direction() == gtk::TextDirection::Rtl,
    };
    let fresh = canvas.as_ref().is_none_or(|canvas| canvas.look != look);
    if fresh {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w * factor, h * factor)?;
        surface.set_device_scale(factor as f64, factor as f64);
        *canvas = Some(Canvas { surface, look });
    }
    let Some(canvas) = canvas else { return Ok(()) };
    if fresh || state.scales.iter().any(|scale| scale.moved) {
        paint(
            &cairo::Context::new(&canvas.surface)?,
            &look,
            state,
            paths,
            fresh,
        )?;
        for scale in &mut state.scales {
            scale.moved = false;
        }
    }
    ctx.set_source_surface(&canvas.surface, 0., 0.)?;
    ctx.paint()
}

fn paint(
    ctx: &cairo::Context,
    look: &Look,
    state: &State,
    paths: &[gtk::gsk::Path],
    everything: bool,
) -> Result<(), cairo::Error> {
    let (w, h) = (look.size.0 as f64, look.size.1 as f64);
    let scale = (w / WIDTH).min(h / HEIGHT);
    ctx.translate((w - WIDTH * scale) / 2., (h - HEIGHT * scale) / 2.);
    ctx.scale(scale, scale);
    if look.mirrored {
        ctx.translate(WIDTH, 0.);
        ctx.scale(-1., 1.);
    }
    let reach = RADIUS + 2.;
    let moved: Vec<_> = state.scales.iter().filter(|s| s.moved).collect();
    if !everything {
        // Hard edges let the repainted patches join the old frame exactly.
        ctx.set_antialias(cairo::Antialias::None);
        for s in &moved {
            ctx.rectangle(s.x - reach, s.y - reach, reach * 2., reach * 2.);
        }
        ctx.clip();
        ctx.set_antialias(cairo::Antialias::Default);
        ctx.set_operator(cairo::Operator::Clear);
        ctx.paint()?;
        ctx.set_operator(cairo::Operator::Over);
    }
    let near = |s: &Scale| {
        everything
            || moved
                .iter()
                .any(|m| (m.x - s.x).abs() < reach * 2. && (m.y - s.y).abs() < reach * 2.)
    };
    let (ground, empty) = (look.ground, look.empty);
    let set = |c: Rgb| ctx.set_source_rgb(c[0], c[1], c[2]);
    let skin: Skin = std::array::from_fn(|i| mix(SILVER[i], EMBER[i], look.skin));
    let fin = shade(&skin, 0.4);
    let [tail, body, head, mouth, fins @ ..] = paths else {
        return Ok(());
    };
    set(fin);
    for path in fins {
        trace(ctx, path);
        ctx.fill()?;
    }
    ctx.save()?;
    trace(ctx, body);
    ctx.clip();
    set(empty);
    ctx.paint()?;
    ctx.set_line_width(1.1);
    for (i, s) in state.scales.iter().enumerate().filter(|(_, s)| near(s)) {
        let light = ((s.y - 18.) / 90.).clamp(0., 1.);
        // Neighbouring scales catch the light slightly differently.
        let grain = ((i * 7919) % 13) as f64 / 13. - 0.5;
        let sheen = if grain > 0. { [1.; 3] } else { [0.; 3] };
        let tone = mix(shade(&skin, light), sheen, grain.abs() * 0.14);
        let mut color = mix(empty, tone, s.level);
        if s.glint && s.age > 0. && s.age < GLINT {
            let glow = (s.age / 0.06).min(1.) * (1. - s.age / GLINT).powi(2);
            color = mix(color, SPARK, glow * 0.9);
        }
        ctx.new_path();
        ctx.arc(s.x, s.y, RADIUS + 0.3, 0., std::f64::consts::TAU);
        set(color);
        ctx.fill_preserve()?;
        set(ground);
        ctx.stroke()?;
    }
    let face = cairo::LinearGradient::new(0., 14., 0., 112.);
    for (stop, tone) in [(0.05, skin[0]), (0.5, skin[1]), (0.95, skin[2])] {
        face.add_color_stop_rgb(stop, tone[0], tone[1], tone[2]);
    }
    trace(ctx, head);
    ctx.set_source(&face)?;
    ctx.fill_preserve()?;
    set(ground);
    ctx.set_line_width(1.8);
    ctx.stroke()?;
    trace(ctx, mouth);
    ctx.set_line_cap(cairo::LineCap::Round);
    ctx.stroke()?;
    ctx.restore()?;
    trace(ctx, tail);
    set(fin);
    ctx.fill_preserve()?;
    set(ground);
    ctx.set_line_width(1.1);
    ctx.stroke()?;
    for (x, y, r, c) in [(299., 55., 7.2, EYE), (301.2, 52.8, 2.1, [1.; 3])] {
        ctx.new_path();
        ctx.arc(x, y, r, 0., std::f64::consts::TAU);
        set(c);
        ctx.fill()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_piece_reaches_a_scale() {
        let scales = layout().len();
        for pieces in [1, 7, scales - 1, scales, scales + 1, 5000] {
            let full = vec![true; pieces];
            assert!((0..scales).all(|i| level(&full, i, scales) == 1.));
            for missing in [0, pieces / 2, pieces - 1] {
                let mut have = full.clone();
                have[missing] = false;
                assert!((0..scales).any(|i| level(&have, i, scales) < 1.));
            }
        }
    }
}
