/// Native Windows toast delivery. This module never registers an application or changes
/// notification settings. The installer must already have provided a valid AppUserModelID.
pub async fn notify_completion(
    app_id: &str,
    agent: &str,
    session_title: &str,
) -> Result<(), String> {
    if app_id.trim().is_empty() || app_id.len() > 256 || app_id.chars().any(char::is_control) {
        return Err(
            "A registered Windows application identity is required for notifications.".into(),
        );
    }
    let app_id = app_id.to_owned();
    let xml = completion_xml(agent, session_title);
    #[cfg(not(windows))]
    {
        let _ = (app_id, xml);
        return Err("Windows notifications require Windows.".into());
    }
    #[cfg(windows)]
    tauri::async_runtime::spawn_blocking(move || show(&app_id, &xml))
        .await
        .map_err(|_| "Windows notification worker stopped.".to_string())?
}

fn escape(value: &str, limit: usize) -> String {
    value
        .chars()
        .filter(|value| !value.is_control())
        .take(limit)
        .fold(String::new(), |mut text, value| {
            match value {
                '&' => text.push_str("&amp;"),
                '<' => text.push_str("&lt;"),
                '>' => text.push_str("&gt;"),
                '"' => text.push_str("&quot;"),
                value if value == char::from(39) => text.push_str("&apos;"),
                _ => text.push(value),
            }
            text
        })
}

fn completion_xml(agent: &str, title: &str) -> String {
    format!("<toast duration=\"short\"><visual><binding template=\"ToastGeneric\"><text>{} finished</text><text>{}</text></binding></visual><audio silent=\"true\"/></toast>", escape(agent, 48), escape(title, 160))
}

#[cfg(windows)]
fn show(app_id: &str, xml: &str) -> Result<(), String> {
    use windows::{
        core::HSTRING,
        Data::Xml::Dom::XmlDocument,
        Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
        UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe {
                RoUninitialize();
            }
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|error| {
        format!(
            "Could not initialize Windows notifications ({:#x}).",
            error.code().0
        )
    })?;
    let _apartment = Apartment;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))
        .map_err(|error| {
            format!(
                "Windows could not open the registered notification identity ({:#x}).",
                error.code().0
            )
        })?;
    let setting = notifier.Setting().map_err(|error| {
        format!(
            "Could not read Windows notification permission ({:#x}).",
            error.code().0
        )
    })?;
    if setting != NotificationSetting::Enabled {
        return Err("Notifications are disabled for Trayvora or by Windows policy.".into());
    }
    let document =
        XmlDocument::new().map_err(|_| "Could not create the Windows notification document.")?;
    document
        .LoadXml(&HSTRING::from(xml))
        .map_err(|_| "Could not prepare the Windows notification.")?;
    let toast = ToastNotification::CreateToastNotification(&document)
        .map_err(|_| "Could not create the Windows notification.")?;
    notifier.Show(&toast).map_err(|error| {
        format!(
            "Windows did not accept the notification ({:#x}).",
            error.code().0
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escapes_and_limits_title_without_exposing_answer_text() {
        let xml = completion_xml("Codex <agent>", &("A&<\"'".to_owned() + &"x".repeat(400)));
        assert!(xml.contains("Codex &lt;agent&gt; finished"));
        assert!(xml.contains("A&amp;&lt;&quot;&apos;"));
        assert!(xml.len() < 500);
        assert!(!completion_xml("Claude", "title\n\0").contains('\0'));
    }
}
