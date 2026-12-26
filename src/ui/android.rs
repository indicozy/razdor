//! Android: the calls of the phone's activity that Razdor makes through the JNI of miniquad's
//! activity (miniquad exposes the activity and the JNI environment, not these calls): the app's
//! folder, the file pickers (game archives, maps, saves), the document export, the links, the
//! immersive mode, the density, the safe insets and the locale. The not-found screen's look for
//! the install is platform-neutral (`ui::mobile`). Only what Razdor needs. Every call that the
//! Java side may refuse clears its pending exception, so a refused call never ends the process;
//! the local references it makes are freed as they go (a long session polls this every few seconds).
//!
//! Storage: Razdor asks for no storage permission. The saves of an older release come in through
//! the system's folder picker (`razdorPickOldSaves`, see `ui::saves_move`).

use razdor::local;
use std::cell::Cell;
use std::ffi::{CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use macroquad::miniquad::native::android::{attach_jni_env, ndk_sys as sys, ACTIVITY};
use razdor::jni::{activity_class, cleared, class, method, string, Local};

/// `Build.VERSION.SDK_INT` (0 when it cannot be read).
unsafe fn sdk_int(env: *mut sys::JNIEnv) -> i32 {
    let cls = class(env, "android/os/Build$VERSION");
    if cls.obj.is_null() {
        cleared(env);
        return 0;
    }
    let name = CString::new("SDK_INT").unwrap();
    let sig = CString::new("I").unwrap();
    let field = ((**env).GetStaticFieldID.unwrap())(env, cls.obj, name.as_ptr(), sig.as_ptr());
    if field.is_null() || cleared(env) {
        return 0;
    }
    ((**env).GetStaticIntField.unwrap())(env, cls.obj, field)
}

/// Opens `url` in the browser (or the app that handles it): an `ACTION_VIEW` intent over
/// `Uri.parse(url)`, started from the activity. A link no app takes is logged, not raised.
pub fn open_url(url: &str) {
    // SAFETY: the activity exists once the window is open (the menu runs after it); every
    // reference made below is a local one, freed by `Local` when it goes out of scope.
    unsafe {
        let env = attach_jni_env();
        if !view_url(env, url) {
            razdor::diag!("could not open {url}");
        }
    }
}

/// The intent of [`open_url`]: `new Intent("android.intent.action.VIEW", Uri.parse(url))`, then
/// `startActivity`. False when a call failed (the Java exception is cleared).
unsafe fn view_url(env: *mut sys::JNIEnv, url: &str) -> bool {
    let uri_cls = class(env, "android/net/Uri");
    let parse = method(env, uri_cls.obj, "parse", "(Ljava/lang/String;)Landroid/net/Uri;", true);
    if parse.is_null() || cleared(env) {
        return false;
    }
    let text = string(env, url);
    let uri = Local::new(env, ((**env).CallStaticObjectMethod.unwrap())(env, uri_cls.obj, parse, text.obj));
    if uri.obj.is_null() || cleared(env) {
        return false;
    }
    let intent_cls = class(env, "android/content/Intent");
    let action = string(env, "android.intent.action.VIEW");
    let ctor = method(env, intent_cls.obj, "<init>", "(Ljava/lang/String;Landroid/net/Uri;)V", false);
    if ctor.is_null() || cleared(env) {
        return false;
    }
    let intent = Local::new(env, ((**env).NewObject.unwrap())(env, intent_cls.obj, ctor, action.obj, uri.obj));
    if intent.obj.is_null() || cleared(env) {
        return false;
    }
    let start = method(env, activity_class(env).obj, "startActivity", "(Landroid/content/Intent;)V", false);
    ((**env).CallVoidMethod.unwrap())(env, ACTIVITY, start, intent.obj);
    !cleared(env)
}

/// Opens the system's document creator (`razdorCreateDocument`, ACTION_CREATE_DOCUMENT) for a new file
/// `name` of type `mime`, and names `source` as the file to copy into the one the player picks
/// (`razdorSetExportSource`). False when a call fails; the answer comes through [`export_outcome`].
pub fn start_document_export(name: &str, mime: &str, source: &str) -> bool {
    // SAFETY: as in `text_call`: every reference made here is local and freed by `Local`.
    unsafe {
        let env = attach_jni_env();
        let activity = activity_class(env);
        // A failed lookup leaves an exception pending: it is cleared before the id is tested.
        let set = method(env, activity.obj, "razdorSetExportSource", "(Ljava/lang/String;)V", false);
        if cleared(env) || set.is_null() {
            return false;
        }
        let path = string(env, source);
        ((**env).CallVoidMethod.unwrap())(env, ACTIVITY, set, path.obj);
        if cleared(env) {
            return false;
        }
        let create = method(env, activity.obj, "razdorCreateDocument", "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;", false);
        if cleared(env) || create.is_null() {
            return false;
        }
        let (name, mime) = (string(env, name), string(env, mime));
        let reply = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, ACTIVITY, create, name.obj, mime.obj));
        if cleared(env) {
            return false;
        }
        razdor::jni::to_text(env, reply.obj).is_some_and(|text| text.is_empty())
    }
}

