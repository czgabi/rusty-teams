use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const DIAGNOSTICS_FILE: &str = "diagnostics.log";
pub const DIAGNOSTICS_SETTING_KEY: &str = "diagnostics_enabled";
pub const ENV_DEBUG_LOG: &str = "RUSTY_TEAMS_DEBUG_LOG";
pub const DEBUG_LOG_FLAG: &str = "--debug-log";
/// Milliseconds from which `record_if_slow` logs a span; 30 when unset, at least 1.
pub use teams_core::ENV_SLOW_MS;
use teams_core::slow_threshold;

const MAX_BYTES: u64 = 1024 * 1024;
const RING_SLOTS: u32 = 2;
const MERGE_CAP_BYTES: u64 = 1024 * 1024;

static PATH: OnceLock<PathBuf> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);

const OWN_CRATE_PREFIXES: [&str; 11] = [
    "app", "app_base", "state", "calling", "chatsvc", "session", "webview", "mcp", "agents",
    "teams", "browser",
];

const WEBRTC_KEPT_MARKERS: [&str; 9] = [
    "MFH264",
    // Encoder switches and reconfigurations: a hardware encoder that falls back
    // to software, simulcast layers that are re-created, or a stream reconfigured.
    "video_encoder_software_fallback_wrapper",
    "simulcast_encoder_adapter",
    "video_stream_encoder",
    "AdmProxy",
    "audio_device",
    "core_audio",
    "WebRtcVoiceEngine",
    "webrtc_voice_engine",
];
const WEBRTC_SKIPPED: [&str; 3] = ["audio_device_buffer", "requesting data", "will write"];
const ENDPOINT_DUMP_LINES: std::ops::Range<u32> = 4040..4170;

