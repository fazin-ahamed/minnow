//! Small building blocks shared by every surface.
use crate::engine::{Command, Item, Source};
use adw::{
    gtk::{self, gio, glib},
    prelude::*,
};

pub type Tx = async_channel::Sender<Command>;

pub fn source(f: &gio::File) -> Source {
    // GVfs rewrites "magnet:?" links as "magnet:///?".
    f.path()
        .map(Source::File)
        .unwrap_or_else(|| Source::Magnet(f.uri().replacen("magnet:///?", "magnet:?", 1)))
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
        .css_classes(class.split(' ').collect::<Vec<_>>())
        .build()
}
/// A paragraph that wraps instead of widening its container.
pub fn note(value: &str) -> gtk::Label {
    let note = label(value, "note");
    note.set_wrap(true);
    note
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
pub fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

macro_rules! glyphs {
    ($name:expr, $($glyph:literal)*) => {
        match $name {
            $($glyph => include_str!(concat!("icons/", $glyph, ".svg")),)*
            other => unreachable!("unknown glyph {other}"),
        }
    };
}
fn glyph_source(name: &str) -> &'static str {
    glyphs!(name,
        "archive" "arrow-down" "arrow-up" "check" "circle-alert" "copy" "disc-3" "file"
        "file-text" "film" "folder" "folder-open" "image" "layers" "list-x" "magnet" "moon"
        "music" "network" "panel-left" "pause" "play" "plus" "scale" "search"
        "sliders-horizontal" "wifi-off" "x" "zap"
    )
}
fn drawing(name: &str) -> gtk::Svg {
    // GTK recolours this paint with the CSS colour of the widget around it.
    let text = glyph_source(name).replace("currentColor", "url(#gpa:foreground) black");
    gtk::Svg::from_bytes(&glib::Bytes::from_owned(text.into_bytes()))
}
pub fn glyph(name: &str, size: i32) -> gtk::Image {
    let image = gtk::Image::from_paintable(Some(&drawing(name)));
    image.set_pixel_size(size);
    image.set_widget_name(name);
    image
}
pub fn set_glyph(image: &gtk::Image, name: &str) {
    if image.widget_name() != name {
        image.set_paintable(Some(&drawing(name)));
        image.set_widget_name(name);
    }
}
/// An icon button whose tooltip is also its accessible name.
pub fn icon(name: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .child(&glyph(name, 18))
        .css_classes(["flat", "tool"])
        .valign(gtk::Align::Center)
        .build();
    describe(&button, tooltip);
    button
}
pub fn describe(widget: &impl IsA<gtk::Widget>, text: &str) {
    if widget.tooltip_text().as_deref() != Some(text) {
        widget.set_tooltip_text(Some(text));
        widget
            .upcast_ref::<gtk::Widget>()
            .update_property(&[gtk::accessible::Property::Label(text)]);
    }
}
/// A text button with a leading glyph.
pub fn action(glyph_name: &str, text: &str, class: &str) -> gtk::Button {
    let content = row(8);
    content.set_halign(gtk::Align::Center);
    content.append(&glyph(glyph_name, 17));
    content.append(&gtk::Label::new(Some(text)));
    gtk::Button::builder()
        .child(&content)
        .css_classes(class.split(' ').collect::<Vec<_>>())
        .build()
}
pub fn stack() -> gtk::Stack {
    gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .transition_duration(170)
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
/// A dialog with a fixed action bar below its scrolling content.
pub fn sheet(
    title: &str,
    body: &impl IsA<gtk::Widget>,
    action: &str,
) -> (adw::Dialog, gtk::Button) {
    let header = adw::HeaderBar::builder()
        .title_widget(&adw::WindowTitle::new(title, ""))
        .build();
    let bar = row(8);
    bar.add_css_class("actions");
    bar.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    cancel.add_css_class("flat");
    let accept = gtk::Button::with_label(action);
    accept.add_css_class("suggested-action");
    bar.append(&cancel);
    bar.append(&accept);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.add_bottom_bar(&bar);
    body.as_ref().add_css_class("sheet");
    view.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(body)
            .build(),
    ));
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(480)
        .child(&view)
        .default_widget(&accept)
        .build();
    cancel.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            dialog.close();
        }
    ));
    (dialog, accept)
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
/// Shorten a path inside the home folder.
pub fn home(path: &std::path::Path) -> String {
    match path.strip_prefix(glib::home_dir()) {
        Ok(rest) if !cfg!(windows) => std::path::Path::new("~").join(rest).display().to_string(),
        _ => path.display().to_string(),
    }
}
pub fn speed(rate: u64) -> String {
    format!("{}/s", bytes(rate))
}
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
pub fn fraction(item: &Item) -> f64 {
    (item.stats.progress_bytes as f64 / item.stats.total_bytes.max(1) as f64).min(1.)
}
pub fn percent(item: &Item) -> String {
    format!("{}%", (fraction(item) * 100.) as u32)
}
/// Time left at the current rate, once there is one.
pub fn time_left(item: &Item) -> Option<String> {
    let (down, _) = item.rates();
    if item.stats.finished || !item.active() || down == 0 {
        return None;
    }
    let left = item
        .stats
        .total_bytes
        .saturating_sub(item.stats.progress_bytes);
    let sec = left.div_ceil(down);
    Some(match sec {
        86_400.. => "Over a day".into(),
        3600.. => format!("{} h {} min", sec / 3600, sec / 60 % 60),
        60.. => format!("{} min {} s", sec / 60, sec % 60),
        _ => format!("{sec} s"),
    })
}
/// Pick a glyph from a file name's extension.
pub fn kind(name: &str) -> &'static str {
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
    match extension.to_ascii_lowercase().as_str() {
        "iso" | "img" | "dmg" | "bin" | "qcow2" => "disc-3",
        "mkv" | "mp4" | "webm" | "avi" | "mov" | "m4v" | "ogv" => "film",
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" => "music",
        "zip" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar" | "tar" | "tgz" => "archive",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "svg" | "tif" | "raw" => "image",
        "pdf" | "epub" | "txt" | "md" | "doc" | "docx" | "nfo" | "srt" => "file-text",
        _ => "file",
    }
}
pub fn item_kind(item: &Item) -> &'static str {
    let mut files = item
        .meta
        .file_infos
        .iter()
        .filter(|file| !file.attrs.padding);
    match (files.next(), files.next()) {
        (Some(only), None) => kind(&only.relative_filename.to_string_lossy()),
        _ => "folder",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_magnet_links_from_the_desktop() {
        for link in ["magnet:?xt=urn:btih:a", "magnet:///?xt=urn:btih:a"] {
            let Source::Magnet(found) = source(&gio::File::for_uri(link)) else {
                panic!("expected a magnet link");
            };
            assert_eq!(found, "magnet:?xt=urn:btih:a");
        }
    }

    #[test]
    fn formats_sizes_and_kinds() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1_500), "1.5 KB");
        assert_eq!(bytes(3_000_000), "3 MB");
        assert_eq!(bytes(123_456_789), "123 MB");
        assert_eq!(kind("Fedora.ISO"), "disc-3");
        assert_eq!(kind("notes"), "file");
        assert_eq!(count(1, "file", "files"), "1 file");
        for name in [
            "disc-3",
            "film",
            "music",
            "archive",
            "image",
            "file-text",
            "file",
            "folder",
        ] {
            assert!(!glyph_source(name).is_empty());
        }
    }
}
