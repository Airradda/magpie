//! Synthetic GTK response checks. Never opens a provider or WebView.
#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use gtk::prelude::*;
    use magpie::browser::{
        BrowserProfile, LoginPlan, PluginProfileId, ProfileStorage, linux::show_login_warning,
    };
    use std::{cell::Cell, rc::Rc};
    gtk::init()?;
    let parent = gtk::Window::new(gtk::WindowType::Toplevel);
    parent.show_all();
    for response in [
        gtk::ResponseType::Cancel,
        gtk::ResponseType::DeleteEvent,
        gtk::ResponseType::Accept,
    ] {
        let plan = LoginPlan::prepare(
            BrowserProfile {
                plugin_id: PluginProfileId("fixture".into()),
                storage: ProfileStorage::Ephemeral,
            },
            &serde_json::json!({
                "loginUrl":"https://fixture.invalid/login?private=hidden",
                "loginWarning":"<b>Fixture</b>", "cookiesToFind":["SID"]
            }),
            |_| true,
        )
        .unwrap();
        let accepted = Rc::new(Cell::new(false));
        let flag = accepted.clone();
        let dialog = show_login_warning(&parent, plan, move |plan| {
            flag.set(plan.pending_warning().is_none());
        })?;
        assert_eq!(
            dialog.property::<String>("text"),
            "Continue to https://fixture.invalid?"
        );
        assert_eq!(
            dialog.property::<String>("secondary-text"),
            "Provider message:\n<b>Fixture</b>"
        );
        assert!(!dialog.property::<bool>("secondary-use-markup"));
        dialog.response(response);
        assert_eq!(accepted.get(), response == gtk::ResponseType::Accept);
    }
    parent.close();
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {}
