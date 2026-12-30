//! Activity bridge. A global JNI reference survives worker attachment; no borrowed Activity crosses threads.
use jni::{
    errors::Error as JniError,
    objects::{JObject, JString},
    refs::Global,
    signature::RuntimeMethodSignature,
    strings::JNIString,
    JValue, JavaVM,
};
use std::{path::PathBuf, sync::{Arc, OnceLock, RwLock}};

pub struct Bridge { vm: JavaVM, activity: RwLock<Arc<Global<JObject<'static>>>> }
static BRIDGE: OnceLock<Bridge> = OnceLock::new();

/// # Safety
/// Both pointers must identify the current live JavaVM and Activity; the Activity reference must remain valid during this call.
pub unsafe fn initialize(vm: *mut jni::sys::JavaVM, activity: jni::sys::jobject) -> Result<(), String> {
    if vm.is_null() { return Err("null JavaVM".into()); }
    if activity.is_null() { return Err("null Activity".into()); }
    let vm = JavaVM::from_raw(vm);
    let global = vm
        .attach_current_thread(|env| -> jni::errors::Result<_> {
            // Borrow without taking ownership: callers may pass an unowned global ref
            // (AndroidApp::activity_as_ptr) or a borrowed native-method JObject alias.
            let borrowed = env.as_cast_raw::<JObject>(&activity)?;
            env.new_global_ref(&*borrowed)
        })
        .map_err(|e| e.to_string())?;
    let global = Arc::new(global);
    if let Some(bridge) = BRIDGE.get() {
        *bridge.activity.write().unwrap_or_else(|e| e.into_inner()) = global;
        Ok(())
    } else {
        BRIDGE.set(Bridge { vm, activity: RwLock::new(global) }).map_err(|_| "bridge initialization raced".to_string())
    }
}

/// Every invocation has its own local frame, including on long-lived attached worker threads.
pub fn strings(name: &str, args: &[&str]) -> Result<String, String> {
    let bridge = BRIDGE.get().ok_or("Activity not ready")?;
    let activity = bridge.activity.read().unwrap_or_else(|e| e.into_inner()).clone();
    let method = JNIString::new(name);
    let sig = RuntimeMethodSignature::from_str(format!("({})Ljava/lang/String;", "Ljava/lang/String;".repeat(args.len())))
        .map_err(|e| e.to_string())?;
    let result = bridge.vm.attach_current_thread(|env| -> jni::errors::Result<Result<String, String>> {
        let outcome = env.with_local_frame(32, |env| -> jni::errors::Result<String> {
            let objects = args.iter().map(|s| env.new_string(s).map(JObject::from)).collect::<Result<Vec<_>, _>>()?;
            let values: Vec<_> = objects.iter().map(JValue::Object).collect();
            let object = env.call_method(&**activity, &method, sig.method_signature(), &values)?.l()?;
            let jstr = env.cast_local::<JString>(object)?;
            jstr.try_to_string(env)
        });
        // Clear any pending Java exception here before attachment teardown tries to inspect/format it
        // (which could itself throw in getMessage and leak an exception back to Java).
        if env.exception_check() {
            env.exception_clear();
            return Ok(Err(format!("Android {name} failed")));
        }
        match outcome {
            Ok(value) => Ok(Ok(value)),
            Err(JniError::JavaException | JniError::CaughtJavaException { .. }) => Ok(Err(format!("Android {name} failed"))),
            Err(e) => Ok(Err(e.to_string())),
        }
    });
    match result {
        Ok(inner) => inner,
        Err(JniError::JavaException | JniError::CaughtJavaException { .. }) => Err(format!("Android {name} failed")),
        Err(e) => Err(e.to_string()),
    }
}
/// A launch method of the Activity (`PocketBase.launchPath`, `launchApp`, `cancelLaunch` …) for the start `attempt`, whose
/// number it takes first. "" is Java's yes, a text its reason or answer. A call that failed is an error, never a yes: the
/// shelf would wait for a game nobody starts.
pub fn launch_call(name: &str, attempt: u64, args: &[&str]) -> Result<String, String> {
    let attempt = attempt.to_string();
    let all: Vec<&str> = std::iter::once(attempt.as_str()).chain(args.iter().copied()).collect();
    strings(name, &all)
}
/// `CLOCK_MONOTONIC` in milliseconds: the clock of the diagnostics' timelines and of logcat's own monotonic stamps.
pub fn monotonic_ms() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `t` is a valid out-pointer for the call.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as f64 * 1000.0 + t.tv_nsec as f64 / 1e6
}
/// The game stream's numbers for the player's audio log line (`android_audio::game_line`).
pub fn audio_line() -> String { super::audio_backend::game_line() }
/// A fact of the device, "" when it can't be had. Only for facts that may be missing: a failed call looks like an empty
/// answer here, so what Java has to do or refuse goes through [`strings`] or [`launch_call`].
pub fn string(name: &str) -> String { strings(name, &[]).unwrap_or_default() }
pub fn data_dir() -> PathBuf { PathBuf::from(string("dataPath")) }
pub fn is_speaker() -> bool { string("speakerState") == "true" }
pub fn sink_volume() -> Option<(u32, bool)> {
    let state = string("volumeState");
    let (volume, muted) = state.split_once(',')?;
    Some((volume.parse().ok()?, muted == "true"))
}

/// Wikipedia goes through the same Android HTTPS transport and bounded worker request as covers.
pub fn wiki_json(url: &str) -> Result<Vec<u8>, String> {
    let result = strings("httpGet", &[url, "", "1048576"])?;
    result.strip_prefix("OK\n").map(|s|s.as_bytes().to_vec()).ok_or_else(||"offline".into())
}

/// A core describes its controls on Android; the standard RetroPad labels are the fallback.
pub fn console_buttons(_system:&str)->&'static [(u8,&'static str)] {&[]}

/// The screenshot action belongs to the host input model; shared box painting stays platform-neutral.
pub fn screenshot_hint() -> &'static str { "No pictures yet. Take one from the game's pause menu." }
