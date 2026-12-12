//! Android's exit reasons: the system's own record of why the app's process ended (a crash, a
//! native crash, an ANR, low memory in the foreground, and so on). `check` reads the newest one
//! through `ActivityManager.getHistoricalProcessExitReasons` and, when it is a reported kind,
//! writes it as a pending crash report (`crash::Pending`), which `crash::collect` sends on the
//! next start. The decision is `crash::exit_action`; this file makes the JNI calls only.
//! See `docs/specs/native-crash-reports-2026-11-28.md` (Part B).

use std::path::Path;

use macroquad::miniquad::native::android::{attach_jni_env, ndk_sys as sys, ACTIVITY};

use super::crash::{self, ExitAction, ExitInfo, Pending};
use crate::jni::{activity_class, cleared, class, method, string, to_text, Local};

/// The newest exit's timestamp kept from the earlier runs (decimal, Unix milliseconds).
const SEEN: &str = "android-exit-seen";

/// The first API level with `getHistoricalProcessExitReasons` (Android 11).
const MIN_SDK: i32 = 30;

/// The newest exit that `getHistoricalProcessExitReasons` returns, with its values read.
struct Newest {
    timestamp: i64,
    reason: i32,
    importance: i32,
    description: Option<String>,
    pss: i64,
    rss: i64,
}

/// Looks at the newest Android exit and, when it is a reported kind that is not yet seen, writes
/// the pending crash report into `dir` (the telemetry folder). Does nothing before Android 11 and
/// when Android gives no record. Called by `telemetry::set_context` before `crash::collect`.
pub fn check(dir: &Path) {
    // SAFETY: every reference made below is local and freed by its `Local` when it goes out of
    // scope; a Java exception from a call is cleared by `cleared` before the next call.
    let sdk = unsafe { sdk_int(attach_jni_env()) };
    if sdk < MIN_SDK {
        return;
    }
    let Some(newest) = (unsafe { newest(attach_jni_env()) }) else { return };
    let stored = std::fs::read_to_string(dir.join(SEEN)).ok().and_then(|t| t.trim().parse::<u64>().ok());
    let timestamp = newest.timestamp.max(0) as u64;
    let exit = ExitInfo {
        timestamp,
        reason: newest.reason,
        importance: newest.importance,
        description: newest.description.as_deref(),
        pss: newest.pss,
        rss: newest.rss,
        sdk,
    };
    let pending = dir.join(crash::PENDING);
    match crash::exit_action(stored, &exit, pending.exists()) {
        ExitAction::Unchanged => {}
        ExitAction::Record | ExitAction::Seen => {
            let _ = std::fs::write(dir.join(SEEN), timestamp.to_string());
        }
        ExitAction::Report(panic_text) => {
            let _ = std::fs::write(dir.join(SEEN), timestamp.to_string());
            let report = Pending { at: timestamp / 1000, screen: "unknown".into(), panic_text, settings: Default::default() };
            if let Ok(json) = serde_json::to_vec(&report) {
                let _ = std::fs::write(&pending, json);
            }
        }
    }
}

/// `Build.VERSION.SDK_INT` (0 when it cannot be read). The window's own copy is in `ui::android`,
/// which the library does not see.
///
/// # Safety
/// `env` is the JNI environment of the current thread.
unsafe fn sdk_int(env: *mut sys::JNIEnv) -> i32 {
    let cls = class(env, "android/os/Build$VERSION");
    if cls.obj.is_null() {
        cleared(env);
        return 0;
    }
    let name = std::ffi::CString::new("SDK_INT").unwrap();
    let sig = std::ffi::CString::new("I").unwrap();
    let field = ((**env).GetStaticFieldID.unwrap())(env, cls.obj, name.as_ptr(), sig.as_ptr());
    if field.is_null() || cleared(env) {
        return 0;
    }
    ((**env).GetStaticIntField.unwrap())(env, cls.obj, field)
}