pub fn install(path: PathBuf) {
    let _ = PATH.set(path);
    if log::set_logger(&DiagnosticsLog).is_ok() {
        log::set_max_level(log::LevelFilter::Debug);
    }
    crate::support::install_panic_diagnostics_hook();
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn enable_from_override() -> bool {
    let on = std::env::args().any(|arg| arg == DEBUG_LOG_FLAG)
        || std::env::var(ENV_DEBUG_LOG)
            .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
            .unwrap_or(false);
    if on {
        set_enabled(true);
    }
    on
}

pub fn load_enabled_from_store(stored: Option<&str>) -> bool {
    let on = stored == Some("1");
    set_enabled(on || is_enabled());
    is_enabled()
}

pub fn directory() -> Option<PathBuf> {
    PATH.get().and_then(|path| path.parent()).map(PathBuf::from)
}

pub fn path() -> Option<PathBuf> {
    PATH.get().cloned()
}

pub fn record_if_slow(label: &str, elapsed: Duration) {
    record_if_slow_with(elapsed, || label.to_owned());
}

/// Like `record_if_slow`, but the label (with its counts) is only formatted when it is logged.
pub fn record_if_slow_with(elapsed: Duration, label: impl FnOnce() -> String) {
    if elapsed >= slow_threshold() {
        record(format!(
            "slow ui handler: {} took {} ms",
            label(),
            elapsed.as_millis()
        ));
    }
}

/// Logs the time until it is dropped, like `record_if_slow`. Covers early returns.
pub struct SlowSpan {
    label: &'static str,
    started: Instant,
}

pub fn slow_span(label: &'static str) -> SlowSpan {
    SlowSpan {
        label,
        started: Instant::now(),
    }
}

impl Drop for SlowSpan {
    fn drop(&mut self) {
        record_if_slow(self.label, self.started.elapsed());
    }
}

// Performance milestones. Lines start with `perf:`, carry only counts and durations, and are
// written only while diagnostics are on. With them off each hook is one atomic load.

static PROCESS_START: OnceLock<Instant> = OnceLock::new();
static FIRST_PAINT: AtomicBool = AtomicBool::new(false);
static SWITCH: Mutex<Option<Switch>> = Mutex::new(None);
static SWITCH_BUILT: AtomicBool = AtomicBool::new(false);
static KEY_PENDING: AtomicBool = AtomicBool::new(false);
static KEYS: Mutex<KeySamples> = Mutex::new(KeySamples {
    pressed_at: None,
    micros: [0; KEY_SAMPLES],
    count: 0,
});

const KEY_SAMPLES: usize = 50;
/// A key whose paint comes later than this was typed into a window without the probe.
const KEY_STALE: Duration = Duration::from_secs(1);
/// A switch whose rows are not built by then (a fetch that failed, a view without rows)
/// is dropped, so a later rebuild is not reported as a very slow switch.
const SWITCH_STALE: Duration = Duration::from_secs(15);

struct Switch {
    started: Instant,
    unread: bool,
    cold: bool,
    built: Option<(Instant, usize)>,
}

struct KeySamples {
    pressed_at: Option<Instant>,
    micros: [u32; KEY_SAMPLES],
    count: usize,
}

/// The clock all `perf:` lines count from. Call first thing in `main`.
pub fn mark_process_start() {
    let _ = PROCESS_START.set(Instant::now());
}

fn since_start_ms() -> f64 {
    PROCESS_START
        .get()
        .map_or(0., |start| start.elapsed().as_secs_f64() * 1000.)
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.
}

/// `perf: <what> +<ms since process start> ms`.
pub fn milestone(what: std::fmt::Arguments<'_>) {
    if !is_enabled() {
        return;
    }
    record(format!("perf: {what} +{:.0} ms", since_start_ms()));
}

/// `milestone` for the first time `flag` is passed. The flag is set even while
/// diagnostics are off, so turning them on later does not log a late "first".
pub fn milestone_once(flag: &AtomicBool, what: std::fmt::Arguments<'_>) {
    if flag.load(Ordering::Relaxed) || flag.swap(true, Ordering::Relaxed) {
        return;
    }
    milestone(what);
}

/// Lines from crates without this module (the WebView2 host): `perf: ` lines get the time.
pub fn record_host_line(line: &str) {
    match line.strip_prefix("perf: ") {
        Some(what) => milestone(format_args!("{what}")),
        None => record(line),
    }
}

/// A chat or channel was picked; the switch ends with the first paint of its rows.
pub fn switch_started(unread: bool) {
    if !is_enabled() {
        return;
    }
    SWITCH_BUILT.store(false, Ordering::Relaxed);
    *SWITCH.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(Switch {
        started: Instant::now(),
        unread,
        cold: false,
        built: None,
    });
}

/// The open conversation's rows were built. Placeholder rows mean no cache: a cold switch.
pub fn switch_built(rows: usize, placeholders: bool) {
    if !is_enabled() {
        return;
    }
    let mut pending = SWITCH.lock().unwrap_or_else(|poison| poison.into_inner());
    if pending
        .as_ref()
        .is_some_and(|switch| switch.started.elapsed() > SWITCH_STALE)
    {
        pending.take();
    }
    let Some(switch) = pending.as_mut().filter(|switch| switch.built.is_none()) else {
        return;
    };
    if placeholders {
        switch.cold = true;
        return;
    }
    switch.built = Some((Instant::now(), rows));
    SWITCH_BUILT.store(true, Ordering::Relaxed);
}

/// The main window's composer text changed; the next main window paint closes the
/// sample. Other windows' composers must not call this: their keys would be paired
/// with an unrelated main window paint.
pub fn key_input() {
    if !is_enabled() || KEY_PENDING.load(Ordering::Relaxed) {
        return;
    }
    KEYS.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .pressed_at = Some(Instant::now());
    KEY_PENDING.store(true, Ordering::Relaxed);
}

/// Called at the end of each main window paint.
pub fn frame_painted() {
    if !FIRST_PAINT.load(Ordering::Relaxed) {
        milestone_once(&FIRST_PAINT, format_args!("first frame painted"));
    }
    if !is_enabled() {
        return;
    }
    if SWITCH_BUILT.load(Ordering::Relaxed) && SWITCH_BUILT.swap(false, Ordering::Relaxed) {
        let taken = SWITCH
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        if let Some(Switch {
            started,
            unread,
            cold,
            built: Some((built_at, rows)),
        }) = taken
        {
            record(format!(
                "perf: chat switch {} unread={unread} rows={rows} built {:.1} ms painted {:.1} ms",
                if cold { "cold" } else { "warm" },
                ms(built_at - started),
                ms(started.elapsed()),
            ));
        }
    }
    if KEY_PENDING.load(Ordering::Relaxed) && KEY_PENDING.swap(false, Ordering::Relaxed) {
        let mut keys = KEYS.lock().unwrap_or_else(|poison| poison.into_inner());
        let elapsed = keys
            .pressed_at
            .take()
            .map(|pressed_at| pressed_at.elapsed());
        if let Some(elapsed) = elapsed.filter(|elapsed| *elapsed < KEY_STALE) {
            let index = keys.count;
            keys.micros[index] = elapsed.as_micros() as u32;
            keys.count += 1;
            if keys.count == KEY_SAMPLES {
                keys.count = 0;
                let mut sorted = keys.micros;
                drop(keys);
                sorted.sort_unstable();
                let at = |percent: usize| sorted[(KEY_SAMPLES - 1) * percent / 100] as f64 / 1000.;
                record(format!(
                    "perf: keystroke to paint keys={KEY_SAMPLES} p50 {:.1} ms p95 {:.1} ms max {:.1} ms",
                    at(50),
                    at(95),
                    at(100),
                ));
            }
        }
    }
}

pub fn record(message: impl AsRef<str>) {
    let message = message.as_ref();
    eprintln!("{message}");
    let Some(path) = PATH.get() else {
        return;
    };
    if let Err(error) = append_rotated(
        path,
        MAX_BYTES,
        RING_SLOTS,
        &format!("{} {message}\n", line_prefix()),
    ) {
        eprintln!("diagnostics write failed: {error}");
    }
}

/// Chronological merge of rotated slots then current (capped), for support packages.
pub fn read_merged(max_bytes: u64) -> String {
    let Some(path) = PATH.get() else {
        return String::new();
    };
    read_ring_merged(path, RING_SLOTS, max_bytes.min(MERGE_CAP_BYTES).max(1))
}

pub fn clear_logs() -> std::io::Result<()> {
    let Some(root) = directory() else {
        return Ok(());
    };
    for name in [
        DIAGNOSTICS_FILE,
        &format!("{DIAGNOSTICS_FILE}.1"),
        &format!("{DIAGNOSTICS_FILE}.2"),
        crate::crash_log::CRASH_LOG_FILE,
        &format!("{}.1", crate::crash_log::CRASH_LOG_FILE),
    ] {
        let path = root.join(name);
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
    }
    let dumps = root.join(crate::support::CALL_DUMPS_DIR);
    if dumps.is_dir() {
        for entry in fs::read_dir(&dumps)?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let _ = fs::remove_dir_all(path);
            } else {
                let _ = fs::remove_file(path);
            }
        }
    }
    Ok(())
}