/// The export's answer (`razdorExportOutcome`): "" while the picker is open or the copy runs, "ok",
/// "cancel", or "error: <why>".
pub fn export_outcome() -> String {
    // SAFETY: as in `text_call`.
    unsafe { text_call("razdorExportOutcome") }.unwrap_or_default()
}

/// The app's private cache folder: `Context.getCacheDir()` (the picture cache lives there, out
/// of the shared storage the Files app indexes). `None` when the call fails. Called from any
/// thread (the JNI attaches it); `platform::cache_dir` keeps the answer.
pub fn private_cache_dir() -> Option<std::path::PathBuf> {
    // SAFETY: as in `text_call`; every reference made below is local and freed by `Local`.
    unsafe {
        let env = attach_jni_env();
        let get_dir = method(env, activity_class(env).obj, "getCacheDir", "()Ljava/io/File;", false);
        if get_dir.is_null() || cleared(env) {
            return None;
        }
        let dir = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, ACTIVITY, get_dir));
        if dir.obj.is_null() || cleared(env) {
            return None;
        }
        let file_cls = class(env, "java/io/File");
        let get_path = method(env, file_cls.obj, "getAbsolutePath", "()Ljava/lang/String;", false);
        if get_path.is_null() || cleared(env) {
            return None;
        }
        let text = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, dir.obj, get_path));
        if text.obj.is_null() || cleared(env) {
            return None;
        }
        let chars = ((**env).GetStringUTFChars.unwrap())(env, text.obj, std::ptr::null_mut());
        if chars.is_null() {
            return None;
        }
        let path = CStr::from_ptr(chars).to_string_lossy().into_owned();
        ((**env).ReleaseStringUTFChars.unwrap())(env, text.obj, chars);
        Some(std::path::PathBuf::from(path))
    }
}

/// The app's own folder: `getExternalFilesDir(null)`, or `getFilesDir()` without an external volume
/// (`razdorFilesDir`, MainActivityInject.java). `None` when the call fails; `platform` keeps the answer.
pub fn files_dir() -> Option<std::path::PathBuf> {
    // SAFETY: as in `text_call`.
    unsafe { text_call("razdorFilesDir") }.filter(|path| !path.is_empty()).map(std::path::PathBuf::from)
}

/// A call of the activity that takes no argument and returns text (`razdor::jni::to_text`), or
/// `None` when the call is missing or refused.
///
/// # Safety
/// Called from the game's thread; every reference made here is local and freed by `Local`.
unsafe fn text_call(name: &str) -> Option<String> {
    let env = attach_jni_env();
    let mid = method(env, activity_class(env).obj, name, "()Ljava/lang/String;", false);
    if mid.is_null() || cleared(env) {
        return None;
    }
    let reply = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, ACTIVITY, mid));
    if cleared(env) {
        return None;
    }
    razdor::jni::to_text(env, reply.obj)
}

