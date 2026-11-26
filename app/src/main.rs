use dsh_libadwaita::APP_ID;
use dsh_libadwaita::ui::controller::SessionController;
use dsh_libadwaita::ui::desktop::configure_system_style;
use dsh_libadwaita::ui::window::MainWindow;
use gtk4::gio::prelude::*;
use gtk4::prelude::*;
use libadwaita as adw;
use relm4::prelude::*;
use std::cell::OnceCell;
use std::rc::Rc;

extern "C" fn on_terminate(_signal: libc::c_int) {
    std::process::exit(0);
}

#[derive(Debug)]
enum WindowInput {
    Activate,
    OpenSession(String),
    Settings,
}

struct AppWindow {
    window: MainWindow,
    controller: Rc<SessionController>,
}

impl SimpleComponent for AppWindow {
    type Init = (adw::Application, Option<String>);
    type Input = WindowInput;
    type Output = ();
    type Root = adw::ApplicationWindow;
    type Widgets = ();

    fn init_root() -> Self::Root {
        adw::ApplicationWindow::builder()
            .title("dsh")
            .default_width(1280)
            .default_height(820)
            .css_classes(["dsh-window"])
            .build()
    }

    fn init(
        (application, session_id): Self::Init,
        root: Self::Root,
        _sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let window = MainWindow::new(root);
        window.window().set_application(Some(&application));
        let controller = SessionController::new(
            &window,
            window.sidebar().clone(),
            window.conversation_view_rc().clone(),
            window.right_dock().clone(),
        );
        window.set_controller(controller.clone());
        window.present();
        controller.bootstrap_supervisor();
        if let Some(session_id) = session_id {
            controller.follow_session(&session_id);
        }

        ComponentParts {
            model: Self { window, controller },
            widgets: (),
        }
    }

    fn update(&mut self, message: Self::Input, _sender: ComponentSender<Self>) {
        match message {
            WindowInput::Activate => self.window.present(),
            WindowInput::OpenSession(id) => {
                self.window.present();
                self.controller.follow_session(&id);
            }
            WindowInput::Settings => self.controller.open_settings(),
        }
    }
}

fn activate_window(
    window: &OnceCell<Controller<AppWindow>>,
    application: &adw::Application,
    session_id: Option<String>,
) {
    if let Some(window) = window.get() {
        window.emit(session_id.map_or(WindowInput::Activate, WindowInput::OpenSession));
    } else {
        window.get_or_init(|| {
            AppWindow::builder()
                .launch((application.clone(), session_id))
                .detach()
        });
    }
}

fn main() -> adw::glib::ExitCode {
    let application = adw::Application::builder().application_id(APP_ID).build();
    application.connect_startup(|_| configure_system_style());
    unsafe {
        libc::signal(
            libc::SIGTERM,
            on_terminate as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGINT,
            on_terminate as *const () as libc::sighandler_t,
        );
    }

    application.set_accels_for_action("app.settings", &["<Primary>comma"]);
    application.set_accels_for_action("win.toggle-sidebar", &["<Primary>b"]);
    application.set_accels_for_action("win.new-session", &["<Primary>n"]);
    application.set_accels_for_action("window.close", &["<Primary>w"]);
    application.set_accels_for_action(
        "win.show-help-overlay",
        &["<Primary>question", "<Primary><Shift>slash"],
    );

    if application.lookup_action("activate").is_none() {
        let app_weak = application.downgrade();
        let action = gtk4::gio::SimpleAction::new("activate", None);
        action.connect_activate(move |_, _| {
            if let Some(app) = app_weak.upgrade() {
                ApplicationExt::activate(&app);
            }
        });
        application.add_action(&action);
    }

    let window = Rc::new(OnceCell::new());
    let window_for_open = window.clone();
    let app_weak = application.downgrade();
    let open_session_action =
        gtk4::gio::SimpleAction::new("open-session", Some(&gtk4::glib::VariantTy::STRING));
    open_session_action.connect_activate(move |_, param| {
        if let (Some(app), Some(id)) = (app_weak.upgrade(), param.and_then(|value| value.get())) {
            activate_window(&window_for_open, &app, Some(id));
        }
    });
    application.add_action(&open_session_action);

    let window_for_settings = window.clone();
    let settings_action = gtk4::gio::SimpleAction::new("settings", None);
    settings_action.connect_activate(move |_, _| {
        if let Some(window) = window_for_settings.get() {
            window.emit(WindowInput::Settings);
        }
    });
    application.add_action(&settings_action);

    application.connect_activate(move |app| activate_window(&window, app, None));
    application.run()
}