/// The newest exit: `activity.getSystemService("activity")`, then the historical exit reasons
/// (all processes of the app, the newest one only), then its values. None when there is none or
/// a call failed.
///
/// # Safety
/// `env` is the JNI environment of the current thread, and the activity exists (the window is open).
unsafe fn newest(env: *mut sys::JNIEnv) -> Option<Newest> {
    let act = activity_class(env);
    let get_service = method(env, act.obj, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", false);
    if get_service.is_null() || cleared(env) {
        return None;
    }
    let service = string(env, "activity");
    let manager = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, ACTIVITY, get_service, service.obj));
    if manager.obj.is_null() || cleared(env) {
        return None;
    }

    let manager_cls = Local::new(env, ((**env).GetObjectClass.unwrap())(env, manager.obj));
    let history = method(
        env,
        manager_cls.obj,
        "getHistoricalProcessExitReasons",
        "(Ljava/lang/String;II)Ljava/util/List;",
        false,
    );
    if history.is_null() || cleared(env) {
        return None;
    }
    let no_package: sys::jobject = std::ptr::null_mut();
    let list = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, manager.obj, history, no_package, 0i32, 1i32));
    if list.obj.is_null() || cleared(env) {
        return None;
    }

    let list_cls = Local::new(env, ((**env).GetObjectClass.unwrap())(env, list.obj));
    let size = method(env, list_cls.obj, "size", "()I", false);
    if size.is_null() || cleared(env) {
        return None;
    }
    let count = ((**env).CallIntMethod.unwrap())(env, list.obj, size);
    if cleared(env) || count < 1 {
        return None;
    }
    let get = method(env, list_cls.obj, "get", "(I)Ljava/lang/Object;", false);
    if get.is_null() || cleared(env) {
        return None;
    }
    let info = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, list.obj, get, 0i32));
    if info.obj.is_null() || cleared(env) {
        return None;
    }

    let info_cls = Local::new(env, ((**env).GetObjectClass.unwrap())(env, info.obj));
    let timestamp = long_value(env, info.obj, info_cls.obj, "getTimestamp")?;
    let reason = int_value(env, info.obj, info_cls.obj, "getReason")?;
    let importance = int_value(env, info.obj, info_cls.obj, "getImportance")?;
    let pss = long_value(env, info.obj, info_cls.obj, "getPss")?;
    let rss = long_value(env, info.obj, info_cls.obj, "getRss")?;
    let description = description(env, info.obj, info_cls.obj)?;
    Some(Newest { timestamp, reason, importance, description, pss, rss })
}

/// Calls the no-argument method `name` of `obj` (of class `cls`) that returns an `int`.
///
/// # Safety
/// `env` is the current thread's JNI environment; `obj` and `cls` are local references of it.
unsafe fn int_value(env: *mut sys::JNIEnv, obj: sys::jobject, cls: sys::jclass, name: &str) -> Option<i32> {
    let mid = method(env, cls, name, "()I", false);
    if mid.is_null() || cleared(env) {
        return None;
    }
    let v = ((**env).CallIntMethod.unwrap())(env, obj, mid);
    (!cleared(env)).then_some(v)
}

/// As `int_value`, for a method returning a `long`.
///
/// # Safety
/// As `int_value`.
unsafe fn long_value(env: *mut sys::JNIEnv, obj: sys::jobject, cls: sys::jclass, name: &str) -> Option<i64> {
    let mid = method(env, cls, name, "()J", false);
    if mid.is_null() || cleared(env) {
        return None;
    }
    let v = ((**env).CallLongMethod.unwrap())(env, obj, mid);
    (!cleared(env)).then_some(v)
}

/// `getDescription()`: the text, or None when Android gave none. A failed call is None too, and
/// the caller then gives up the report; a null description is a normal case.
///
/// # Safety
/// As `int_value`.
unsafe fn description(env: *mut sys::JNIEnv, obj: sys::jobject, cls: sys::jclass) -> Option<Option<String>> {
    let mid = method(env, cls, "getDescription", "()Ljava/lang/String;", false);
    if mid.is_null() || cleared(env) {
        return None;
    }
    let text = Local::new(env, ((**env).CallObjectMethod.unwrap())(env, obj, mid));
    if cleared(env) {
        return None;
    }
    Some(to_text(env, text.obj))
}
