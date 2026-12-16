//! Android's own features, called from Rust through JNI: the contact list, the
//! share sheet and opening other apps. No Kotlin (design R6).

use std::sync::mpsc;

use jni::{
    JNIEnv,
    objects::{JObject, JString, JValue},
};
use tauri::WebviewWindow;

const READ_CONTACTS: &str = "android.permission.READ_CONTACTS";
/// Nobody has more; it only bounds the work.
const MAX_NUMBERS: usize = 10_000;

type Jni<T> = jni::errors::Result<T>;

/// Runs `f` on Android's main thread with the app's activity, and waits. A
/// Java exception becomes an error instead of crashing the app.
fn on_phone<T: Send + 'static>(
    window: &WebviewWindow,
    f: impl FnOnce(&mut JNIEnv, &JObject) -> Jni<T> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    window
        .with_webview(move |webview| {
            webview.jni_handle().exec(move |env, activity, _| {
                let result = env.with_local_frame(64, |env| f(env, activity));
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_describe();
                    let _ = env.exception_clear();
                }
                // What Java said is in the phone's log; the person can't use it.
                let _ = tx.send(result.map_err(|_| "Your phone refused that.".to_owned()));
            });
        })
        .map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())?
}

pub fn contacts_allowed(window: &WebviewWindow) -> Result<bool, String> {
    on_phone(window, |env, activity| {
        let name = env.new_string(READ_CONTACTS)?;
        let granted = env
            .call_method(
                activity,
                "checkSelfPermission",
                "(Ljava/lang/String;)I",
                &[JValue::Object(&name)],
            )?
            .i()?;
        Ok(granted == 0)
    })
}

/// Shows Android's question. The answer goes to the activity, which Rust can't
/// listen to, so the page waits until the app isn't `covered` any more and then asks
/// `contacts_allowed`.
pub fn ask_for_contacts(window: &WebviewWindow) -> Result<(), String> {
    on_phone(window, |env, activity| {
        let name = env.new_string(READ_CONTACTS)?;
        let names = env.new_object_array(1, "java/lang/String", &name)?;
        env.call_method(
            activity,
            "requestPermissions",
            "([Ljava/lang/String;I)V",
            &[JValue::Object(&names), JValue::Int(1)],
        )?;
        Ok(())
    })
}

/// Whether something, such as Android's question, is covering the app.
pub fn covered(window: &WebviewWindow) -> Result<bool, String> {
    on_phone(window, |env, activity| {
        let focused = env
            .call_method(activity, "hasWindowFocus", "()Z", &[])?
            .z()?;
        Ok(!focused)
    })
}

/// Every phone number in the contact list, as typed there. No names.
pub fn contact_numbers(window: &WebviewWindow) -> Result<Vec<String>, String> {
    on_phone(window, |env, activity| {
        let resolver = env
            .call_method(
                activity,
                "getContentResolver",
                "()Landroid/content/ContentResolver;",
                &[],
            )?
            .l()?;
        let uri = env
            .get_static_field(
                "android/provider/ContactsContract$CommonDataKinds$Phone",
                "CONTENT_URI",
                "Landroid/net/Uri;",
            )?
            .l()?;
        let column = env.new_string("data1")?; // Phone.NUMBER
        let columns = env.new_object_array(1, "java/lang/String", &column)?;
        let none = JObject::null();
        let cursor = env
            .call_method(
                &resolver,
                "query",
                "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
                &[
                    JValue::Object(&uri),
                    JValue::Object(&columns),
                    JValue::Object(&none),
                    JValue::Object(&none),
                    JValue::Object(&none),
                ],
            )?
            .l()?;
        let mut numbers = Vec::new();
        if cursor.is_null() {
            return Ok(numbers);
        }
        while numbers.len() < MAX_NUMBERS
            && env.call_method(&cursor, "moveToNext", "()Z", &[])?.z()?
        {
            let number = env
                .call_method(
                    &cursor,
                    "getString",
                    "(I)Ljava/lang/String;",
                    &[JValue::Int(0)],
                )?
                .l()?;
            if !number.is_null() {
                let number = JString::from(number);
                numbers.push(env.get_string(&number)?.into());
                env.delete_local_ref(number)?;
            }
        }
        env.call_method(&cursor, "close", "()V", &[])?;
        Ok(numbers)
    })
}

/// Opens a web address in whichever app handles it.
pub fn open(window: &WebviewWindow, url: String) -> Result<(), String> {
    on_phone(window, move |env, activity| {
        let url = env.new_string(url)?;
        let uri = env
            .call_static_method(
                "android/net/Uri",
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&url)],
            )?
            .l()?;
        let action = env.new_string("android.intent.action.VIEW")?;
        let intent = env.new_object(
            "android/content/Intent",
            "(Ljava/lang/String;Landroid/net/Uri;)V",
            &[JValue::Object(&action), JValue::Object(&uri)],
        )?;
        env.call_method(
            activity,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&intent)],
        )?;
        Ok(())
    })
}

/// Opens Android's share sheet: WhatsApp, Instagram and the rest.
pub fn share(window: &WebviewWindow, text: String) -> Result<(), String> {
    on_phone(window, move |env, activity| {
        let action = env.new_string("android.intent.action.SEND")?;
        let intent = env.new_object(
            "android/content/Intent",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&action)],
        )?;
        let mime = env.new_string("text/plain")?;
        env.call_method(
            &intent,
            "setType",
            "(Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&mime)],
        )?;
        let key = env.new_string("android.intent.extra.TEXT")?;
        let text = env.new_string(text)?;
        env.call_method(
            &intent,
            "putExtra",
            "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&key), JValue::Object(&text)],
        )?;
        let title = JObject::null();
        let chooser = env
            .call_static_method(
                "android/content/Intent",
                "createChooser",
                "(Landroid/content/Intent;Ljava/lang/CharSequence;)Landroid/content/Intent;",
                &[JValue::Object(&intent), JValue::Object(&title)],
            )?
            .l()?;
        env.call_method(
            activity,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&chooser)],
        )?;
        Ok(())
    })
}
