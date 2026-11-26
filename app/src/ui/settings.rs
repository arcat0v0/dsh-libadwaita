use crate::connection::{BridgeConnection, ConnectionError};
use crate::credentials::{CredentialStore, DEFAULT_PROVIDER};
use crate::settings_cas::{api_key_failure, conflict_revision, SettingsRevisionCache};
use crate::protocol::*;
use crate::ui::controller::{tokio_runtime, SessionController};
use adw::prelude::*;
use gtk4::prelude::*;
use libadwaita as adw;
use relm4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc::unbounded_channel, RwLock};

const DSH_VERSION_FALLBACK: &str = "Not connected";
const PROTOCOL_VERSION_FALLBACK: &str = "1";

pub struct SettingsDialogHandle {
    component: Controller<SettingsDialog>,
    revisions: Rc<RefCell<SettingsRevisionCache>>,
}

impl SettingsDialogHandle {
    pub fn refresh(&self) {
        self.component.emit(SettingsInput::Refresh);
    }

    pub fn apply_revision(&self, namespace: &str, revision: u64) {
        self.revisions.borrow_mut().apply_updated(namespace, revision);
    }

    pub fn refresh_model_catalog(&self) {
        self.component.emit(SettingsInput::RefreshCatalog);
    }

    pub fn refresh_version_info(&self, init: Option<&InitializeResult>) {
        self.component.emit(SettingsInput::VersionInfo(init.cloned()));
    }

    pub(crate) fn dialog(&self) -> &adw::PreferencesDialog {
        self.component.widget()
    }
}

#[derive(Debug)]
enum SettingsInput {
    Refresh,
    RefreshCatalog,
    VersionInfo(Option<InitializeResult>),
}

struct SettingsDialog {
    refresh: Rc<dyn Fn()>,
    refresh_catalog: Rc<dyn Fn()>,
}

struct SettingsInit {
    controller: Option<Rc<SessionController>>,
    store: Option<CredentialStore>,
    revisions: Rc<RefCell<SettingsRevisionCache>>,
}

#[relm4::component]
impl Component for SettingsDialog {
    type Init = SettingsInit;
    type Input = SettingsInput;
    type Output = ();
    type CommandOutput = ();

    view! {
        adw::PreferencesDialog {
            set_title: "Settings",
            #[name = "host_page"]
            add = &adw::PreferencesPage {
                set_title: "Host Settings",
                set_icon_name: Some("preferences-system-symbolic"),
            },
            add = &adw::PreferencesPage {
                set_title: "General",
                set_icon_name: Some("preferences-other-symbolic"),
                add = &adw::PreferencesGroup {
                    set_title: "Appearance",
                    set_description: Some("Theme, language, font size, and desktop notifications"),
                    #[name = "locale_row"]
                    add = &adw::ComboRow {
                        set_title: "Language",
                    },
                    #[name = "locale_status"]
                    add = &gtk4::Label {
                        set_label: "Language preference is stored locally; some surfaces apply it after a restart.",
                        set_wrap: true,
                        set_xalign: 0.0,
                        set_css_classes: &["dim-label", "caption"],
                    },
                    #[name = "theme_row"]
                    add = &adw::ComboRow {
                        set_title: "Color Scheme",
                    },
                    #[name = "font_row"]
                    add = &adw::SpinRow {
                        set_title: "Font Size",
                        set_subtitle: "Applied to the current process",
                        set_digits: 0,
                    },
                    #[name = "dev_tools_row"]
                    add = &adw::SwitchRow {
                        set_title: "Developer Tools",
                        set_subtitle: "Show trajectory view and execution traces",
                    },
                    #[name = "notifications_row"]
                    add = &adw::SwitchRow {
                        set_title: "Desktop Notifications",
                        set_subtitle: "Notify when a background turn completes",
                    },
                    #[name = "theme_status"]
                    add = &gtk4::Label {
                        set_label: "Theme and font preferences are stored locally.",
                        set_wrap: true,
                        set_xalign: 0.0,
                        set_css_classes: &["dim-label", "caption"],
                    },
                },
                add = &adw::PreferencesGroup {
                    set_title: "System &amp; Version",
                    set_description: Some("Bridge protocol and dsh runtime status"),
                    #[name = "dsh_version"]
                    add = &adw::ActionRow {
                        set_title: "dsh Version",
                        set_subtitle: DSH_VERSION_FALLBACK,
                    },
                    #[name = "protocol_version"]
                    add = &adw::ActionRow {
                        set_title: "Protocol Version",
                        set_subtitle: PROTOCOL_VERSION_FALLBACK,
                    },
                    add = &gtk4::Expander {
                        set_label: Some("Recent diagnostics"),
                        #[name = "diagnostics_list"]
                        #[wrap(Some)]
                        set_child = &gtk4::Box {
                            set_orientation: gtk4::Orientation::Vertical,
                            set_spacing: 2,
                        },
                    },
                },
            },
            #[name = "models_page"]
            add = &adw::PreferencesPage {
                set_title: "Models",
                set_icon_name: Some("network-server-symbolic"),
            },
            #[name = "account_page"]
            add = &adw::PreferencesPage {
                set_title: "Account",
                set_icon_name: Some("avatar-default-symbolic"),
            },
            add = &adw::PreferencesPage {
                set_title: "Shell",
                set_icon_name: Some("utilities-terminal-symbolic"),
                add = &adw::PreferencesGroup {
                    set_title: "Terminal Execution",
                    set_description: Some("Sandbox policy and terminal execution parameters"),
                    add = &adw::ActionRow {
                        set_title: "Command Timeout",
                        set_subtitle: "300 seconds",
                    },
                },
            },
            #[name = "bridge_page"]
            add = &adw::PreferencesPage {
                set_title: "Bridge",
                set_icon_name: Some("network-workgroup-symbolic"),
            },
        }
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let widgets = view_output!();
        let model = bind_preferences(&root, &widgets, init, sender);
        ComponentParts { model, widgets }
    }

    fn update_with_view(
        &mut self,
        widgets: &mut Self::Widgets,
        message: Self::Input,
        _sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match message {
            SettingsInput::Refresh => (self.refresh)(),
            SettingsInput::RefreshCatalog => (self.refresh_catalog)(),
            SettingsInput::VersionInfo(Some(init)) => {
                widgets.dsh_version.set_subtitle(&init.dsh_version);
                widgets.protocol_version.set_subtitle(&init.protocol_version.to_string());
            }
            SettingsInput::VersionInfo(None) => {
                widgets.dsh_version.set_subtitle(DSH_VERSION_FALLBACK);
                widgets.protocol_version.set_subtitle(PROTOCOL_VERSION_FALLBACK);
            }
        }
    }
}

enum FormWidget {
    Bool(adw::SwitchRow),
    Number(adw::SpinRow),
    Text(adw::EntryRow),
    Enum(adw::ComboRow, Vec<String>),
}

struct FormField {
    key: String,
    widget: FormWidget,
}

struct BridgeViewData {
    settings: Result<SettingsResult, String>,
    descriptors: Result<SettingsDescribeResult, String>,
    goal: Result<GoalGetResult, String>,
}

