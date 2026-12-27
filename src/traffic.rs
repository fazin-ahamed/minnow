// Rates are bytes per second. Use aggregate interface counters and RTT from
// Minnow's own peer sockets. Never inspect other applications' packets.
use crate::network::Link;
use librqbit::{Session, limits::LimitsConfig};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, num::NonZeroU32, time::Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Balanced,
    Maximum,
    Quiet,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced",
            Self::Maximum => "Maximum",
            Self::Quiet => "Quiet",
        }
    }
}

#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    pub down: u32,
    pub up: u32,
    pub stop_when_done: bool,
}

impl Settings {
    pub fn limits(self) -> LimitsConfig {
        let cap = |rate: u32, quiet| {
            NonZeroU32::new(match self.mode {
                Mode::Quiet if rate == 0 => quiet,
                Mode::Quiet => rate.min(quiet),
                _ => rate,
            })
        };
        LimitsConfig {
            download_bps: cap(self.down, 1_000_000),
            upload_bps: cap(self.up, 128_000),
        }
    }
}

#[derive(Default)]
pub struct Balancer {
    previous: Option<(Instant, Interfaces, [u64; 2])>,
    axes: [Axis; 2],
}
#[derive(Default)]
struct Axis {
    peak: f64,
    busy: u8,
    limit: Option<NonZeroU32>,
    pressure: u8,
}
impl Axis {
    fn update(&mut self, total: f64, own: f64, cap: u32, delayed: bool) -> Option<NonZeroU32> {
        // A short hold prevents a burst or slightly out-of-sync counters from
        // repeatedly toggling the limiter.
        self.peak = total.max(self.peak * 0.995);
        let ceiling = self.peak;
        let other = (total - own * 1.10).max(0.0);
        if delayed && own > 64_000. {
            self.pressure = (self.pressure + 1).min(5);
        } else {
            self.pressure = self.pressure.saturating_sub(1);
        }
        if other > (ceiling * 0.06).max(48_000.0) && own > 0.0 {
            self.busy = (self.busy + 1).min(5);
        } else {
            self.busy = self.busy.saturating_sub(1);
        }
        if self.pressure >= 2 {
            // Reduce gradually and retain a floor so delayed peers cannot
            // push the whole session into an ever-decreasing spiral.
            let target = (own * 0.87).max((ceiling - other) * 0.55).max(64_000.) as u32;
            let target = if cap > 0 { target.min(cap) } else { target };
            if self
                .limit
                .is_none_or(|l| l.get().abs_diff(target) > l.get() / 10)
            {
                self.limit = NonZeroU32::new(target);
            }
        } else if self.busy == 0 && self.pressure == 0 {
            self.limit = NonZeroU32::new(cap);
        } else if self.busy >= 2 {
            let target = (ceiling * 0.97 - other).max(64_000.0).max(own * 0.80) as u32;
            let target = if cap > 0 { target.min(cap) } else { target };
            if self
                .limit
                .is_none_or(|l| l.get().abs_diff(target) > l.get() / 10)
            {
                self.limit = NonZeroU32::new(target);
            }
        }
        self.limit.or(NonZeroU32::new(cap))
    }
}

pub(crate) type Interfaces = HashMap<String, [u64; 2]>;
#[cfg(any(target_os = "linux", test))]
fn counters(data: &str) -> Option<Interfaces> {
    let mut result = Interfaces::new();
    for line in data.lines().skip(2) {
        let (name, stats) = line.split_once(':')?;
        if name.trim() == "lo" {
            continue;
        }
        let mut stats = stats.split_whitespace();
        result.insert(
            name.trim().to_owned(),
            [stats.next()?.parse().ok()?, stats.nth(7)?.parse().ok()?],
        );
    }
    Some(result)
}

// Sum explicitly selected interfaces. On the system route a tunnel and its
// underlying device can count the same traffic, so use the largest delta.
fn usage(previous: &Interfaces, current: &Interfaces, links: &[Link]) -> [u64; 2] {
    let selected = links.iter().any(|link| link.enabled);
    let mut change = [0; 2];
    for (name, sample) in current {
        if selected && !links.iter().any(|link| link.enabled && link.name == *name) {
            continue;
        }
        if let Some(before) = previous.get(name) {
            for i in 0..2 {
                let amount = sample[i].saturating_sub(before[i]);
                change[i] = if selected {
                    change[i] + amount
                } else {
                    change[i].max(amount)
                };
            }
        }
    }
    change
}

