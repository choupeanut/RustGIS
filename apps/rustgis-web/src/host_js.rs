//! The JavaScript side of `host.rs`: the calls into the host page's `window.rustgisHost`.
//! Every member is read when it is used and only counts when it is a function; whatever the page
//! gives is hostile input (a getter that throws, a list of a billion entries, a name of a megabyte).

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::host::{self, Bytes, HostCommand, HostQueue, Raw};
use crate::parts::Notes;

/// Host commands waiting for the next frame.
pub type Queue = Rc<RefCell<HostQueue>>;

/// What the host page made of a pick.
pub enum Taken {
    /// It left the pick to the browser's dialog.
    Fallthrough,
    /// The files to read (none when it cancelled or everything was refused); its notices and the
    /// web addresses it gave are already in `notes` and the queue.
    Files(Vec<web_sys::File>),
}

fn note(notes: &Notes, text: String, error: bool) {
    notes.lock().unwrap_or_else(|e| e.into_inner()).push((text, error));
}

/// `window.rustgisHost` and its member `name`, when that is a function.
fn member(name: &str) -> Option<(JsValue, js_sys::Function)> {
    let window = web_sys::window()?;
    let host = js_sys::Reflect::get(&window, &"rustgisHost".into()).ok()?;
    if !host.is_object() {
        return None;
    }
    let function = js_sys::Reflect::get(&host, &name.into()).ok()?.dyn_into::<js_sys::Function>().ok()?;
    Some((host, function))
}

/// A member of a host's object, `None` when it is missing, `undefined` or `null`, or reading it throws.
fn get(object: &JsValue, key: &str) -> Option<JsValue> {
    js_sys::Reflect::get(object, &key.into()).ok().filter(|v| !v.is_undefined() && !v.is_null())
}

fn set(object: &js_sys::Object, key: &str, value: &JsValue) {
    // A plain object we made: setting a member can't fail.
    let _ = js_sys::Reflect::set(object, &key.into(), value);
}

/// What a thrown or rejected value says: an `Error`'s message, else the value as text.
fn reason(error: &JsValue) -> String {
    let text = get(error, "message").and_then(|m| m.as_string()).or_else(|| error.as_string()).unwrap_or_default();
    host::short(&text)
}

/// The address as the page sees it: a relative one (`/data/a.tif`) made absolute, for the app's
/// fetch layer takes only absolute ones. One that can't be made so is left for the command to refuse.
fn resolve(url: &str) -> String {
    let base = web_sys::window().and_then(|w| w.location().href().ok());
    match base {
        Some(base) => web_sys::Url::new_with_base(url, &base).map(|u| u.href()).unwrap_or_else(|_| url.to_string()),
        None => url.to_string(),
    }
}

/// Starts the host's `pick`, if it has one, now: the host may need the click's user activation. The
/// answer, which may be a promise, is given to [`take_pick`].
pub fn call_pick(purpose: &str, many: bool) -> Option<Result<JsValue, JsValue>> {
    let (host_page, pick) = member("pick")?;
    let (word, _) = host::host_purpose(purpose);
    let extensions = js_sys::Array::new();
    for extension in host::host_extensions(purpose) {
        extensions.push(&JsValue::from_str(&extension));
    }
    let options = js_sys::Object::new();
    set(&options, "purpose", &JsValue::from_str(word));
    set(&options, "extensions", &extensions);
    set(&options, "multiple", &JsValue::from_bool(many));
    Some(pick.call1(&host_page, &options))
}

/// One entry of the host's answer, and the bytes it gave.
fn read_entry(item: &JsValue) -> (Raw, Option<js_sys::Uint8Array>) {
    let name = get(item, "name").and_then(|n| n.as_string());
    let url = get(item, "url").map(|u| u.as_string().unwrap_or_default());
    let (bytes, view) = match get(item, "bytes") {
        None => (Bytes::Missing, None),
        Some(value) => {
            let view = if let Some(array) = value.dyn_ref::<js_sys::Uint8Array>() {
                Some(array.clone())
            } else {
                value.dyn_ref::<js_sys::ArrayBuffer>().map(|buffer| js_sys::Uint8Array::new(buffer.as_ref()))
            };
            match view {
                Some(view) => (Bytes::Len(view.length() as usize), Some(view)),
                None => (Bytes::Bad, None),
            }
        }
    };
    (Raw { name, bytes, url }, view)
}