pub(crate) fn rpc_receiver<P, R>(
    conn: Arc<RwLock<Option<BridgeConnection>>>,
    method: &'static str,
    params: P,
    timeout: Duration,
) -> tokio::sync::mpsc::UnboundedReceiver<Result<R, String>>
where
    P: serde::Serialize + Send + 'static,
    R: serde::de::DeserializeOwned + Send + 'static,
{    let (sender, receiver) = unbounded_channel();
    tokio_runtime().spawn(async move {
        let conn_opt = conn.read().await.clone();
        let result = match conn_opt {
            Some(conn) => conn
                .call::<P, R>(method, params, timeout)
                .await
                .map_err(|err| err.to_string()),
            None => Err("Not connected".to_string()),
        };
        let _ = sender.send(result);
    });
    receiver
}
async fn account_sign_in_request<P: serde::Serialize + Send + 'static>(
    conn: Arc<RwLock<Option<BridgeConnection>>>,
    method: &'static str,
    params: P,
) -> Option<AccountView> {
    rpc_receiver::<_, AccountStatusResult>(conn, method, params, Duration::from_secs(10))
        .recv()
        .await?
        .ok()
        .map(|result| result.state)
}

async fn run_account_sign_in(
    conn: Arc<RwLock<Option<BridgeConnection>>>,
    cancel_requested: &Cell<bool>,
    note: &gtk4::Label,
) -> &'static str {
    let Some(mut state) = account_sign_in_request(conn.clone(), METHOD_ACCOUNT_SIGN_IN, serde_json::json!({})).await else {
        return "Could not start browser sign-in. Check the connection and try again.";
    };
    let Some(attempt_id) = state.attempt.as_ref().map(|attempt| attempt.id.clone()) else {
        return "Sign-in attempt unavailable. Try again.";
    };
    let mut browser_opened = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(600);
    let outcome = loop {
        let Some(attempt) = state.attempt.filter(|attempt| attempt.id == attempt_id) else {
            return "Sign-in attempt is no longer active.";
        };
        match attempt.phase {
            AccountSignInPhase::Succeeded => return "Signed in. Account credentials saved.",
            AccountSignInPhase::Cancelled => return "Sign-in cancelled.",
            AccountSignInPhase::Expired => return "Sign-in expired. Try again.",
            AccountSignInPhase::Failed => return match attempt.error_code.as_deref() {
                Some("storage") => "Could not save account credentials. Unlock your desktop keyring and try again.",
                _ => "DeepSeek sign-in failed. Try again.",
            },
            _ => {}
        }
        if cancel_requested.get() {
            break "Sign-in cancelled.";
        }
        if std::time::Instant::now() >= deadline {
            break "Sign-in timed out. Try again.";
        }
        match attempt.phase {
            AccountSignInPhase::WaitingBrowser if !browser_opened => {
                if let Some(url) = attempt.authorize_url.as_deref() {
                    let valid = gtk4::glib::Uri::parse(url, gtk4::glib::UriFlags::NONE)
                        .is_ok_and(|uri| uri.scheme() == "https" && uri.host().is_some() && uri.userinfo().is_none());
                    if !valid || gtk4::gio::AppInfo::launch_default_for_uri(url, None::<&gtk4::gio::AppLaunchContext>).is_err() {
                        break "Could not open the sign-in page in your browser.";
                    }
                    browser_opened = true;
                    note.set_label("Complete sign-in in your browser…");
                }
            }
            AccountSignInPhase::Exchanging | AccountSignInPhase::Committing => {
                note.set_label("Finishing sign-in…");
            }
            _ => {}
        }
        gtk4::glib::timeout_future(Duration::from_millis(600)).await;
        let Some(current) = account_sign_in_request(conn.clone(), METHOD_ACCOUNT_STATUS, serde_json::json!({})).await else {
            break "Could not get sign-in status. Check the connection and try again.";
        };
        state = current;
    };
    let cancelled = account_sign_in_request(conn, METHOD_ACCOUNT_CANCEL_SIGN_IN, AccountCancelSignInParams { attempt_id }).await;
    match cancelled.and_then(|state| state.attempt).map(|attempt| attempt.phase) {
        Some(AccountSignInPhase::Succeeded) => "Signed in. Account credentials saved.",
        Some(AccountSignInPhase::Cancelled | AccountSignInPhase::Expired | AccountSignInPhase::Failed) => outcome,
        _ => "Could not confirm the sign-in was cancelled. Check account status before retrying.",
    }
}

fn spawn_settings_mutate(
    conn: Arc<RwLock<Option<BridgeConnection>>>,
    params: SettingsMutateParams,
) -> tokio::sync::mpsc::UnboundedReceiver<Result<serde_json::Value, ConnectionError>> {
    let (sender, receiver) = unbounded_channel();
    tokio_runtime().spawn(async move {
        let conn_opt = conn.read().await.clone();
        let result = match conn_opt {
            Some(conn) => conn
                .call::<SettingsMutateParams, serde_json::Value>(
                    METHOD_SETTINGS_MUTATE,
                    params,
                    Duration::from_secs(15),
                )
                .await,
            None => Err(ConnectionError::Closed),
        };
        let _ = sender.send(result);
    });
    receiver
}

fn report_mutate_outcome(
    revisions: &RefCell<SettingsRevisionCache>,
    namespace: &str,
    result: Result<serde_json::Value, ConnectionError>,
    status: &gtk4::Label,
    saved_text: &str,
) {
    match result {
        Ok(_) => status.set_label(saved_text),
        Err(err) => match conflict_revision(&err) {
            Some(actual) => {
                revisions
                    .borrow_mut()
                    .apply_conflict_actual(namespace, actual);
                status.set_label(&format!(
                    "Settings conflict; host revision {} loaded — retry save",
                    actual
                ));
            }
            None => status.set_label(&format!("Host setting unavailable: {}", err)),
        },
    }
}

fn persist_setting(
    conn: Arc<RwLock<Option<BridgeConnection>>>,
    revisions: Rc<RefCell<SettingsRevisionCache>>,
    namespace: String,
    key: String,
    value: serde_json::Value,
    revision: u64,
    status: gtk4::Label,
) {
    let expected = revisions.borrow().revision(&namespace).unwrap_or(revision);
    let mut patch = serde_json::Map::new();
    patch.insert(key, value);
    let params = SettingsMutateParams {
        namespace: Some(namespace.clone()),
        patch: serde_json::Value::Object(patch),
        expected_revision: Some(expected),
    };
    let rx = spawn_settings_mutate(conn, params);
    gtk4::glib::MainContext::default().spawn_local(async move {
        let mut rx = rx;
        if let Some(result) = rx.recv().await {
            report_mutate_outcome(&revisions, &namespace, result, &status, "Preference saved to Host settings");
        } else {
            status.set_label("Host setting unavailable");
        }
    });
}