/// Opens the system's document picker for a map (`razdorPickFile`, the Java side). False when the
/// call fails; the answer comes through [`pick_outcome`].
pub fn start_pick() -> bool {
    start_picker_call("razdorPickFile")
}

/// Opens the system's document picker for a game archive (`razdorPickArchive`): the answer is a
/// descriptor, read in place (see [`pick_outcome`]). False when the call fails.
pub fn start_archive_pick() -> bool {
    start_picker_call("razdorPickArchive")
}

fn start_picker_call(name: &str) -> bool {
    // SAFETY: as in `text_call`.
    unsafe { text_call(name) }.is_some_and(|reply| reply.is_empty())
}

/// The picker's answer (`razdorPickOutcome`): "" while it is open, "cancel", "error: <why>", or
/// "ok\n<display name>\n<path of a copy in the app's cache>" for a map (the caller deletes the copy),
/// or "fd\n<display name>\n<descriptor>" for an archive (the caller takes ownership of it).
pub fn pick_outcome() -> String {
    // SAFETY: as in `text_call`.
    unsafe { text_call("razdorPickOutcome") }.unwrap_or_default()
}

/// The phone's device line for the performance log (`razdorDeviceInfo`, `android/MainActivityInject.java`):
/// the model, the SoC, Android's version and the memory. None when the call fails.
pub fn device_info() -> Option<String> {
    // SAFETY: as in `text_call`; called from the game's thread, as the other calls here.
    unsafe { text_call("razdorDeviceInfo") }
}

/// The display's line for the performance log (`razdorDisplayInfo`): the current mode, the top mode, the
/// refresh rates, the window's preference and the frame cap. None when the call fails.
pub fn display_info() -> Option<String> {
    // SAFETY: as in `device_info`.
    unsafe { text_call("razdorDisplayInfo") }
}

/// The activity's heap and memory for the performance log's `mem:` line (`razdorMemInfo`): the Java heap, the
/// native heap, the available memory and the low-memory flag. None when the call fails.
pub fn mem_info() -> Option<String> {
    // SAFETY: as in `device_info`.
    unsafe { text_call("razdorMemInfo") }
}

/// The phone's heat for the performance log (`razdorThermalInfo`): the thermal status and headroom, the
/// battery's temperature and the power save mode. None when the call fails.
pub fn thermal_info() -> Option<String> {
    // SAFETY: as in `device_info`.
    unsafe { text_call("razdorThermalInfo") }
}

/// Opens the system's folder picker at the shared «Razdor» folder of an older release
/// (`razdorPickOldSaves`, see `ui::saves_move`). False when the call is missing or refused; the
/// answer comes through [`old_saves_outcome`].
pub fn start_old_saves_pick() -> bool {
    // SAFETY: as in `text_call`.
    unsafe { text_call("razdorPickOldSaves") }.is_some()
}

/// The folder picker's poll (`razdorOldSavesOutcome`): "" while it is open or the copy runs, else
/// "cancel", "wrong" (no saves in the folder), "copied" (the copy is in the cache) or "error: <code>".
pub fn old_saves_outcome() -> String {
    // SAFETY: as in `text_call`.
    unsafe { text_call("razdorOldSavesOutcome") }.unwrap_or_default()
}

/// The copy's progress (`razdorOldSavesProgress`): "" until a folder is picked, then "copied/total"
/// (total -1 while the folder is counted). See `ui::saves_move`.
pub fn old_saves_progress() -> String {
    // SAFETY: as in `text_call`.
    unsafe { text_call("razdorOldSavesProgress") }.unwrap_or_default()
}

local! {
    /// The orientation last asked of the system (an `ORIENTATION_*`), none before the first call.
    static ORIENTATION: Cell<Option<i32>> = const { Cell::new(None) };
}

local! {
    /// The refused orientation requests so far (see [`orientation_failed`]).
    static ORIENTATION_FAILS: Cell<u32> = const { Cell::new(0) };
}

