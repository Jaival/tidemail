//! Windows notifications for new mail. An unpackaged app needs a Start menu
//! shortcut that carries its AppUserModelID before Windows shows its toasts;
//! `install` creates it once. A click on a toast opens the thread (one
//! message) or shows the window (several).

use std::sync::Mutex;

use tidemail_sync::NewMail;
use windows::{
    core::{Interface, HSTRING},
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{ToastNotification, ToastNotificationManager},
};

use crate::events::{AppEvent, EventTx};

/// A debug build gets its own id and shortcut, so it never replaces the
/// installed app's.
#[cfg(debug_assertions)]
const APP_ID: &str = "Tidemail.Tidemail.Dev";
#[cfg(not(debug_assertions))]
const APP_ID: &str = "Tidemail.Tidemail";
#[cfg(debug_assertions)]
const SHORTCUT: &str = "Tidemail (dev).lnk";
#[cfg(not(debug_assertions))]
const SHORTCUT: &str = "Tidemail.lnk";

/// Lines listed in a toast for several messages.
const MAX_LINES: usize = 3;

/// Toasts on screen or in the notification center; Windows only calls a
/// toast's `Activated` handler while its object lives.
static SHOWN: Mutex<Vec<ToastNotification>> = Mutex::new(Vec::new());
const KEEP: usize = 20;

/// Create the Start menu shortcut if it is missing (on its own thread: COM
/// and disk work stay off the UI thread).
pub fn install() {
    std::thread::spawn(|| {
        if let Err(e) = ensure_shortcut() {
            eprintln!("tidemail: no Start menu shortcut, so no notifications: {e}");
        }
    });
}

fn ensure_shortcut() -> windows::core::Result<()> {
    use windows::Win32::{
        Storage::EnhancedStorage::PKEY_AppUserModel_ID,
        System::Com::{
            CoCreateInstance, CoInitializeEx, IPersistFile, StructuredStorage::PROPVARIANT,
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
        },
        UI::Shell::{IShellLinkW, PropertiesSystem::IPropertyStore, ShellLink},
    };
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Ok(());
    };
    let path = std::path::Path::new(&appdata)
        .join(r"Microsoft\Windows\Start Menu\Programs")
        .join(SHORTCUT);
    if path.exists() {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| windows::core::Error::new(
        windows::core::HRESULT(-1),
        e.to_string(),
    ))?;
    // SAFETY: COM calls on this thread after `CoInitializeEx`; the strings
    // outlive the calls.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(exe.as_os_str()))?;
        let store: IPropertyStore = link.cast()?;
        store.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(APP_ID))?;
        store.Commit()?;
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(path.as_os_str()), true)?;
    }
    Ok(())
}

/// What a toast says: title, text, and the thread a click opens.
pub fn content(mail: &[NewMail]) -> (String, String, Option<i64>) {
    match mail {
        [one] => (one.from.clone(), one.subject.clone(), Some(one.thread_id)),
        _ => {
            let newest_first = mail.iter().rev();
            let mut lines: Vec<String> = newest_first
                .take(MAX_LINES)
                .map(|m| format!("{}: {}", m.from, m.subject))
                .collect();
            if mail.len() > MAX_LINES {
                lines.push(format!("and {} more", mail.len() - MAX_LINES));
            }
            (
                format!("{} new messages", mail.len()),
                lines.join("\n"),
                None,
            )
        }
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Show one toast for a batch of new mail.
pub fn show(mail: &[NewMail], tx: EventTx) {
    if mail.is_empty() {
        return;
    }
    if let Err(e) = try_show(mail, tx) {
        eprintln!("tidemail: notification failed: {e}");
    }
}

fn try_show(mail: &[NewMail], tx: EventTx) -> windows::core::Result<()> {
    let (title, text, thread) = content(mail);
    let xml = format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text>\
         </binding></visual></toast>",
        escape(&title),
        escape(&text)
    );
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    toast.Activated(&TypedEventHandler::new(move |_, _| {
        tx.send(match thread {
            Some(id) => AppEvent::OpenThread(id),
            None => AppEvent::ShowWindow,
        });
        Ok(())
    }))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Show(&toast)?;
    let mut shown = SHOWN.lock().expect("toast list");
    if shown.len() >= KEEP {
        shown.remove(0);
    }
    shown.push(toast);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(n: i64) -> NewMail {
        NewMail {
            account_id: 1,
            thread_id: n,
            from: format!("Sender {n}"),
            subject: format!("Subject {n}"),
        }
    }

    #[test]
    fn one_message_names_sender_and_subject() {
        assert_eq!(
            content(&[mail(7)]),
            ("Sender 7".into(), "Subject 7".into(), Some(7))
        );
    }

    #[test]
    fn a_burst_is_one_toast_newest_first() {
        let (title, text, thread) = content(&[mail(1), mail(2), mail(3), mail(4), mail(5)]);
        assert_eq!(title, "5 new messages");
        assert_eq!(
            text,
            "Sender 5: Subject 5\nSender 4: Subject 4\nSender 3: Subject 3\nand 2 more"
        );
        assert_eq!(thread, None);
    }

    #[test]
    fn escape_keeps_the_xml_valid() {
        assert_eq!(escape("a <b> & \"c\""), "a &lt;b&gt; &amp; &quot;c&quot;");
    }
}