pub(crate) fn append_rotated(
    path: &Path,
    max_bytes: u64,
    ring_slots: u32,
    line: &str,
) -> std::io::Result<()> {
    if path
        .metadata()
        .map(|meta| meta.len() >= max_bytes)
        .unwrap_or(false)
    {
        rotate_ring(path, ring_slots)?;
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())
}

fn rotate_ring(path: &Path, ring_slots: u32) -> std::io::Result<()> {
    for slot in (1..ring_slots).rev() {
        let from = ring_path(path, slot);
        let to = ring_path(path, slot + 1);
        if from.exists() {
            let _ = fs::remove_file(&to);
            fs::rename(&from, &to)?;
        }
    }
    let first = ring_path(path, 1);
    let _ = fs::remove_file(&first);
    if path.exists() {
        fs::rename(path, &first)?;
    }
    Ok(())
}

fn ring_path(path: &Path, slot: u32) -> PathBuf {
    path.with_file_name(format!(
        "{}.{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(DIAGNOSTICS_FILE),
        slot
    ))
}

pub(crate) fn read_ring_merged(path: &Path, slots: u32, max_bytes: u64) -> String {
    let mut parts = Vec::new();
    for slot in (1..=slots).rev() {
        let sibling = ring_path(path, slot);
        if let Ok(text) = fs::read_to_string(&sibling) {
            parts.push(text);
        }
    }
    if let Ok(text) = fs::read_to_string(path) {
        parts.push(text);
    }
    let merged = parts.join("");
    if merged.len() as u64 <= max_bytes {
        return merged;
    }
    let mut start = merged.len() - max_bytes as usize;
    while !merged.is_char_boundary(start) {
        start += 1;
    }
    merged[start..].to_owned()
}