local! {
    /// The input subscriber that watches the activity's resume (see [`resumed_since_last`]).
    static RESUME_SUB: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Watches the window's restore: miniquad reports the activity's Resume as `window_restored_event`.
struct ResumeWatch(bool);

impl macroquad::miniquad::EventHandler for ResumeWatch {
    fn update(&mut self) {}
    fn draw(&mut self) {}
    fn window_restored_event(&mut self) {
        self.0 = true;
    }
}

/// Whether the activity resumed since the last call (its own input subscriber, read each frame:
/// the pointer's watch does not read it on a phone, where the gestures draw no pointer).
fn resumed_since_last() -> bool {
    use macroquad::input::utils::{register_input_subscriber, repeat_all_miniquad_input};
    let sub = RESUME_SUB.with(|r| r.get()).unwrap_or_else(register_input_subscriber);
    let mut watch = ResumeWatch(false);
    repeat_all_miniquad_input(&mut watch, sub);
    RESUME_SUB.with(|r| r.set(Some(sub)));
    watch.0
}

/// Forgets the orientation last asked, so the next [`follow_orientation`] asks it again: the
/// system may have put the screen back in its own orientation while the app was away.
pub fn orientation_stale() {
    ORIENTATION.with(|o| o.set(None));
}

/// Puts the setting's orientation on the activity when it has changed: at start, each time
/// the settings' row changes it (`setRequestedOrientation`; the system turns the screen then), and
/// again after the activity resumed (the cache is reset then, so a minimised app comes back in the setting's
/// orientation, not the system's). Called from the UI's frame, which runs on the activity's own thread as the other calls here.
pub fn follow_orientation(setting: Option<super::audio::Orientation>) {
    if resumed_since_last() {
        orientation_stale();
        razdor::diag!("orientation: the cache is reset by a resume");
        // The display may have changed while the app was away: the performance log writes it again.
        super::perf_log::on_resume();
    }
    let want = super::audio::requested_orientation(setting);
    if !super::audio::must_request(ORIENTATION.with(|o| o.get()), want) {
        return;
    }
    // SAFETY: as in `text_call`; the activity exists once the frames run.
    let done = unsafe {
        let env = attach_jni_env();
        let set = method(env, activity_class(env).obj, "setRequestedOrientation", "(I)V", false);
        // A failed lookup leaves a pending exception (NoSuchMethodError): it is cleared here, so no later
        // JNI call runs with it pending.
        let lookup_threw = cleared(env);
        if set.is_null() || lookup_threw {
            orientation_failed(want, "setRequestedOrientation not found");
            false
        } else {
            ((**env).CallVoidMethod.unwrap())(env, ACTIVITY, set, want);
            if cleared(env) {
                orientation_failed(want, "setRequestedOrientation threw");
                false
            } else {
                true
            }
        }
    };
    // Cached only once the call went through: a failed one is tried again on the next frame.
    if done {
        ORIENTATION.with(|o| o.set(Some(want)));
        razdor::diag!("orientation: requested {want} (setting {setting:?})");
    }
}

/// Logs a refused orientation request. Each frame retries it, so the log names the first failure and then
/// every power of two of them.
fn orientation_failed(want: i32, why: &str) {
    let n = ORIENTATION_FAILS.with(|f| {
        let n = f.get() + 1;
        f.set(n);
        n
    });
    if n.is_power_of_two() {
        razdor::diag!("orientation: {want} not requested ({why}), failure {n}");
    }
}

/// Hides the system bars (`on`: full screen) or shows them (`razdorSetImmersive`, which the
/// activity applies on its UI thread and again when the window regains the focus). Called from
/// the display's frame, like the orientation.
pub fn set_immersive(on: bool) {
    // SAFETY: as in `follow_orientation`; the activity exists once the frames run.
    unsafe {
        let env = attach_jni_env();
        let set = method(env, activity_class(env).obj, "razdorSetImmersive", "(Z)V", false);
        if set.is_null() || cleared(env) {
            razdor::diag!("razdorSetImmersive is missing");
            return;
        }
        // A jboolean is passed as an int through the variadic call (Rust does not take bool there).
        ((**env).CallVoidMethod.unwrap())(env, ACTIVITY, set, on as i32);
        cleared(env);
    }
}

/// Moves the app to the background at once, as the game quits (`main::exit_now`, first of all:
/// the saves are written off the screen). The activity's `razdorHideForExit` does it on its UI
/// thread (`moveTaskToBack`).
pub fn hide_for_exit() {
    // SAFETY: as in `set_immersive`; the activity exists while the game quits.
    unsafe {
        let env = attach_jni_env();
        let hide = method(env, activity_class(env).obj, "razdorHideForExit", "()V", false);
        if hide.is_null() || cleared(env) {
            razdor::diag!("razdorHideForExit is missing");
            return;
        }
        ((**env).CallVoidMethod.unwrap())(env, ACTIVITY, hide);
        cleared(env);
    }
}

/// The margin the rounded corners and the bars keep at least, in dp: the corners of a phone's
/// screen are not reported by every system, so the interface keeps this much from each edge.
const CORNER_DP: f32 = 24.0;

/// The system's language as a BCP 47 tag, `java.util.Locale.getDefault().toLanguageTag()` (e.g.
/// "ru-RU"); None when the call fails or gives nothing. Read through the JNI and not through
/// sys-locale's system properties: an app may not read `persist.sys.locale` (SELinux), and some
/// global ROMs set `ro.product.locale` to en-US whatever the player's language is.
pub fn read_locale() -> Option<String> {
    // SAFETY: as in `density`; every reference made here is local and freed by `Local`.
    unsafe { locale_tag(attach_jni_env()) }
}

/// See [`read_locale`]. Every failed call clears its Java exception and frees its references.
///
/// # Safety
/// `env` is the JNI environment of the current thread.
unsafe fn locale_tag(env: *mut sys::JNIEnv) -> Option<String> {
    let locale_cls = class(env, "java/util/Locale");
    if locale_cls.obj.is_null() || cleared(env) {
        return None;
    }
    let get_default = method(env, locale_cls.obj, "getDefault", "()Ljava/util/Locale;", true);
    if get_default.is_null() || cleared(env) {
        return None;
    }
    let locale = Local::new(env, ((**env).CallStaticObjectMethod.unwrap())(env, locale_cls.obj, get_default));
    if locale.obj.is_null() || cleared(env) {
        return None;
    }
    let tag_m = method(env, locale_cls.obj, "toLanguageTag", "()Ljava/lang/String;", false);
    if tag_m.is_null() || cleared(env) {
        return None;
    }
    let tag = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, locale.obj, tag_m));
    if cleared(env) {
        return None;
    }
    razdor::jni::to_text(env, tag.obj).filter(|t| !t.trim().is_empty())
}

