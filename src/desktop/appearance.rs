//! Read desktop preferences without changing the user's desktop configuration.
use super::*;
use std::rc::Weak;

const DESKTOP: &str = "org.gnome.desktop.interface";
const SCALE: &str = "text-scaling-factor";

/// Reuse Omarchy's compositor frame for dialogs too. Keep actions inside
/// the window so no second set of title buttons appears above a preview.
pub(super) fn dialog(
    parent: &gtk::Window,
    title: &str,
    width: i32,
    height: i32,
    content: &impl IsA<gtk::Widget>,
) -> (gtk::Window, gtk::HeaderBar) {
    let window = gtk::Window::builder()
        .title(title)
        .icon_name("omadisk")
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .decorated(parent.is_decorated())
        .default_width(width.min(parent.width()))
        .default_height(height.min(parent.height()))
        .build();
    window.add_css_class("omadisk-preview");
    let header = gtk::HeaderBar::new();
    if parent.is_decorated() {
        window.set_titlebar(Some(&header));
        window.set_child(Some(content));
    } else {
        header.set_show_title_buttons(false);
        let label = gtk::Label::builder()
            .label(title)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        label.add_css_class("title");
        header.set_title_widget(Some(&label));
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&header);
        content.set_vexpand(true);
        body.append(content);
        window.set_child(Some(&body));
    }
    (window, header)
}

fn apply_scale(host: &Rc<Host>, scale: f64) {
    let scale = scale.clamp(0.8, 1.6);
    if let Some(area) = host.area.upgrade() {
        area.set_size_request(
            (Geometry::MIN_WIDTH * scale).ceil() as i32,
            (Geometry::MIN_HEIGHT * scale).ceil() as i32,
        );
    }
    host.push(|app| app.text_scale = scale);
}

pub(super) fn watch(host: &Rc<Host>, area: &gtk::DrawingArea) -> Option<gio::Settings> {
    let weak = Rc::downgrade(host);
    gtk::IconTheme::for_display(&area.display()).connect_changed(move |_| {
        if let Some(host) = weak.upgrade() {
            host.push(|app| app.clear_icons());
        }
    });

    if let (Some(root), Some(instance)) = (
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE"),
    ) {
        host.model.borrow_mut().rounding = Some(0.);
        let path = PathBuf::from(root)
            .join("hypr")
            .join(instance)
            .join(".socket2.sock");
        glib::spawn_future_local(watch_rounding(Rc::downgrade(host), path));
    }
    let settings = gio::SettingsSchemaSource::default()
        .and_then(|s| s.lookup(DESKTOP, true))
        .filter(|s| s.has_key(SCALE))
        .map(|_| gio::Settings::new(DESKTOP));
    apply_scale(host, settings.as_ref().map_or(1., |s| s.double(SCALE)));
    if let Some(s) = settings.as_ref() {
        let weak = Rc::downgrade(host);
        s.connect_changed(Some(SCALE), move |settings, _| {
            if let Some(host) = weak.upgrade() {
                apply_scale(&host, settings.double(SCALE));
            }
        });
    }
    settings
}

async fn read_rounding(host: &Weak<Host>) {
    let Ok(proc) = gio::Subprocess::newv(
        &[
            "hyprctl".as_ref(),
            "-j".as_ref(),
            "getoption".as_ref(),
            "decoration:rounding".as_ref(),
        ],
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    ) else {
        return;
    };
    if let Ok((Some(out), _)) = proc.communicate_utf8_future(None).await
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(&out)
        && let Some(n) = value["int"].as_f64()
        && let Some(host) = host.upgrade()
    {
        host.push(|a| a.rounding = Some(n));
    }
}

async fn watch_rounding(host: Weak<Host>, path: PathBuf) {
    let client = gio::SocketClient::new();
    let address = gio::UnixSocketAddress::new(&path);
    while host.strong_count() > 0 {
        if let Ok(conn) = client.connect_future(&address).await {
            read_rounding(&host).await;
            let input = gio::DataInputStream::new(&conn.input_stream());
            while let Ok(Some(event)) = input.read_line_future(glib::Priority::DEFAULT).await {
                if event.starts_with(b"configreloaded>>") {
                    read_rounding(&host).await;
                }
            }
        }
        // Reconnect only if the compositor's event stream was interrupted.
        glib::timeout_future_seconds(3).await;
    }
}