/// Reads the host's answer to the pick started by [`call_pick`]: files to read through the
/// browser's own path (`read_together`, with its limits), web addresses queued to add or open. What
/// is left out, and what failed, is said in `notes`.
pub async fn take_pick(
    call: Result<JsValue, JsValue>,
    purpose: &str,
    many: bool,
    mark: &str,
    data_upload: bool,
    notes: &Notes,
    queue: &Queue,
) -> Taken {
    let answer = match call {
        Ok(value) => JsFuture::from(js_sys::Promise::resolve(&value)).await,
        Err(error) => Err(error),
    };
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) => {
            note(notes, host::pick_failed(&reason(&error)), true);
            return Taken::Files(Vec::new());
        }
    };
    // `null` leaves the pick to the browser's dialog; an empty list is the host cancelling.
    if answer.is_null() || answer.is_undefined() {
        return Taken::Fallthrough;
    }
    if !js_sys::Array::is_array(&answer) {
        note(notes, host::bad_answer(), true);
        return Taken::Files(Vec::new());
    }
    let list: js_sys::Array = answer.unchecked_into();
    let total = list.length() as usize;
    let (mut raws, mut views) = (Vec::new(), Vec::new());
    for index in 0..total.min(host::MAX_ENTRIES) {
        let (raw, view) = read_entry(&list.get(index as u32));
        raws.push(raw);
        views.push(view);
    }
    let (word, _) = host::host_purpose(purpose);
    let plan = host::plan(&raws, total, word, many);
    for (text, error) in plan.notes {
        note(notes, text, error);
    }
    let mut full = 0;
    for command in plan.urls {
        if queue.borrow_mut().push(command.resolved(resolve)).is_err() {
            full += 1;
        }
    }
    if full > 0 {
        note(notes, host::queue_full(full), true);
    }
    // The same size refusals as the browser's own picker, made before any bytes are copied into a
    // file: read_together makes them again on what is left.
    let picked: Vec<(String, js_sys::Uint8Array)> =
        plan.files.into_iter().filter_map(|(index, name)| views.get_mut(index)?.take().map(|view| (name, view))).collect();
    let metadata: Vec<(String, f64)> = picked.iter().map(|(name, view)| (name.clone(), f64::from(view.length()))).collect();
    let markers = if mark.is_empty() || mark == rustgis_ui_egui::SHAPEFILE_PICK {
        crate::picker::cst_markers(metadata.iter().map(|(name, _)| name.clone()))
    } else {
        Default::default()
    };
    let (refused, errors) =
        if data_upload { crate::picker::refused_uploads(mark, &metadata, &markers) } else { (vec![false; picked.len()], Vec::new()) };
    for error in errors {
        note(notes, error, true);
    }
    let mut files = Vec::new();
    for ((name, view), refused) in picked.into_iter().zip(refused) {
        if refused {
            continue;
        }
        let parts = js_sys::Array::new();
        parts.push(&view);
        match web_sys::File::new_with_u8_array_sequence(&parts, &name) {
            Ok(file) => files.push(file),
            Err(error) => note(notes, format!("{name}: {}", reason(&error)), true),
        }
    }
    Taken::Files(files)
}

/// Starts the host's `save`, if it has one: `None` leaves the file to the browser's download. The
/// error is the host's synchronous throw, already worded.
pub fn start_save(name: &str, bytes: &[u8]) -> Option<Result<JsValue, String>> {
    let (host_page, save) = member("save")?;
    let argument = js_sys::Object::new();
    set(&argument, "name", &JsValue::from_str(name));
    set(&argument, "bytes", &js_sys::Uint8Array::from(bytes));
    Some(save.call1(&host_page, &argument).map_err(|error| host::save_failed(name, &reason(&error))))
}

/// The host's answer to `save` (a promise or a plain value): `true` or `false` as it is, `None` for
/// anything else; the reason when it was rejected.
pub async fn saved(call: JsValue) -> Result<Option<bool>, String> {
    JsFuture::from(js_sys::Promise::resolve(&call)).await.map(|value| value.as_bool()).map_err(|error| reason(&error))
}

/// Gives the host page's `onReady` its command handle, once the app has started, and returns what
/// to say. Never under `?embed`.
pub fn ready(embedded: bool, queue: &Queue, ctx: &egui::Context) -> Vec<(String, bool)> {
    let Some((host_page, on_ready)) = member("onReady") else {
        return Vec::new();
    };
    if !host::command_handle_allowed(embedded) {
        return vec![(host::embed_refusal(), false)];
    }
    let api = js_sys::Object::new();
    let method = |name: &'static str, make: fn(&str, Option<&str>) -> Option<HostCommand>| {
        let (queue, ctx) = (queue.clone(), ctx.clone());
        let closure = Closure::<dyn FnMut(JsValue, JsValue) -> Result<(), JsValue>>::new(move |url: JsValue, name_arg: JsValue| {
            let command = url
                .as_string()
                .and_then(|url| make(&url, name_arg.as_string().as_deref()))
                .ok_or_else(|| js_sys::Error::new(&format!("{name} needs a url (text, at most {} bytes)", host::MAX_URL_BYTES)))?;
            queue
                .borrow_mut()
                .push(command.resolved(resolve))
                .map_err(|_| js_sys::Error::new(&format!("RustGIS already holds {} host commands; try again shortly", host::MAX_QUEUE)))?;
            ctx.request_repaint();
            Ok(())
        });
        set(&api, name, closure.as_ref());
        // The page may keep the handle as long as it likes: these live as long as the page does.
        closure.forget();
    };
    method("addUrl", |url, name| HostCommand::add_url(url, name));
    method("openProjectUrl", |url, _| HostCommand::open_project(url));
    match on_ready.call1(&host_page, &api) {
        Ok(_) => Vec::new(),
        Err(error) => vec![(host::ready_failed(&reason(&error)), true)],
    }
}