/// `Resources.getDisplayMetrics().density` (2.0 when it cannot be read).
unsafe fn density(env: *mut sys::JNIEnv) -> f32 {
    let get = method(env, activity_class(env).obj, "getResources", "()Landroid/content/res/Resources;", false);
    if get.is_null() || cleared(env) {
        return 2.0;
    }
    let res = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, ACTIVITY, get));
    if res.obj.is_null() || cleared(env) {
        return 2.0;
    }
    let res_cls = Local::new(env, ((**env).GetObjectClass.unwrap())(env, res.obj));
    let metrics_m = method(env, res_cls.obj, "getDisplayMetrics", "()Landroid/util/DisplayMetrics;", false);
    if metrics_m.is_null() || cleared(env) {
        return 2.0;
    }
    let metrics = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, res.obj, metrics_m));
    if metrics.obj.is_null() || cleared(env) {
        return 2.0;
    }
    let metrics_cls = Local::new(env, ((**env).GetObjectClass.unwrap())(env, metrics.obj));
    let name = CString::new("density").unwrap();
    let sig = CString::new("F").unwrap();
    let field = ((**env).GetFieldID.unwrap())(env, metrics_cls.obj, name.as_ptr(), sig.as_ptr());
    if field.is_null() || cleared(env) {
        return 2.0;
    }
    let value = ((**env).GetFloatField.unwrap())(env, metrics.obj, field);
    if cleared(env) || value <= 0.0 { 2.0 } else { value }
}

