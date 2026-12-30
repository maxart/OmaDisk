//! On-demand Linux storage details. Both reports are read-only.
use crate::{
    disk::{display_name, number, size},
    scan::{Kind, Tree},
};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    ffi::OsStr,
    fmt::Write,
    process::{Command, Stdio},
    sync::Arc,
};

fn snapshot_report(raw: &[u8]) -> Result<String, String> {
    let json: serde_json::Value =
        serde_json::from_slice(raw).map_err(|_| "Snapper returned invalid metadata.".to_owned())?;
    let configs = json.as_object().ok_or("Unrecognized snapshot report.")?;
    let mut result = String::new();
    let mut any = false;
    for (key, values) in configs {
        let Some(list) = values.as_array() else {
            continue;
        };
        let mut snaps: Vec<_> = list
            .iter()
            .filter(|s| s["number"].as_u64().is_some_and(|n| n > 0))
            .collect();
        if snaps.is_empty() {
            continue;
        }
        snaps.sort_by_key(|s| std::cmp::Reverse(s["number"].as_u64()));
        any = true;
        let _ = writeln!(
            result,
            "{}   ·   {} snapshots",
            display_name(OsStr::new(key)),
            number(snaps.len() as u64)
        );
        for item in snaps {
            let safe = |field: &str| display_name(OsStr::new(item[field].as_str().unwrap_or("")));
            let n = item["number"].as_u64().unwrap();
            let usage = item["used-space"]
                .as_u64()
                .map(size)
                .or_else(|| item["used-space"].as_str().map(|_| safe("used-space")))
                .unwrap_or_else(|| "—".to_string());
            let date = safe("date");
            let status = if item["active"] == true {
                " · in use"
            } else if item["default"] == true {
                " · default"
            } else {
                ""
            };
            let _ = writeln!(
                result,
                "  #{n:<5}   {date}   {usage:>10}   {}{status}",
                safe("description")
            );
        }
        result.push('\n');
    }
    if !any {
        return Ok("No Snapper snapshots are visible to this account.".into());
    }
    result.push_str("Sizes show exclusive usage where Btrfs quota information is available.\nSome snapshots are rollback or boot targets. This view is read-only.");
    Ok(result)
}

fn snapshots(admin: bool) -> Result<String, String> {
    let mut cmd = if admin {
        let mut cmd = Command::new("/usr/bin/pkexec");
        cmd.args(["--disable-internal-agent", "/usr/bin/snapper"]);
        cmd
    } else {
        Command::new("/usr/bin/snapper")
    };
    let output = cmd
        .args(["--jsonout", "--iso", "list", "--all-configs"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not start Snapper. {e}"))?;
    if !output.status.success() {
        let message = if admin {
            "The snapshot list could not be read. Authorization may have been canceled."
        } else {
            "Snapper could not list snapshots for this account. You can request read-only access with the button above."
        };
        return Err(message.into());
    }
    snapshot_report(&output.stdout)
}

fn coverage(tree: &Tree) -> String {
    let mut report = format!(
        "{}\n{} read errors  ·  {} mounts skipped  ·  {} read-only entries\n\n",
        display_name(tree.path.as_os_str()),
        number(tree.issues),
        number(tree.omitted_mounts),
        number(tree.admin_count)
    );
    report.push_str("Only direct errors and mount boundaries are listed here.\nAn inaccessible directory can also reduce the totals of its parents.\n\n");
    for id in 0..tree.count() as u32 {
        let n = tree.node(id);
        let tag = if n.kind == Kind::Mount {
            "Mount"
        } else if n.unreadable() {
            "Unreadable"
        } else {
            continue;
        };
        if report.len() > 512 * 1024 {
            report.push_str("More entries omitted. Scan a smaller folder for details.");
            break;
        }
        let _ = writeln!(
            report,
            "{tag:<11} {}",
            display_name(tree.path(id).as_os_str())
        );
    }
    report
}

fn load(view: &gtk::TextView, tree: Option<Arc<Tree>>, admin: bool) {
    view.buffer().set_text("Reading storage details…");
    let weak = view.downgrade();
    glib::spawn_future_local(async move {
        let output = gio::spawn_blocking(move || {
            if let Some(t) = tree {
                coverage(&t)
            } else {
                snapshots(admin).unwrap_or_else(|e| e)
            }
        })
        .await
        .unwrap_or_else(|_| "Could not prepare this report.".into());
        if let Some(view) = weak.upgrade() {
            view.buffer().set_text(&output);
        }
    });
}

pub(super) fn show(parent: &gtk::Window, tree: Option<Arc<Tree>>) {
    let is_snapshot = tree.is_none();
    let view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .top_margin(20)
        .bottom_margin(20)
        .left_margin(20)
        .right_margin(20)
        .wrap_mode(gtk::WrapMode::WordChar)
        .build();
    let title = if is_snapshot {
        "System snapshots"
    } else {
        "Scan coverage"
    };
    let scroller = gtk::ScrolledWindow::builder().child(&view).build();
    let (window, header) = super::appearance::dialog(parent, title, 760, 456, &scroller);
    if is_snapshot {
        let inspect = gtk::Button::with_label("List as administrator…");
        let v = view.clone();
        inspect.connect_clicked(move |b| {
            b.set_sensitive(false);
            load(&v, None, true)
        });
        header.pack_start(&inspect);
    }
    let close = window.downgrade();
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape
            && let Some(w) = close.upgrade()
        {
            w.close();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
    load(&view, tree, false);
    window.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshots_group_by_profile_and_omit_the_live_pseudorecord() {
        let output = snapshot_report(
            br#"{
                "root": [
                    {"number":0, "description":"current"},
                    {"number":4, "description":"system", "active":true, "used-space":5500000},
                    {"number":19, "description":"update"}
                ],
                "home": [{"number":3, "description":"work"}]
            }"#,
        )
        .unwrap();
        assert!(!output.contains("current"));
        assert!(output.contains("5.5 MB") && output.contains("in use"));
        assert!(output.find("#19").unwrap() < output.find("#4").unwrap());
        assert!(output.contains("work"));
        assert!(snapshot_report(b"bad").is_err());
    }
}