fn line_prefix() -> String {
    format!(
        "{} {}",
        chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ"),
        crate::version::build_version()
    )
}

struct DiagnosticsLog;

impl log::Log for DiagnosticsLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        let target = metadata.target();
        if target == "libwebrtc" {
            return true;
        }
        if !is_enabled() {
            return false;
        }
        if is_own_crate(target) {
            return metadata.level() <= log::Level::Info;
        }
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, entry: &log::Record<'_>) {
        if !self.enabled(entry.metadata()) {
            return;
        }
        let target = entry.metadata().target();
        let text = entry.args().to_string();
        if target == "libwebrtc" {
            if keeps_webrtc_line(entry.metadata().level(), &text) {
                record(format!("webrtc: {text}"));
            }
            return;
        }
        let level = entry.metadata().level().as_str().to_ascii_lowercase();
        let short = target.split("::").next().unwrap_or(target);
        record(format!("{level} {short}: {text}"));
    }

    fn flush(&self) {}
}

fn is_own_crate(target: &str) -> bool {
    let root = target.split("::").next().unwrap_or(target);
    OWN_CRATE_PREFIXES
        .iter()
        .any(|prefix| root == *prefix || root.starts_with(&format!("{prefix}_")))
}

fn keeps_webrtc_line(level: log::Level, text: &str) -> bool {
    if level <= log::Level::Warn
        && (text.contains("peer_connection")
            || text.contains("PeerConnection")
            || text.contains("ICE")
            || text.contains("ice_"))
    {
        return true;
    }
    WEBRTC_KEPT_MARKERS
        .iter()
        .any(|marker| text.contains(marker))
        && !WEBRTC_SKIPPED.iter().any(|skipped| text.contains(skipped))
        && !is_endpoint_dump(text)
        && !is_adm_enumeration_dump(text)
}

/// Device-name lines from each `list_devices` poll. Linux prints the function
/// name; MSVC prefixes it with `virtual webrtc::AudioDeviceModuleImpl::`.
/// Numeric `output:` / `input:` lines are return values (`Recording`, `Playing`)
/// and stay. `Initialized:` is the per-poll flag, not that return value.
fn is_adm_enumeration_dump(text: &str) -> bool {
    let Some(message) = text
        .split_once("audio_device_impl.cc:")
        .and_then(|(_, rest)| rest.split_once("): ").map(|(_, message)| message))
    else {
        return false;
    };
    let head = adm_function_name(message);
    const CALLS: [&str; 4] = [
        "PlayoutDeviceName",
        "RecordingDeviceName",
        "PlayoutDevices",
        "RecordingDevices",
    ];
    const DUMPS: [&str; 4] = ["output: name", "output: guid", "input: name", "input: guid"];
    CALLS.iter().any(|prefix| head.starts_with(prefix))
        || DUMPS.iter().any(|prefix| head.starts_with(prefix))
        || head.starts_with("Initialized")
}

/// Drops an optional MSVC `__FUNCTION__` prefix so Linux and Windows share one check.
fn adm_function_name(message: &str) -> &str {
    let rest = message.strip_prefix("virtual ").unwrap_or(message);
    rest.strip_prefix("webrtc::AudioDeviceModuleImpl::")
        .unwrap_or(rest)
}