pub fn apply(session: &Session, limits: LimitsConfig) {
    let rates = &session.ratelimits;
    if rates.get_download_bps() != limits.download_bps {
        rates.set_download_bps(limits.download_bps);
    }
    if rates.get_upload_bps() != limits.upload_bps {
        rates.set_upload_bps(limits.upload_bps);
    }
}

impl Balancer {
    pub fn limited(&self) -> bool {
        self.axes
            .iter()
            .any(|a| (a.busy > 0 || a.pressure > 0) && a.limit.is_some())
    }
    pub fn tick(
        &mut self,
        session: &Session,
        settings: Settings,
        links: &[Link],
        multipath_delay: bool,
    ) {
        if settings.mode != Mode::Balanced {
            return;
        }
        #[cfg(target_os = "linux")]
        let total = std::fs::read_to_string("/proc/net/dev")
            .ok()
            .and_then(|data| counters(&data));
        #[cfg(not(target_os = "linux"))]
        let total = crate::network::counters();
        let Some(total) = total else {
            apply(session, settings.limits());
            return;
        };
        let stats = session.stats_snapshot().counters;
        let own = [stats.fetched_bytes, stats.uploaded_bytes];
        let now = Instant::now();
        let delta = self
            .previous
            .as_ref()
            .map(|(_, net, _)| usage(net, &total, links));
        let Some((last, _, bt)) = self.previous.replace((now, total, own)) else {
            return;
        };
        let dt = now.duration_since(last).as_secs_f64();
        if !(0.5..=3.).contains(&dt) {
            self.axes = Default::default();
            apply(session, settings.limits());
            return;
        }
        let delta = delta.unwrap_or_default();
        let delayed = multipath_delay
            || links
                .iter()
                .any(|link| link.enabled && link.delay_ms > 20 && link.peers >= 2);
        let mut update = |i: usize, cap| {
            self.axes[i].update(
                delta[i] as f64 / dt,
                own[i].saturating_sub(bt[i]) as f64 / dt,
                cap,
                delayed,
            )
        };
        apply(
            session,
            LimitsConfig {
                download_bps: update(0, settings.down),
                upload_bps: update(1, settings.up),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ignores_loopback_and_does_not_double_count_a_tunnel() {
        let first=counters("headers\nheaders\n wlan: 900 0 0 0 0 0 0 0 700\n tun: 20 0 0 0 0 0 0 0 7\n eth: 80000 0 0 0 0 0 0 0 5000\n lo: 500 0 0 0 0 0 0 0 200").unwrap();
        let mut second = first.clone();
        assert!(!first.contains_key("lo"));
        second.insert("wlan".into(), [1300, 810]);
        second.insert("tun".into(), [400, 100]);
        second.insert("usb".into(), [1_000_000; 2]);
        assert_eq!(usage(&first, &second, &[]), [400, 110]);
        let selected = ["wlan", "tun"].map(|name| Link {
            name: name.into(),
            enabled: true,
            ..Default::default()
        });
        assert_eq!(usage(&first, &second, &selected), [780, 203]);
    }
    #[test]
    fn capacity_returns_when_traffic_clears() {
        let mut axis = Axis::default();
        assert_eq!(axis.update(10e6, 9.9e6, 0, false), None);
        assert_eq!(axis.update(10e6, 6e6, 0, false), None);
        assert!(axis.update(10e6, 6e6, 0, false).unwrap().get() < 9_000_000);
        axis.update(10e6, 9.9e6, 0, false);
        assert_eq!(axis.update(10e6, 9.9e6, 0, false), None);
    }
    #[test]
    fn sustained_delay_slows_then_recovers_without_exceeding_caps() {
        let mut axis = Axis::default();
        assert_eq!(axis.update(5e6, 5e6, 0, true), None);
        assert!(axis.update(5e6, 5e6, 0, true).unwrap().get() < 5_000_000);
        axis.update(5e6, 5e6, 0, false);
        assert_eq!(axis.update(5e6, 5e6, 0, false), None);
        for _ in 0..8 {
            assert!(axis.update(5e6, 1e6, 1_000_000, true).unwrap().get() <= 1_000_000);
        }
    }
    #[test]
    fn quiet_respects_lower_caps() {
        let settings = Settings {
            mode: Mode::Quiet,
            down: 250_000,
            ..Default::default()
        };
        assert_eq!(settings.limits().download_bps.unwrap().get(), 250_000);
        assert_eq!(settings.limits().upload_bps.unwrap().get(), 128_000);
    }
}