/// The system bars and the display cutout of the activity's window, in screen pixels (left,
/// top, right, bottom): `getRootWindowInsets()` on the decor view, then `getInsets` with the
/// system bars and the cutout on API 30 and later, the system window insets before that. None
/// while the window has no insets yet (before its first layout).
/// The activity window's root insets (`WindowInsets` of the decor view); None before the first layout.
unsafe fn root_window_insets(env: *mut sys::JNIEnv) -> Option<Local> {
    let get_window = method(env, activity_class(env).obj, "getWindow", "()Landroid/view/Window;", false);
    if get_window.is_null() || cleared(env) {
        return None;
    }
    let window = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, ACTIVITY, get_window));
    if window.obj.is_null() || cleared(env) {
        return None;
    }
    let window_cls = Local::new(env, ((**env).GetObjectClass.unwrap())(env, window.obj));
    let get_decor = method(env, window_cls.obj, "getDecorView", "()Landroid/view/View;", false);
    if get_decor.is_null() || cleared(env) {
        return None;
    }
    let decor = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, window.obj, get_decor));
    if decor.obj.is_null() || cleared(env) {
        return None;
    }
    let decor_cls = Local::new(env, ((**env).GetObjectClass.unwrap())(env, decor.obj));
    let root = method(env, decor_cls.obj, "getRootWindowInsets", "()Landroid/view/WindowInsets;", false);
    if root.is_null() || cleared(env) {
        return None;
    }
    let insets = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, decor.obj, root));
    if insets.obj.is_null() || cleared(env) {
        return None;
    }
    Some(insets)
}

/// `WindowInsets.getInsets(type)` as a rect (left, top, right, bottom) in physical px; API 30+.
unsafe fn insets_of_type(env: *mut sys::JNIEnv, insets: &Local, type_mask: i32) -> Option<[i32; 4]> {
    let insets_cls = Local::new(env, ((**env).GetObjectClass.unwrap())(env, insets.obj));
    let get_insets = method(env, insets_cls.obj, "getInsets", "(I)Landroid/graphics/Insets;", false);
    if get_insets.is_null() || cleared(env) {
        return None;
    }
    let rect = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, insets.obj, get_insets, type_mask));
    if rect.obj.is_null() || cleared(env) {
        return None;
    }
    let rect_cls = Local::new(env, ((**env).GetObjectClass.unwrap())(env, rect.obj));
    let field = |name: &str| -> i32 {
        let name = CString::new(name).unwrap();
        let sig = CString::new("I").unwrap();
        let id = ((**env).GetFieldID.unwrap())(env, rect_cls.obj, name.as_ptr(), sig.as_ptr());
        if id.is_null() || cleared(env) {
            return 0;
        }
        ((**env).GetIntField.unwrap())(env, rect.obj, id)
    };
    Some([field("left"), field("top"), field("right"), field("bottom")])
}

/// The method id of the activity's `razdorKeyboardInset`, 0 until it is looked up. A method id stays
/// valid while its class is loaded, also for a recreated activity (the same class), so it is looked
/// up once.
static KEYBOARD_INSET_METHOD: AtomicUsize = AtomicUsize::new(0);

/// Set when the lookup has failed and was logged, so the failure is logged once.
static KEYBOARD_INSET_MISSING: AtomicBool = AtomicBool::new(false);