fn is_endpoint_dump(text: &str) -> bool {
    text.split_once("audio_device_core_win.cc:")
        .and_then(|(_, rest)| rest.split_once(')'))
        .and_then(|(line, _)| line.parse::<u32>().ok())
        .is_some_and(|line| ENDPOINT_DUMP_LINES.contains(&line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn encoder_switch_lines_are_kept() {
        assert!(keeps_webrtc_line(
            log::Level::Warn,
            "(video_encoder_software_fallback_wrapper.cc:300): Encoder falling back to software encoding."
        ));
        assert!(keeps_webrtc_line(
            log::Level::Info,
            "(video_stream_encoder.cc:1000): ReconfigureEncoder:"
        ));
    }

    #[test]
    fn hardware_encoder_lines_are_kept() {
        assert!(keeps_webrtc_line(
            log::Level::Info,
            "(mf_h264_encoder_impl.cc:250): MFH264: initialized 868x488 @30fps"
        ));
    }

    #[test]
    fn audio_lines_are_kept_and_endpoint_dumps_and_noise_are_skipped() {
        assert!(keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:123): Init"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:655): PlayoutDeviceName(0, ...)"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:632): PlayoutDevices"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:640): RecordingDevices"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:648): RecordingDeviceName(1, ...)"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:664): output: name = Headset Game"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:667): output: guid = "
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:680): input: name = Headset Chat"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:683): input: guid = "
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:620): Initialized: 1"
        ));
        assert!(keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:700): output: 1"
        ));
        assert!(keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:710): input: 0"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:655): virtual webrtc::AudioDeviceModuleImpl::PlayoutDeviceName(0, ...)"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:632): virtual webrtc::AudioDeviceModuleImpl::PlayoutDevices"
        ));
        assert!(keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_impl.cc:635): output: 4"
        ));
        assert!(keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_pulse_linux.cc:1161): disconnected recording"
        ));
        assert!(keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_pulse_linux.cc:1366): failed"
        ));
        assert!(keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_pulse_linux.cc:1735): PulseAudio terminated"
        ));
        assert!(keeps_webrtc_line(
            log::Level::Debug,
            "(webrtc_voice_engine.cc:10): WebRtcVoiceEngine::Init"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_core_win.cc:4090): endpoint 3"
        ));
        assert!(keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_core_win.cc:412): AvRevertMmThreadCharacteristics() is OK"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_buffer.cc:450): [REC : 10000msec, 48kHz] callbacks: 1000"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_pulse_linux.cc:2236): requesting data"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(audio_device_pulse_linux.cc:2256): will write"
        ));
        assert!(!keeps_webrtc_line(
            log::Level::Debug,
            "(peer_connection.cc:55): something"
        ));
        assert!(keeps_webrtc_line(
            log::Level::Warn,
            "(peer_connection.cc:55): ICE failed"
        ));
    }

    #[test]
    fn enabled_gate_defaults_and_toggles() {
        set_enabled(false);
        assert!(!is_enabled());
        set_enabled(true);
        assert!(is_enabled());
        set_enabled(false);
        assert!(!is_enabled());
    }

    #[test]
    fn ring_rotation_preserves_previous_content() {
        let root = tempdir().unwrap();
        let path = root.path().join(DIAGNOSTICS_FILE);
        fs::write(&path, "a".repeat(MAX_BYTES as usize)).unwrap();
        append_rotated(&path, MAX_BYTES, RING_SLOTS, "fresh-line\n").unwrap();
        assert!(ring_path(&path, 1).exists());
        let current = fs::read_to_string(&path).unwrap();
        assert!(current.contains("fresh-line"));
        assert!(!current.contains(&"a".repeat(32)));
        let previous = fs::read_to_string(ring_path(&path, 1)).unwrap();
        assert!(previous.starts_with('a'));
    }

    #[test]
    fn a_milestone_passed_while_off_is_not_logged_later() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        milestone_once(&FLAG, format_args!("test milestone"));
        assert!(FLAG.load(Ordering::Relaxed));
    }

    #[test]
    fn own_crate_prefixes_match() {
        assert!(is_own_crate("app::linux_browser"));
        assert!(is_own_crate("state::notice"));
        assert!(is_own_crate("browser::broker_sso"));
        assert!(is_own_crate("app_base::diagnostics"));
        assert!(!is_own_crate("hyper::client"));
    }
}
