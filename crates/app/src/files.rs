//! "Show in Files": opens the folder of a clip through the desktop's portal, which takes the default file manager.
//!
//! Selecting the clip there would need org.freedesktop.FileManager1, also through the portal. But whoever has that name
//! answers, and Dolphin's background process often keeps it even when another file manager is the default.

use gtk::gio::prelude::*;
use gtk::{gdk, gio, glib};
use std::path::{Path, PathBuf};

pub fn show(path: impl Into<PathBuf>, window: Option<&impl IsA<gtk::Window>>) {
    let (path, window) = (path.into(), window.map(|w| w.clone().upcast::<gtk::Window>()));
    let folder = path.parent().map(Path::to_path_buf).unwrap_or(path);
    glib::spawn_future_local(async move {
        if let Err(e) = open(&folder).await {
            eprintln!("The portal could not open the folder: {e}");
            let _ = gtk::FileLauncher::new(Some(&gio::File::for_path(&folder))).launch_future(window.as_ref()).await;
        }
    });
}

async fn open(folder: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let bus = gio::bus_get_future(gio::BusType::Session).await?;
    // Lets the window come to the front
    let context = gdk::Display::default().map(|d| gdk::prelude::DisplayExt::app_launch_context(&d));
    // GTK wants to know for which app, but the portal decides that.
    let app = gio::AppInfo::create_from_commandline("files", None, gio::AppInfoCreateFlags::SUPPORTS_STARTUP_NOTIFICATION)?;
    let token = context.and_then(|c| c.startup_notify_id(Some(&app), &[])).unwrap_or_default();
    let options = glib::VariantDict::new(None);
    options.insert("activation_token", token.as_str());
    let files = gio::UnixFDList::new();
    let handle = files.append(std::fs::File::open(folder)?)?;
    let what = glib::Variant::tuple_from_iter(["".to_variant(), glib::variant::Handle(handle).to_variant(), options.end()]);
    let name = "org.freedesktop.portal.Desktop";
    let place = "/org/freedesktop/portal/desktop";
    bus.call_with_unix_fd_list_future(
        Some(name),
        place,
        "org.freedesktop.portal.OpenURI",
        "OpenFile",
        Some(&what),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        Some(&files),
    )
    .await?;
    Ok(())
}