/// The on-screen keyboard's height in physical px, from the bottom edge: the IME inset, read by
/// `razdorKeyboardInset` (0 while it is hidden, and below API 30 where the keyboard is not measured,
/// so the windows do not move). None before the window's first layout, or when the lookup or the
/// call fails.
pub fn read_keyboard_inset() -> Option<f32> {
    // SAFETY: as in `read_safe_insets`; the activity exists once the window is open.
    unsafe {
        let env = attach_jni_env();
        let mut id = KEYBOARD_INSET_METHOD.load(Ordering::Relaxed) as sys::jmethodID;
        if id.is_null() {
            id = keyboard_inset_method(env)?;
            KEYBOARD_INSET_METHOD.store(id as usize, Ordering::Relaxed);
        }
        let px = ((**env).CallIntMethod.unwrap())(env, ACTIVITY, id);
        if cleared(env) || px < 0 {
            return None;
        }
        Some(px as f32)
    }
}

/// The id of `razdorKeyboardInset` on the activity's class; None when it is missing (logged once).
unsafe fn keyboard_inset_method(env: *mut sys::JNIEnv) -> Option<sys::jmethodID> {
    let id = method(env, activity_class(env).obj, "razdorKeyboardInset", "()I", false);
    let missing = id.is_null();
    if cleared(env) || missing {
        if !KEYBOARD_INSET_MISSING.swap(true, Ordering::Relaxed) {
            razdor::diag::log("keyboard inset: razdorKeyboardInset is not found; the windows do not move for the keyboard");
        }
        return None;
    }
    Some(id)
}

unsafe fn system_insets(env: *mut sys::JNIEnv) -> Option<[i32; 4]> {
    let insets = root_window_insets(env)?;
    if sdk_int(env) >= 30 {
        let type_cls = class(env, "android/view/WindowInsets$Type");
        let bars_m = method(env, type_cls.obj, "systemBars", "()I", true);
        let cutout_m = method(env, type_cls.obj, "displayCutout", "()I", true);
        if bars_m.is_null() || cutout_m.is_null() || cleared(env) {
            return None;
        }
        let bars = ((**env).CallStaticIntMethod.unwrap())(env, type_cls.obj, bars_m);
        let cutout = ((**env).CallStaticIntMethod.unwrap())(env, type_cls.obj, cutout_m);
        insets_of_type(env, &insets, bars | cutout)
    } else {
        let insets_cls = Local::new(env, ((**env).GetObjectClass.unwrap())(env, insets.obj));
        let int_of = |name: &str| -> i32 {
            let m = method(env, insets_cls.obj, name, "()I", false);
            if m.is_null() || cleared(env) {
                return 0;
            }
            let v = ((**env).CallIntMethod.unwrap())(env, insets.obj, m);
            if cleared(env) { 0 } else { v }
        };
        Some([
            int_of("getSystemWindowInsetLeft"),
            int_of("getSystemWindowInsetTop"),
            int_of("getSystemWindowInsetRight"),
            int_of("getSystemWindowInsetBottom"),
        ])
    }
}

/// The phone's safe area from the activity's `razdorSafeArea` (physical px: left, top, right,
/// bottom, then the bottom-left, bottom-right, top-left and top-right corners' radii, -1 where the
/// system does not report them; see `display::safe_area_from_system`). None while the window has
/// no insets yet.
pub fn read_safe_area() -> Option<[f32; 8]> {
    // SAFETY: as in `read_safe_insets`; every reference made below is local and freed by `Local`.
    unsafe {
        let env = attach_jni_env();
        let get = method(env, activity_class(env).obj, "razdorSafeArea", "()Ljava/lang/String;", false);
        if get.is_null() || cleared(env) {
            return None;
        }
        let text = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, ACTIVITY, get));
        if text.obj.is_null() || cleared(env) {
            return None;
        }
        let chars = ((**env).GetStringUTFChars.unwrap())(env, text.obj, std::ptr::null_mut());
        if chars.is_null() {
            return None;
        }
        let read = CStr::from_ptr(chars).to_string_lossy().into_owned();
        ((**env).ReleaseStringUTFChars.unwrap())(env, text.obj, chars);
        let values: Vec<f32> = read.split(',').filter_map(|p| p.trim().parse().ok()).collect();
        <[f32; 8]>::try_from(values).ok()
    }
}