fn bind_preferences(
    dialog: &adw::PreferencesDialog,
    widgets: &SettingsDialogWidgets,
    SettingsInit { controller, store, revisions }: SettingsInit,
    sender: ComponentSender<SettingsDialog>,
) -> SettingsDialog {
    let SettingsDialogWidgets {
        account_page,
        bridge_page,
        dev_tools_row,
        diagnostics_list,
        font_row,
        host_page,
        locale_row,
        locale_status,
        models_page,
        notifications_row,
        theme_row,
        theme_status,
        ..
    } = widgets;
    let prefs = controller
        .as_ref()
        .map(|ctrl| ctrl.prefs_snapshot())
        .unwrap_or_default();

    let locale_model = gtk4::StringList::new(&[
        "System",
        "English",
        "中文",
        "Deutsch",
        "Español",
        "Français",
        "日本語",
        "Português",
        "Русский",
    ]);
    let locale_selected = match prefs.locale.as_deref() {
        Some("en") => 1,
        Some("zh") => 2,
        Some("de") => 3,
        Some("es") => 4,
        Some("fr") => 5,
        Some("ja") => 6,
        Some("pt") => 7,
        Some("ru") => 8,
        _ => 0,
    };
    locale_row.set_model(Some(&locale_model));
    locale_row.set_selected(locale_selected);
    let locale_config: Rc<RefCell<Option<(String, String, u64)>>> =
        Rc::new(RefCell::new(None));
    let locale_config_for_change = locale_config.clone();
    let locale_status_for_change = locale_status.clone();
    let locale_controller = controller.clone();
    let revisions_locale = revisions.clone();
    locale_row.connect_selected_notify(move |row| {
        let code = match row.selected() {
            1 => "en",
            2 => "zh",
            3 => "de",
            4 => "es",
            5 => "fr",
            6 => "ja",
            7 => "pt",
            8 => "ru",
            _ => "system",
        };
        if let Some(ctrl) = locale_controller.as_ref() {
            ctrl.set_locale_preference(code);
        }
        if let (Some(config), Some(ctrl)) = (
            locale_config_for_change.borrow().clone(),
            locale_controller.as_ref(),
        ) {
            persist_setting(
                ctrl.connection_handle(),
                revisions_locale.clone(),
                config.0,
                config.1,
                serde_json::json!(code),
                config.2,
                locale_status_for_change.clone(),
            );
        }
    });

    let theme_model = gtk4::StringList::new(&["System", "Light", "Dark"]);
    theme_row.set_model(Some(&theme_model));
    theme_row.set_selected(0);
    let theme_config: Rc<RefCell<Option<(String, String, u64)>>> =
        Rc::new(RefCell::new(None));
    let theme_config_for_change = theme_config.clone();
    let ctrl_theme = controller.clone();
    let revisions_theme = revisions.clone();
    let theme_status_for_change = theme_status.clone();
    theme_row.connect_selected_notify(move |row| {
        let value = match row.selected() {
            1 => "light",
            2 => "dark",
            _ => "system",
        };
        if let Some(ctrl) = &ctrl_theme {
            ctrl.set_theme_preference(value);
            if let Some(config) = theme_config_for_change.borrow().clone() {
                persist_setting(
                    ctrl.connection_handle(),
                    revisions_theme.clone(),
                    config.0,
                    config.1,
                    serde_json::json!(value),
                    config.2,
                    theme_status_for_change.clone(),
                );
            }
        }
    });

    let font_adjustment = gtk4::Adjustment::new(
        prefs.font_size.unwrap_or(100) as f64,
        80.0,
        160.0,
        1.0,
        10.0,
        0.0,
    );
    font_row.set_adjustment(Some(&font_adjustment));
    let ctrl_font = controller.clone();
    font_row.connect_changed(move |row| {
        if let Some(ctrl) = &ctrl_font {
            ctrl.set_font_size(row.value() as u32);
        }
    });

    dev_tools_row.set_active(prefs.developer_tools);
    let ctrl_dev = controller.clone();
    dev_tools_row.connect_active_notify(move |row| {
        if let Some(ctrl) = &ctrl_dev {
            ctrl.set_developer_tools(row.is_active());
        }
    });

    notifications_row.set_active(prefs.notifications_enabled);
    let ctrl_notifications = controller.clone();
    notifications_row.connect_active_notify(move |row| {
        if let Some(ctrl) = &ctrl_notifications {
            ctrl.set_notifications_enabled(row.is_active());
        }
    });

    let host_status = gtk4::Label::builder()
        .label("Loading Host settings…")
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    let host_status_group = adw::PreferencesGroup::builder().build();
    host_status_group.add(&host_status);
    host_page.add(&host_status_group);

    let describe_controller = controller.clone();
    let locale_row_for_schema = locale_row.clone();
    let locale_status_for_schema = locale_status.clone();
    let locale_config_for_schema = locale_config.clone();
    let theme_config_for_schema = theme_config.clone();
    let theme_row_for_schema = theme_row.clone();
    let theme_status_for_schema = theme_status.clone();
    let host_page_for_schema = host_page.clone();
    let host_status_for_schema = host_status.clone();
    let host_controller = controller.clone();
    let revisions_describe = revisions.clone();
    let revisions_typed = revisions.clone();
    if let Some(ctrl) = describe_controller {
        let rx = rpc_receiver::<serde_json::Value, SettingsDescribeResult>(
            ctrl.connection_handle(),
            METHOD_SETTINGS_DESCRIBE,
            serde_json::json!({}),
            Duration::from_secs(10),
        );
        gtk4::glib::MainContext::default().spawn_local(async move {
            let mut rx = rx;
            let Some(Ok(result)) = rx.recv().await else {
                locale_status_for_schema.set_label("Locale settings unavailable");
                theme_status_for_schema.set_label("Host settings unavailable; preferences stored locally");
                host_status_for_schema.set_label("Host settings unavailable");
                return;
            };
            revisions_describe
                .borrow_mut()
                .seed_from_descriptors(&result.namespaces);
            if let Some(descriptor) = result
                .namespaces
                .iter()
                .find(|descriptor| descriptor.ns == "locale")
            {
                if let Some(key) = crate::settings_model::find_key(
                    &descriptor.schema,
                    &["language", "locale", "lang"],
                ) {
                    if let Some(current) = descriptor.value.get(&key).and_then(|value| value.as_str()) {
                        let index = match current {
                            "en" => 1,
                            "zh" => 2,
                            "de" => 3,
                            "es" => 4,
                            "fr" => 5,
                            "ja" => 6,
                            "pt" => 7,
                            "ru" => 8,
                            _ => 0,
                        };
                        locale_row_for_schema.set_selected(index);
                    }
                    *locale_config_for_schema.borrow_mut() =
                        Some((descriptor.ns.clone(), key, descriptor.revision));
                    locale_row_for_schema.set_sensitive(true);
                    locale_status_for_schema.set_label("Locale is stored in Host settings");
                } else {
                    locale_status_for_schema.set_label("Locale namespace has no language field");
                }
            } else {
                locale_status_for_schema.set_label("Locale settings unavailable in this profile");
            }
            if let Some(descriptor) = result
                .namespaces
                .iter()
                .find(|descriptor| descriptor.ns == "ui-theme")
            {
                if let Some(key) = crate::settings_model::find_key(
                    &descriptor.schema,
                    &["colorScheme", "theme", "mode"],
                ) {
                    if let Some(current) = descriptor.value.get(&key).and_then(|value| value.as_str()) {
                        let index = match current {
                            "light" => 1,
                            "dark" => 2,
                            _ => 0,
                        };
                        theme_row_for_schema.set_selected(index);
                    }
                    *theme_config_for_schema.borrow_mut() =
                        Some((descriptor.ns.clone(), key, descriptor.revision));
                    theme_status_for_schema.set_label("Theme is stored in Host settings");
                }
            }

            let targets = [
                "agent-loop",
                "subagent",
                "subagent-model-selection",
                "web",
                "web-search-deepseek",
                "web-deepseek-api",
                "bash-sandbox",
                "pwsh-sandbox",
                "shell",
                "session-log-deepseek",
                "ui-settings",
            ];
            let mut rendered = 0;
            for target in targets {
                let Some(descriptor) = result
                    .namespaces
                    .iter()
                    .find(|descriptor| descriptor.ns == target)
                else {
                    continue;
                };
                let fields = crate::settings_model::fields_from_schema(
                    &descriptor.schema,
                    &descriptor.value,
                );
                if fields.is_empty() {
                    continue;
                }
                let group = adw::PreferencesGroup::builder()
                    .title(&descriptor.ns)
                    .description(format!("revision {}", descriptor.revision))
                    .build();
                let mut form_fields = Vec::new();
                for field in fields {
                    let widget = match field.kind {
                        crate::settings_model::FieldKind::Bool => {
                            let row = adw::SwitchRow::builder()
                                .title(&field.label)
                                .active(field.value.as_bool().unwrap_or(false))
                                .build();
                            group.add(&row);
                            FormWidget::Bool(row)
                        }
                        crate::settings_model::FieldKind::Number => {
                            let value = field.value.as_f64().unwrap_or(0.0);
                            let adjustment = gtk4::Adjustment::new(
                                value,
                                0.0,
                                1_000_000.0,
                                1.0,
                                10.0,
                                0.0,
                            );
                            let row = adw::SpinRow::builder()
                                .title(&field.label)
                                .adjustment(&adjustment)
                                .digits(0)
                                .build();
                            group.add(&row);
                            FormWidget::Number(row)
                        }
                        crate::settings_model::FieldKind::Text => {
                            let row = adw::EntryRow::builder()
                                .title(&field.label)
                                .text(
                                    field
                                        .value
                                        .as_str()
                                        .unwrap_or_default(),
                                )
                                .build();
                            group.add(&row);
                            FormWidget::Text(row)
                        }
                        crate::settings_model::FieldKind::Enum(options) => {
                            let model = gtk4::StringList::new(
                                &options
                                    .iter()
                                    .map(String::as_str)
                                    .collect::<Vec<_>>(),
                            );
                            let selected = field
                                .value
                                .as_str()
                                .and_then(|value| {
                                    options.iter().position(|option| option == value)
                                })
                                .unwrap_or(0) as u32;
                            let row = adw::ComboRow::builder()
                                .title(&field.label)
                                .model(&model)
                                .selected(selected)
                                .build();
                            group.add(&row);
                            FormWidget::Enum(row, options)
                        }
                        crate::settings_model::FieldKind::Unavailable => continue,
                    };
                    form_fields.push(FormField {
                        key: field.key,
                        widget,
                    });
                }
                let save_row = adw::ActionRow::builder().build();
                let save_button = gtk4::Button::builder()
                    .label("Save")
                    .css_classes(["suggested-action"])
                    .valign(gtk4::Align::Center)
                    .build();
                let status_label = gtk4::Label::builder()
                    .label("")
                    .xalign(0.0)
                    .css_classes(["dimension", "caption"])
                    .build();
                group.add(&status_label);
                let namespace = descriptor.ns.clone();
                let revision = descriptor.revision;
                let conn = host_controller
                    .as_ref()
                    .map(|ctrl| ctrl.connection_handle());
                let form_fields = Rc::new(RefCell::new(form_fields));
                let status_for_save = status_label.clone();
                let revisions_for_save = revisions_typed.clone();
                save_button.connect_clicked(move |_| {
                    let Some(conn) = conn.clone() else {
                        return;
                    };
                    let expected = revisions_for_save
                        .borrow()
                        .revision(&namespace)
                        .unwrap_or(revision);
                    let mut patch = serde_json::Map::new();
                    for field in form_fields.borrow().iter() {
                        let value = match &field.widget {
                            FormWidget::Bool(row) => serde_json::json!(row.is_active()),
                            FormWidget::Number(row) => {
                                let value = row.value();
                                if value.fract() == 0.0 {
                                    serde_json::json!(value as i64)
                                } else {
                                    serde_json::json!(value)
                                }
                            }
                            FormWidget::Text(row) => serde_json::json!(row.text().to_string()),
                            FormWidget::Enum(row, options) => {
                                let index = row.selected() as usize;
                                serde_json::json!(options.get(index).cloned().unwrap_or_default())
                            }
                        };
                        patch.insert(field.key.clone(), value);
                    }
                    let params = SettingsMutateParams {
                        namespace: Some(namespace.clone()),
                        patch: serde_json::Value::Object(patch),
                        expected_revision: Some(expected),
                    };
                    let rx = spawn_settings_mutate(conn, params);
                    let status = status_for_save.clone();
                    let revisions = revisions_for_save.clone();
                    let namespace_for_report = namespace.clone();
                    gtk4::glib::MainContext::default().spawn_local(async move {
                        let mut rx = rx;
                        if let Some(result) = rx.recv().await {
                            report_mutate_outcome(
                                &revisions,
                                &namespace_for_report,
                                result,
                                &status,
                                "Saved",
                            );
                        } else {
                            status.set_label("Save failed");
                        }
                    });
                });
                save_row.add_suffix(&save_button);
                group.add(&save_row);
                host_page_for_schema.add(&group);
                rendered += 1;
            }
            if rendered == 0 {
                host_status_for_schema.set_label("No typed Host settings namespaces available");
            } else {
                host_status_for_schema.set_label(&format!("{} namespaces available", rendered));
            }
        });
    }
    let diagnostics_conn = controller.as_ref().map(|ctrl| ctrl.connection_handle());
    let load_diagnostics: Rc<dyn Fn()> = {
        let conn = diagnostics_conn.clone();
        let list = diagnostics_list.clone();
        Rc::new(move || {
            let Some(conn) = conn.clone() else {
                return;
            };
            let rx = rpc_receiver::<serde_json::Value, DiagnosticsRecentResult>(
                conn,
                METHOD_DIAGNOSTICS_RECENT,
                serde_json::json!({}),
                Duration::from_secs(5),
            );
            let list_for_ui = list.clone();
            gtk4::glib::MainContext::default().spawn_local(async move {
                let mut rx = rx;
                let Some(Ok(result)) = rx.recv().await else {
                    return;
                };
                while let Some(child) = list_for_ui.first_child() {
                    list_for_ui.remove(&child);
                }
                if result.entries.is_empty() {
                    let row = adw::ActionRow::builder().title("No recent diagnostics").build();
                    list_for_ui.append(&row);
                    return;
                }
                for entry in result.entries.iter().rev() {
                    let row = gtk4::Label::builder()
                        .label(entry)
                        .xalign(0.0)
                        .wrap(true)
                        .css_classes(["monospace", "caption", "dim-label"])
                        .build();
                    list_for_ui.append(&row);
                }
            });
        })
    };

    let cred_store = store.unwrap_or_default();
    let current_key_opt = cred_store.get_key(DEFAULT_PROVIDER);
    let initial_masked = current_key_opt
        .as_ref()
        .map(|k| CredentialStore::mask_key(k))
        .unwrap_or_else(|| "Not configured".to_string());

    let deepseek_group = adw::PreferencesGroup::builder()
        .title("DeepSeek Provider")
        .description("API key configuration and credentials management")
        .build();

    let status_row = adw::ActionRow::builder()
        .title("Key Status")
        .subtitle(&format!("Masked: {}", initial_masked))
        .build();
    deepseek_group.add(&status_row);

    let key_entry_row = adw::PasswordEntryRow::builder()
        .title("New API Key")
        .build();
    deepseek_group.add(&key_entry_row);

    let update_row = adw::ActionRow::builder().build();
    let update_btn = gtk4::Button::builder()
        .label("Save / Rotate Key")
        .css_classes(["suggested-action"])
        .valign(gtk4::Align::Center)
        .build();

    let store_c = cred_store.clone();
    let ctrl_c = controller.clone();
    let entry_c = key_entry_row.clone();
    let status_c = status_row.clone();
    let verify_conn = controller.as_ref().map(|ctrl| ctrl.connection_handle());

    update_btn.connect_clicked(move |_| {
        let text = entry_c.text().to_string();
        match api_key_failure(&text) {
            Some("keyBlank") => {
                status_c.set_subtitle("Key is blank — type a key before saving");
                return;
            }
            Some(_) => {
                status_c.set_subtitle(
                    "Key must be printable ASCII without spaces, quote wrapping, or NAME=value paste",
                );
                return;
            }
            None => {}
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let _ = store_c.set_key(DEFAULT_PROVIDER, trimmed);
        if let Some(ctrl) = &ctrl_c {
            ctrl.rotate_credential(DEFAULT_PROVIDER, trimmed);
        }
        status_c.set_subtitle(&format!(
            "Masked: {} — verifying…",
            CredentialStore::mask_key(trimmed)
        ));
        entry_c.set_text("");
        if let Some(conn) = verify_conn.clone() {
            let rx = rpc_receiver::<serde_json::Value, AccountStatusResult>(
                conn,
                METHOD_ACCOUNT_STATUS,
                serde_json::json!({}),
                Duration::from_secs(10),
            );
            let status = status_c.clone();
            gtk4::glib::MainContext::default().spawn_local(async move {
                let mut rx = rx;
                match rx.recv().await {
                    Some(Ok(result)) => status.set_subtitle(match result.state.status {
                        AccountStatus::CredentialStored => "Key saved. A DeepSeek account is also connected.",
                        AccountStatus::SignedOut => "Key saved. No DeepSeek account is connected.",
                    }),
                    Some(Err(_)) | None => {
                        status.set_subtitle("Key saved; verification unavailable (offline or service missing)")
                    }
                }
            });
        }
    });
    update_row.add_suffix(&update_btn);
    deepseek_group.add(&update_row);
    models_page.add(&deepseek_group);

    let records_group = adw::PreferencesGroup::builder()
        .title("Credential Records")
        .description("Metadata only; secret values are never rendered")
        .build();
    let records_list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    records_group.add(&records_list);
    let records_result = gtk4::Label::builder()
        .label("")
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    records_group.add(&records_result);
    let records_refresh = gtk4::Button::builder().label("Refresh records").build();
    records_group.add(&records_refresh);
    models_page.add(&records_group);

    let records_conn = controller.as_ref().map(|ctrl| ctrl.connection_handle());
    let load_records = {
        let conn = records_conn.clone();
        let list = records_list.clone();
        let result_label = records_result.clone();
        Rc::new(move || {
            let Some(conn) = conn.clone() else {
                result_label.set_label("Not connected");
                return;
            };
            let rx = rpc_receiver::<serde_json::Value, CredentialRecordsListResult>(
                conn.clone(),
                METHOD_CREDENTIALS_RECORDS_LIST,
                serde_json::json!({}),
                Duration::from_secs(10),
            );
            let list_for_ui = list.clone();
            let label_for_ui = result_label.clone();
            let conn_for_actions = conn.clone();
            gtk4::glib::MainContext::default().spawn_local(async move {
                let mut rx = rx;
                let Some(Ok(result)) = rx.recv().await else {
                    label_for_ui.set_label("Credential records unavailable");
                    return;
                };
                while let Some(child) = list_for_ui.first_child() {
                    list_for_ui.remove(&child);
                }
                if result.records.is_empty() {
                    let row = adw::ActionRow::builder()
                        .title("No credential records")
                        .build();
                    list_for_ui.append(&row);
                    return;
                }
                for record in result.records {
                    let row = adw::ActionRow::builder()
                        .title(&record.key)
                        .subtitle(format!(
                            "{} · configured={} · writable={}",
                            record.kind, record.configured, record.writable
                        ))
                        .build();
                    let read = gtk4::Button::builder()
                        .label("Read")
                        .css_classes(["flat"])
                        .valign(gtk4::Align::Center)
                        .build();
                    let read_key = record.key.clone();
                    let read_conn = conn_for_actions.clone();
                    let read_label = label_for_ui.clone();
                    read.connect_clicked(move |_| {
                        let rx = rpc_receiver::<CredentialRecordReadParams, CredentialRecordReadResult>(
                            read_conn.clone(),
                            METHOD_CREDENTIALS_RECORDS_READ,
                            CredentialRecordReadParams {
                                key: read_key.clone(),
                            },
                            Duration::from_secs(10),
                        );
                        let label = read_label.clone();
                        gtk4::glib::MainContext::default().spawn_local(async move {
                            let mut rx = rx;
                            match rx.recv().await {
                                Some(Ok(read)) => label.set_label(&format!(
                                    "{} · kind={:?} · hasKey={:?} · env={:?}",
                                    read.key, read.kind, read.has_key, read.env_names
                                )),
                                _ => label.set_label("Record read failed"),
                            }
                        });
                    });
                    row.add_suffix(&read);
                    let edit = gtk4::Button::builder()
                        .label("Edit")
                        .css_classes(["flat"])
                        .valign(gtk4::Align::Center)
                        .build();
                    let edit_key = record.key.clone();
                    let edit_conn = conn_for_actions.clone();
                    let edit_label = label_for_ui.clone();
                    let edit_parent = list_for_ui.clone();
                    edit.connect_clicked(move |_| {
                        let dialog = adw::Dialog::builder()
                            .title("Edit Credential Record")
                            .content_width(480)
                            .build();
                        let content = gtk4::Box::builder()
                            .orientation(gtk4::Orientation::Vertical)
                            .spacing(10)
                            .margin_start(16)
                            .margin_end(16)
                            .margin_top(16)
                            .margin_bottom(16)
                            .build();
                        let entry = adw::EntryRow::builder()
                            .title("Record JSON")
                            .text(r#"{"kind":"api-key"}"#)
                            .build();
                        let entry_list = gtk4::ListBox::builder()
                            .css_classes(["boxed-list"])
                            .selection_mode(gtk4::SelectionMode::None)
                            .build();
                        entry_list.append(&entry);
                        content.append(&entry_list);
                        let save = gtk4::Button::builder()
                            .label("Save")
                            .css_classes(["suggested-action"])
                            .build();
                        let dialog_for_save = dialog.clone();
                        let entry_for_save = entry.clone();
                        let key_for_save = edit_key.clone();
                        let conn_for_save = edit_conn.clone();
                        let label_for_save = edit_label.clone();
                        save.connect_clicked(move |_| {
                            let Ok(record) =
                                serde_json::from_str::<serde_json::Value>(&entry_for_save.text())
                            else {
                                label_for_save.set_label("Invalid record JSON");
                                return;
                            };
                            let rx = rpc_receiver::<
                                CredentialRecordModifyParams,
                                CredentialRecordMutationResult,
                            >(
                                conn_for_save.clone(),
                                METHOD_CREDENTIALS_RECORDS_MODIFY,
                                CredentialRecordModifyParams {
                                    key: key_for_save.clone(),
                                    record,
                                },
                                Duration::from_secs(10),
                            );
                            let label = label_for_save.clone();
                            gtk4::glib::MainContext::default().spawn_local(async move {
                                let mut rx = rx;
                                match rx.recv().await {
                                    Some(Ok(meta)) => label.set_label(&format!(
                                        "Updated {} · configured={}",
                                        meta.metadata.key, meta.metadata.configured
                                    )),
                                    _ => label.set_label("Record modify failed"),
                                }
                            });
                            dialog_for_save.close();
                        });
                        content.append(&save);
                        dialog.set_child(Some(&content));
                        dialog.present(Some(&edit_parent));
                    });
                    row.add_suffix(&edit);
                    let delete = gtk4::Button::builder()
                        .label("Delete")
                        .css_classes(["flat", "destructive-action"])
                        .valign(gtk4::Align::Center)
                        .build();
                    let delete_key = record.key.clone();
                    let delete_conn = conn_for_actions.clone();
                    let delete_label = label_for_ui.clone();
                    delete.connect_clicked(move |_| {
                        let rx = rpc_receiver::<CredentialRecordDeleteParams, CredentialRecordMutationResult>(
                            delete_conn.clone(),
                            METHOD_CREDENTIALS_RECORDS_DELETE,
                            CredentialRecordDeleteParams {
                                key: delete_key.clone(),
                            },
                            Duration::from_secs(10),
                        );
                        let label = delete_label.clone();
                        gtk4::glib::MainContext::default().spawn_local(async move {
                            let mut rx = rx;
                            match rx.recv().await {
                                Some(Ok(meta)) => label.set_label(&format!(
                                    "Deleted {} · configured={}",
                                    meta.metadata.key, meta.metadata.configured
                                )),
                                _ => label.set_label("Delete failed"),
                            }
                        });
                    });
                    row.add_suffix(&delete);
                    list_for_ui.append(&row);
                }
            });
        })
    };
    let load_records_for_button = load_records.clone();
    records_refresh.connect_clicked(move |_| load_records_for_button());
    load_records();

    let catalog_group = adw::PreferencesGroup::builder()
        .title("Model Catalog")
        .description("Providers and models reported by the bridge")
        .build();
    let catalog_list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    catalog_group.add(&catalog_list);
    let catalog_status = gtk4::Label::builder()
        .label("Loading model catalog…")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label", "caption"])
        .build();
    catalog_group.add(&catalog_status);
    let catalog_refresh = gtk4::Button::builder().label("Refresh catalog").build();
    catalog_group.add(&catalog_refresh);
    models_page.add(&catalog_group);

    let catalog_conn = controller.as_ref().map(|ctrl| ctrl.connection_handle());
    let load_catalog = {
        let conn = catalog_conn.clone();
        let list = catalog_list.clone();
        let status = catalog_status.clone();
        Rc::new(move || {
            let Some(conn) = conn.clone() else {
                status.set_label("Not connected");
                return;
            };
            let rx = rpc_receiver::<serde_json::Value, ModelCatalogResult>(
                conn,
                METHOD_MODEL_CATALOG,
                serde_json::json!({}),
                Duration::from_secs(10),
            );
            let list_for_ui = list.clone();
            let status_for_ui = status.clone();
            gtk4::glib::MainContext::default().spawn_local(async move {
                let mut rx = rx;
                let Some(Ok(catalog)) = rx.recv().await else {
                    status_for_ui.set_label("Model catalog unavailable");
                    return;
                };
                while let Some(child) = list_for_ui.first_child() {
                    list_for_ui.remove(&child);
                }
                if catalog.providers.is_empty() {
                    status_for_ui.set_label("No model providers configured");
                    return;
                }
                status_for_ui.set_label(&format!(
                    "default: {}/{}",
                    catalog.default_provider, catalog.default_model
                ));
                for provider in catalog.providers {
                    let row = adw::ActionRow::builder()
                        .title(&provider.name)
                        .subtitle(format!(
                            "{} · {}",
                            provider.id,
                            if provider.configured {
                                "configured"
                            } else {
                                "not configured"
                            }
                        ))
                        .build();
                    list_for_ui.append(&row);
                    for model in provider.models {
                        let model_row = adw::ActionRow::builder()
                            .title(&model.display_name)
                            .subtitle(format!(
                                "{} · context {}",
                                model.id,
                                model
                                    .context_window
                                    .map(|value| value.to_string())
                                    .unwrap_or_else(|| "?".to_string())
                            ))
                            .build();
                        list_for_ui.append(&model_row);
                    }
                }
            });
        })
    };
    let catalog_sender = sender.input_sender().clone();
    catalog_refresh.connect_clicked(move |_| {
        let _ = catalog_sender.send(SettingsInput::RefreshCatalog);
    });
    load_catalog();


    if let Some(ctrl) = controller.as_ref() {
        let rx = rpc_receiver::<serde_json::Value, ModelCatalogResult>(
            ctrl.connection_handle(),
            METHOD_MODEL_CATALOG,
            serde_json::json!({}),
            Duration::from_secs(10),
        );
        let list_for_ui = catalog_list.clone();
        let status_for_ui = catalog_status.clone();
        gtk4::glib::MainContext::default().spawn_local(async move {
            let mut rx = rx;
            let Some(Ok(catalog)) = rx.recv().await else {
                status_for_ui.set_label("Model catalog unavailable");
                return;
            };
            while let Some(child) = list_for_ui.first_child() {
                list_for_ui.remove(&child);
            }
            if catalog.providers.is_empty() {
                status_for_ui.set_label("No model providers configured");
                return;
            }
            status_for_ui.set_label(&format!(
                "default: {}/{}",
                catalog.default_provider, catalog.default_model
            ));
            for provider in catalog.providers {
                let row = adw::ActionRow::builder()
                    .title(&provider.name)
                    .subtitle(format!(
                        "{} · {}",
                        provider.id,
                        if provider.configured {
                            "configured"
                        } else {
                            "not configured"
                        }
                    ))
                    .build();
                list_for_ui.append(&row);
                for model in provider.models {
                    let model_row = adw::ActionRow::builder()
                        .title(&model.display_name)
                        .subtitle(format!(
                            "{} · context {}",
                            model.id,
                            model
                                .context_window
                                .map(|value| value.to_string())
                                .unwrap_or_else(|| "?".to_string())
                        ))
                        .build();
                    list_for_ui.append(&model_row);
                }
            }
        });
    }

    let account_group = adw::PreferencesGroup::builder()
        .title("Account Status")
        .description("DeepSeek account state from the bridge")
        .build();
    let account_state_label = gtk4::Label::builder()
        .label("Not loaded")
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    account_group.add(&account_state_label);
    let account_profile_label = gtk4::Label::builder()
        .label("")
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    account_group.add(&account_profile_label);
    let account_balance_label = gtk4::Label::builder()
        .label("")
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    account_group.add(&account_balance_label);
    let account_actions = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let account_refresh = gtk4::Button::builder().label("Refresh").build();
    let account_sign_out = gtk4::Button::builder()
        .label("Sign out")
        .css_classes(["destructive-action"])
        .build();
    let account_sign_in = gtk4::Button::with_label("Sign in with browser");
    account_sign_in.add_css_class("suggested-action");
    let account_cancel = gtk4::Button::with_label("Cancel sign-in");
    account_cancel.set_visible(false);
    account_actions.append(&account_sign_in);
    account_actions.append(&account_cancel);
    account_actions.append(&account_refresh);
    account_actions.append(&account_sign_out);
    account_group.add(&account_actions);
    let browser_note = gtk4::Label::builder()
        .label("")
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    account_group.add(&browser_note);
    let account_conn = controller
        .as_ref()
        .map(|ctrl| ctrl.connection_handle());
    let load_account = {
        let conn = account_conn.clone();
        let state_label = account_state_label.clone();
        let profile_label = account_profile_label.clone();
        let balance_label = account_balance_label.clone();
        Rc::new(move || {
            let Some(conn) = conn.clone() else {
                state_label.set_label("Not connected");
                return;
            };
            state_label.set_label("Loading…");
            let status_rx = rpc_receiver::<serde_json::Value, AccountStatusResult>(
                conn.clone(),
                METHOD_ACCOUNT_STATUS,
                serde_json::json!({}),
                Duration::from_secs(10),
            );
            let state_for_status = state_label.clone();
            gtk4::glib::MainContext::default().spawn_local(async move {
                let mut rx = status_rx;
                if let Some(Ok(result)) = rx.recv().await {
                    state_for_status.set_label(match result.state.status {
                        AccountStatus::SignedOut => "Signed out",
                        AccountStatus::CredentialStored => "Account credentials saved",
                    });
                } else {
                    state_for_status.set_label("Account status unavailable");
                }
            });
            let profile_rx = rpc_receiver::<serde_json::Value, AccountProfileResult>(
                conn.clone(),
                METHOD_ACCOUNT_PROFILE,
                serde_json::json!({}),
                Duration::from_secs(10),
            );
            let profile_for_ui = profile_label.clone();
            gtk4::glib::MainContext::default().spawn_local(async move {
                let mut rx = profile_rx;
                match rx.recv().await {
                    Some(Ok(result)) => match result.profile {
                        Some(profile) => profile_for_ui.set_label(
                            &serde_json::to_string_pretty(&profile)
                                .unwrap_or_else(|_| profile.to_string()),
                        ),
                        None => profile_for_ui.set_label("No profile"),
                    },
                    _ => profile_for_ui.set_label("Profile unavailable"),
                }
            });
            let balance_rx = rpc_receiver::<serde_json::Value, AccountBalanceResult>(
                conn.clone(),
                METHOD_ACCOUNT_BALANCE,
                serde_json::json!({}),
                Duration::from_secs(10),
            );
            let balance_for_ui = balance_label.clone();
            gtk4::glib::MainContext::default().spawn_local(async move {
                let mut rx = balance_rx;
                match rx.recv().await {
                    Some(Ok(result)) => match result.balance {
                        Some(balance) => balance_for_ui.set_label(
                            &serde_json::to_string_pretty(&balance)
                                .unwrap_or_else(|_| balance.to_string()),
                        ),
                        None => balance_for_ui.set_label("Balance unavailable"),
                    },
                    _ => balance_for_ui.set_label("Balance unavailable"),
                }
            });
        })
    };
    let load_for_button = load_account.clone();
    account_refresh.connect_clicked(move |_| load_for_button());
    let cancel_requested = Rc::new(Cell::new(false));
    let cancel_from_button = cancel_requested.clone();
    account_cancel.connect_clicked(move |button| {
        cancel_from_button.set(true);
        button.set_sensitive(false);
    });
    let cancel_on_close = cancel_requested.clone();
    dialog.connect_closed(move |_| cancel_on_close.set(true));
    account_sign_in.set_sensitive(account_conn.is_some());
    let sign_in_conn = account_conn.clone();
    let refresh_after_login = load_account.clone();
    let sign_out_during_login = account_sign_out.clone();
    account_sign_in.connect_clicked(move |button| {
        let Some(conn) = sign_in_conn.clone() else {
            return;
        };
        let cancel_requested = cancel_requested.clone();
        cancel_requested.set(false);
        button.set_sensitive(false);
        account_cancel.set_sensitive(true);
        account_cancel.set_visible(true);
        sign_out_during_login.set_sensitive(false);
        let button = button.clone();
        let cancel = account_cancel.clone();
        let sign_out = sign_out_during_login.clone();
        let note = browser_note.clone();
        let refresh = refresh_after_login.clone();
        gtk4::glib::MainContext::default().spawn_local(async move {
            note.set_label("Preparing browser sign-in…");
            let outcome = run_account_sign_in(conn, &cancel_requested, &note).await;
            note.set_label(outcome);
            cancel.set_visible(false);
            sign_out.set_sensitive(true);
            button.set_sensitive(true);
            refresh();
        });
    });
    let sign_out_conn = account_conn.clone();
    let state_for_sign_out = account_state_label.clone();
    let refresh_after_sign_out = load_account.clone();
    account_sign_out.connect_clicked(move |_| {
        let Some(conn) = sign_out_conn.clone() else {
            return;
        };
        let rx = rpc_receiver::<serde_json::Value, AccountSignOutResult>(
            conn,
            METHOD_ACCOUNT_SIGN_OUT,
            serde_json::json!({}),
            Duration::from_secs(10),
        );
        let label = state_for_sign_out.clone();
        let refresh = refresh_after_sign_out.clone();
        gtk4::glib::MainContext::default().spawn_local(async move {
            let mut rx = rx;
            match rx.recv().await {
                Some(Ok(result)) if result.state.status == AccountStatus::SignedOut => refresh(),
                _ => label.set_label("Sign out failed"),
            }
        });
    });
    load_account();

    account_page.add(&account_group);
    let editor_group = adw::PreferencesGroup::builder()
        .title("Settings Editor")
        .description("Editable namespace values with expectedRevision CAS")
        .build();
    let editor_namespace = adw::EntryRow::builder().title("Namespace").build();
    editor_group.add(&editor_namespace);
    let editor_revision = adw::EntryRow::builder().title("Expected revision").build();
    editor_group.add(&editor_revision);
    let editor_patch = gtk4::TextView::builder()
        .editable(true)
        .monospace(true)
        .top_margin(4)
        .bottom_margin(4)
        .left_margin(4)
        .right_margin(4)
        .build();
    let editor_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(120)
        .max_content_height(240)
        .child(&editor_patch)
        .build();
    editor_group.add(&editor_scroll);
    let editor_banner = adw::Banner::builder()
        .title("Settings changed elsewhere. Draft kept; refresh to reconcile revision.")
        .revealed(false)
        .build();
    editor_group.add(&editor_banner);
    let editor_status = gtk4::Label::builder()
        .label("")
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    editor_group.add(&editor_status);
    let editor_actions = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .build();
    let editor_reload = gtk4::Button::builder().label("Reload").build();
    let editor_save = gtk4::Button::builder()
        .label("Save")
        .css_classes(["suggested-action"])
        .build();
    editor_actions.append(&editor_reload);
    editor_actions.append(&editor_save);
    editor_group.add(&editor_actions);
    bridge_page.add(&editor_group);

    let editor_conn = controller.as_ref().map(|ctrl| ctrl.connection_handle());
    let load_editor = {
        let conn = editor_conn.clone();
        let namespace_row = editor_namespace.clone();
        let revision_row = editor_revision.clone();
        let patch_view = editor_patch.clone();
        let status = editor_status.clone();
        Rc::new(move || {
            let Some(conn) = conn.clone() else {
                status.set_label("Not connected");
                return;
            };
            let rx = rpc_receiver::<serde_json::Value, SettingsDescribeResult>(
                conn.clone(),
                METHOD_SETTINGS_DESCRIBE,
                serde_json::json!({}),
                Duration::from_secs(10),
            );
            let namespace_row = namespace_row.clone();
            let revision_row = revision_row.clone();
            let patch_view = patch_view.clone();
            let status = status.clone();
            gtk4::glib::MainContext::default().spawn_local(async move {
                let mut rx = rx;
                match rx.recv().await {
                    Some(Ok(result)) => {
                        if let Some(first) = result.namespaces.first() {
                            namespace_row.set_text(&first.ns);
                            revision_row.set_text(&first.revision.to_string());
                            let text = serde_json::to_string_pretty(&first.value)
                                .unwrap_or_else(|_| "{}".to_string());
                            patch_view.buffer().set_text(&text);
                            status.set_label("Loaded namespace");
                        } else {
                            status.set_label("No settings namespaces");
                        }
                    }
                    _ => status.set_label("settings/describe failed"),
                }
            });
        })
    };
    let reload_for_button = load_editor.clone();
    editor_reload.connect_clicked(move |_| reload_for_button());

    let save_conn = editor_conn.clone();
    let namespace_for_save = editor_namespace.clone();
    let revision_for_save = editor_revision.clone();
    let patch_for_save = editor_patch.clone();
    let status_for_save = editor_status.clone();
    let banner_for_save = editor_banner.clone();
    let load_for_save = load_editor.clone();
    editor_save.connect_clicked(move |_| {
        let Some(conn) = save_conn.clone() else {
            return;
        };
        let buffer = patch_for_save.buffer();
        let (start, end) = buffer.bounds();
        let patch_text = buffer.text(&start, &end, false).to_string();
        let patch: serde_json::Value = match serde_json::from_str(&patch_text) {
            Ok(value) => value,
            Err(err) => {
                status_for_save.set_label(&format!("Invalid JSON: {}", err));
                return;
            }
        };
        let namespace = namespace_for_save.text().to_string();
        let revision = revision_for_save.text().parse::<u64>().ok();
        let params = SettingsMutateParams {
            namespace: if namespace.trim().is_empty() {
                None
            } else {
                Some(namespace)
            },
            patch,
            expected_revision: revision,
        };
        let rx = rpc_receiver::<SettingsMutateParams, serde_json::Value>(
            conn,
            METHOD_SETTINGS_MUTATE,
            params,
            Duration::from_secs(15),
        );
        let status = status_for_save.clone();
        let banner = banner_for_save.clone();
        let load_for_save = load_for_save.clone();
        gtk4::glib::MainContext::default().spawn_local(async move {
            let mut rx = rx;
            match rx.recv().await {
                Some(Ok(value)) => {
                    banner.set_revealed(false);
                    status.set_label(&format!(
                        "Saved: {}",
                        serde_json::to_string(&value).unwrap_or_default()
                    ));
                    load_for_save();
                }
                Some(Err(err)) => {
                    if err.contains("-32020") || err.to_lowercase().contains("conflict") {
                        banner.set_revealed(true);
                        status.set_label("Conflict: draft retained");
                    } else {
                        status.set_label(&format!("Save failed: {}", err));
                    }
                }
                None => status.set_label("Save failed"),
            }
        });
    });
    load_editor();

    let settings_group = adw::PreferencesGroup::builder()
        .title("Bridge Settings")
        .description("Read-only values and schema descriptors from dsh")
        .build();
    let settings_values_label = gtk4::Label::builder()
        .label("Loading settings…")
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    settings_group.add(&settings_values_label);
    let descriptors_label = gtk4::Label::builder()
        .label("Loading descriptors…")
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    settings_group.add(&descriptors_label);
    bridge_page.add(&settings_group);

    let goal_group = adw::PreferencesGroup::builder()
        .title("Goal Activity")
        .description("Read-only active goal for the current session")
        .build();
    let goal_title_label = gtk4::Label::builder()
        .label("Loading goal…")
        .wrap(true)
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    goal_group.add(&goal_title_label);
    let goal_detail_label = gtk4::Label::builder()
        .label("")
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    goal_group.add(&goal_detail_label);
    bridge_page.add(&goal_group);

    let refresh_row = adw::ActionRow::builder().title("Live bridge views").build();
    let refresh_button = gtk4::Button::builder()
        .label("Refresh")
        .valign(gtk4::Align::Center)
        .build();
    refresh_row.add_suffix(&refresh_button);
    settings_group.add(&refresh_row);

    let refresh_controller = controller.clone();
    let diagnostics_loader = load_diagnostics.clone();
    let values_for_refresh = settings_values_label.clone();
    let descriptors_for_refresh = descriptors_label.clone();
    let goal_title_for_refresh = goal_title_label.clone();
    let goal_detail_for_refresh = goal_detail_label.clone();
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        diagnostics_loader();
        values_for_refresh.set_label("Loading settings…");
        descriptors_for_refresh.set_label("Loading descriptors…");
        goal_title_for_refresh.set_label("Loading goal…");
        goal_detail_for_refresh.set_label("");

        let Some(ctrl) = refresh_controller.as_ref() else {
            values_for_refresh.set_label("Not connected");
            descriptors_for_refresh.set_label("Not connected");
            goal_title_for_refresh.set_label("Not connected");
            return;
        };
        let conn_arc = ctrl.connection_handle();
        let session_id = ctrl.active_session_id();
        let values_label = values_for_refresh.clone();
        let descriptors_label = descriptors_for_refresh.clone();
        let goal_title = goal_title_for_refresh.clone();
        let goal_detail = goal_detail_for_refresh.clone();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<BridgeViewData>();

        gtk4::glib::MainContext::default().spawn_local(async move {
            if let Some(data) = receiver.recv().await {
                match data.settings {
                    Ok(result) => {
                        let text = serde_json::to_string_pretty(&result.settings)
                            .unwrap_or_else(|_| "{}".to_string());
                        values_label.set_label(&text);
                    }
                    Err(err) => values_label.set_label(&format!("settings/get failed: {}", err)),
                }
                match data.descriptors {
                    Ok(result) => {
                        let text = result
                            .namespaces
                            .iter()
                            .map(|ns| format!("{} · revision {}", ns.ns, ns.revision))
                            .collect::<Vec<_>>()
                            .join("\n");
                        descriptors_label.set_label(if text.is_empty() {
                            "No descriptors"
                        } else {
                            &text
                        });
                    }
                    Err(err) => {
                        descriptors_label.set_label(&format!("settings/describe failed: {}", err))
                    }
                }
                match data.goal {
                    Ok(result) => match result.goal {
                        Some(goal) => {
                            goal_title.set_label(&format!(
                                "{} · {} · rev {}",
                                goal.id, goal.phase, goal.revision
                            ));
                            goal_detail.set_label(&format!(
                                "Objective: {}\nRounds: {}/{}\nActivation: {}\nCreated: {}\nUpdated: {}",
                                goal.objective,
                                goal.rounds_started,
                                goal.max_goal_rounds,
                                goal.activation,
                                goal.created_at,
                                goal.updated_at
                            ));
                        }
                        None => {
                            goal_title.set_label("No active goal");
                            goal_detail.set_label("The current session has no goal.");
                        }
                    },
                    Err(err) => {
                        goal_title.set_label("Goal unavailable");
                        goal_detail.set_label(&format!("goal/get failed: {}", err));
                    }
                }
            }
        });

        tokio_runtime().spawn(async move {
            let conn_opt = conn_arc.read().await.clone();
            let Some(conn) = conn_opt else {
                let _ = sender.send(BridgeViewData {
                    settings: Err("Not connected".to_string()),
                    descriptors: Err("Not connected".to_string()),
                    goal: Err("Not connected".to_string()),
                });
                return;
            };
            let settings = conn
                .call::<crate::protocol::SettingsGetParams, SettingsResult>(
                    crate::protocol::METHOD_SETTINGS_GET,
                    crate::protocol::SettingsGetParams { keys: None },
                    std::time::Duration::from_secs(5),
                )
                .await
                .map_err(|err| err.to_string());
            let descriptors = conn
                .call::<serde_json::Value, SettingsDescribeResult>(
                    crate::protocol::METHOD_SETTINGS_DESCRIBE,
                    serde_json::json!({}),
                    std::time::Duration::from_secs(5),
                )
                .await
                .map_err(|err| err.to_string());
            let goal = match session_id {
                Some(session_id) => conn
                    .call::<crate::protocol::GoalGetParams, GoalGetResult>(
                        crate::protocol::METHOD_GOAL_GET,
                        crate::protocol::GoalGetParams { session_id },
                        std::time::Duration::from_secs(5),
                    )
                    .await
                    .map_err(|err| err.to_string()),
                None => Ok(GoalGetResult { goal: None }),
            };
            let _ = sender.send(BridgeViewData {
                settings,
                descriptors,
                goal,
            });
        });
    });

    let refresh_sender = sender.input_sender().clone();
    refresh_button.connect_clicked(move |_| {
        let _ = refresh_sender.send(SettingsInput::Refresh);
    });
    refresh();

    SettingsDialog {
        refresh,
        refresh_catalog: load_catalog,
    }
}

pub fn build_preferences_dialog(
    controller: Option<Rc<SessionController>>,
    store: Option<CredentialStore>,
) -> (adw::PreferencesDialog, SettingsDialogHandle) {
    let revisions = Rc::new(RefCell::new(SettingsRevisionCache::new()));
    let component = SettingsDialog::builder()
        .launch(SettingsInit {
            controller,
            store,
            revisions: revisions.clone(),
        })
        .detach();
    let handle = SettingsDialogHandle { component, revisions };
    (handle.dialog().clone(), handle)
}
