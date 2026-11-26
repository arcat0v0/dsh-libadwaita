use dsh_libadwaita::credentials::CredentialStore;
use dsh_libadwaita::protocol::{InitializeResult, ServerInfo};
use dsh_libadwaita::ui::settings::build_preferences_dialog;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

fn descendants(root: &impl IsA<gtk4::Widget>) -> Vec<gtk4::Widget> {
    let mut widgets = Vec::new();
    let mut child = root.first_child();
    while let Some(widget) = child {
        widgets.extend(descendants(&widget));
        child = widget.next_sibling();
        widgets.push(widget);
    }
    widgets
}

#[test]
#[ignore = "requires a GTK display"]
fn settings_dialog_keeps_native_pages_and_offline_status() {
    adw::init().unwrap();
    let window = adw::Window::builder()
        .default_width(900)
        .default_height(700)
        .build();
    window.present();

    let (dialog, handle) = build_preferences_dialog(None, Some(CredentialStore::in_memory()));
    dialog.present(Some(&window));
    assert_eq!(dialog.title(), "Settings");
    assert_eq!(dialog.visible_page().unwrap().title(), "Host Settings");

    let widgets = descendants(&dialog);
    let mut pages: Vec<_> = widgets
        .iter()
        .filter_map(|widget| widget.downcast_ref::<adw::PreferencesPage>())
        .filter(|page| !page.title().is_empty())
        .collect();
    pages.sort_by_key(|page| page.title());
    assert_eq!(
        pages.iter().map(|page| page.title()).collect::<Vec<_>>(),
        [
            "Account",
            "Bridge",
            "General",
            "Host Settings",
            "Models",
            "Shell"
        ],
    );

    let general = pages[2];
    dialog.set_visible_page(general);
    let general_widgets = descendants(general);
    assert!(general_widgets.iter().any(|widget| {
        widget
            .downcast_ref::<adw::ComboRow>()
            .is_some_and(|row| row.title() == "Color Scheme")
    }));
    assert!(general_widgets.iter().any(|widget| {
        widget
            .downcast_ref::<adw::SwitchRow>()
            .is_some_and(|row| row.title() == "Desktop Notifications")
    }));

    let version_row = general_widgets
        .iter()
        .filter_map(|widget| widget.downcast_ref::<adw::ActionRow>())
        .find(|row| row.title() == "dsh Version")
        .unwrap();
    handle.refresh_version_info(Some(&InitializeResult {
        protocol_version: 1,
        dsh_version: "test-version".into(),
        profile_name: "test".into(),
        generation_id: "test".into(),
        server_info: ServerInfo {
            name: "test".into(),
            version: "1".into(),
        },
    }));

    dialog.set_visible_page(pages[1]);
    let bridge_widgets = descendants(pages[1]);
    let bridge_settings = bridge_widgets
        .iter()
        .filter_map(|widget| widget.downcast_ref::<adw::PreferencesGroup>())
        .find(|group| group.title() == "Bridge Settings")
        .unwrap();
    let bridge_widgets = descendants(bridge_settings);
    let status = bridge_widgets
        .iter()
        .filter_map(|widget| widget.downcast_ref::<gtk4::Label>())
        .find(|label| label.label() == "Not connected")
        .unwrap();
    let refresh = bridge_widgets
        .iter()
        .filter_map(|widget| widget.downcast_ref::<gtk4::Button>())
        .find(|button| button.label().as_deref() == Some("Refresh"))
        .unwrap();
    status.set_label("Stale status");
    refresh.emit_clicked();
    let context = gtk4::glib::MainContext::default();
    while context.pending() {
        context.iteration(false);
    }
    assert_eq!(status.label(), "Not connected");
    assert_eq!(version_row.subtitle().as_deref(), Some("test-version"));
    assert!(dialog.close());
    window.close();
}