/// The system's density (screen px per dp, Razdor's phone layout reads it once: `display`).
pub fn read_density() -> f32 {
    // SAFETY: the activity exists once the window is open (the UI runs after it).
    unsafe { density(attach_jni_env()) }
}

/// The phone's safe margins in screen pixels (left, top, right, bottom): the system's insets,
/// never less than [`CORNER_DP`] from each edge. None when the window has no insets yet.
pub fn read_safe_insets() -> Option<(f32, f32, f32, f32)> {
    // SAFETY: the activity exists once the window is open (the UI runs after it).
    unsafe {
        let env = attach_jni_env();
        let [l, t, r, b] = system_insets(env)?;
        let corner = (CORNER_DP * density(env)).round();
        Some(razdor::platform::safe_margins((l as f32, t as f32, r as f32, b as f32), corner))
    }
}

/// `MainActivity.razdorOnPause` (the native method of `android/MainActivityInject.java`, called
/// from `onPause`). The app is going to the background, where the frame loop is parked (no surface;
/// the miniquad fork blocks there): the newest state of the session is written now, not on a frame.
/// Declared in the Java inject; the name is the JNI name of the class in `Cargo.toml`'s package.
#[no_mangle]
pub extern "C" fn Java_io_github_indicozy_razdor_MainActivity_razdorOnPause(_env: *mut sys::JNIEnv, _class: sys::jclass) {
    // Razdor's guard (not the original's): the write runs on its own thread and the UI thread waits
    // at most 2 s, so a slow save on a budget phone cannot make Android report an ANR at onPause
    // (1.7.0, 2026-12-06: "Waited 5000ms for FocusEvent"). A write still running after that
    // finishes on its thread.
    // The app is left: the cloud's saves go up too (queued; `cloud_store`).
    super::cloud_store::push_when_left();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        super::session::flush_now();
        let _ = done_tx.send(());
    });
    let _ = done_rx.recv_timeout(std::time::Duration::from_secs(2));
}

/// `MainActivity.razdorLifecycle` (the native method of `android/MainActivityInject.java`, called
/// from `onPause`, `onResume` and the surface callback). Notes the event for the crash report's
/// lifecycle line (`telemetry::native::note_lifecycle`). The codes are `Life::from_code`'s: an
/// unknown code is ignored. Never panics and never blocks.
#[no_mangle]
pub extern "C" fn Java_io_github_indicozy_razdor_MainActivity_razdorLifecycle(_env: *mut sys::JNIEnv, _class: sys::jclass, kind: sys::jint) {
    use razdor::telemetry::native::{note_lifecycle, Life};
    let Some(life) = Life::from_code(kind) else {
        return;
    };
    note_lifecycle(life);
    match life {
        Life::Pause => razdor::diag!("lifecycle: pause"),
        Life::Resume => razdor::diag!("lifecycle: resume"),
        Life::SurfaceCreated => razdor::diag!("lifecycle: surface created"),
        Life::SurfaceChanged => razdor::diag!("lifecycle: surface changed"),
        Life::SurfaceDestroyed => razdor::diag!("lifecycle: surface destroyed"),
    }
}

/// Keeps the screen awake (`FLAG_KEEP_SCREEN_ON` on the activity's window, set and cleared on its UI thread by
/// `razdorKeepAwake`): the performance test holds it for its run, so the screen does not dim mid-measure.
pub fn keep_awake(on: bool) {
    // SAFETY: as in `set_immersive`; the activity exists once the frames run.
    unsafe {
        let env = attach_jni_env();
        let keep = method(env, activity_class(env).obj, "razdorKeepAwake", "(Z)V", false);
        if keep.is_null() || cleared(env) {
            razdor::diag!("razdorKeepAwake is missing");
            return;
        }
        // A jboolean is passed as an int through the variadic call (Rust does not take bool there).
        ((**env).CallVoidMethod.unwrap())(env, ACTIVITY, keep, on as i32);
        cleared(env);
    }
}
