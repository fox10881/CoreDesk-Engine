//! Now-playing feed + transport commands over GSMTC
//! (`GlobalSystemMediaTransportControlsSessionManager`).
//!
//! A dedicated MTA worker polls the current session every [`POLL_MS`],
//! diffs a snapshot signature, and relays each changed JSON payload to the
//! control window via `WM_APP_MEDIA_PROBE` (token → [`take`]) — the UI
//! thread then forwards it into the visualizer widget's WebView, where the
//! music design renders it. [`command`] fires the page's transport buttons
//! off-thread; [`FORCE`] makes that same command re-publish immediately so
//! the play/pause flip reflects within ~100 ms instead of a poll beat.

use crate::commands::WM_APP_MEDIA_PROBE;
use crate::media_bindings::{
    DataReader, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionMediaProperties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use coredesk_platform::{HWND, window};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// Poll cadence — a diff loop covers track/playback changes with near-zero
/// cost; no WinRT dispatcher lives on the worker to deliver session events.
const POLL_MS: u64 = 1200;
/// Album-art cap — bigger blobs (some players hand back multi-MB PNGs) are
/// skipped so the page's message channel stays light.
const ART_CAP: u64 = 700_000;
/// A transport command bumps this so the worker republishes on its next
/// tick even when the diff signature hasn't moved yet.
static FORCE: AtomicBool = AtomicBool::new(false);

/// Parked payloads heading to the control window — same token relay as
/// `backdrop_probe::publish`/`take` (the command queue is `!Send`).
static PENDING: Mutex<(u64, VecDeque<(u64, String)>)> = Mutex::new((0, VecDeque::new()));

/// Last published payload — `vizReady` on a fresh (or swapped-in) design
/// replays it so the page isn't blind until the next signature diff.
static LATEST: Mutex<Option<String>> = Mutex::new(None);

fn publish(json: String) -> isize {
    *LATEST.lock().unwrap_or_else(|p| p.into_inner()) = Some(json.clone());
    let mut g = PENDING.lock().unwrap_or_else(|p| p.into_inner());
    g.0 += 1;
    let t = g.0;
    g.1.push_back((t, json));
    // Bounds the park — a buried control window otherwise queues forever.
    while g.1.len() > 16 {
        g.1.pop_front();
    }
    t as isize
}

/// The most recent payload, for a freshly loaded design.
pub fn latest() -> Option<String> {
    LATEST
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// Control-window side of the relay — `lparam` is the parked token; `None`
/// when another handler already claimed it (forged/late messages just miss).
pub fn take(token: isize) -> Option<String> {
    let mut g = PENDING.lock().unwrap_or_else(|p| p.into_inner());
    let i = g.1.iter().position(|(t, _)| *t == token as u64)?;
    g.1.remove(i).map(|(_, j)| j)
}

/// `IAsyncOperation` exposes no blocking wait — poll `Status` until it
/// leaves `Started`, then `GetResults`. Bounded so a wedged provider can't
/// pin the worker forever (~5 s worst case).
fn block<T: windows_core::RuntimeType>(
    op: &windows_future::IAsyncOperation<T>,
) -> windows_core::Result<T> {
    for _ in 0..600 {
        match op.Status()? {
            windows_future::AsyncStatus::Started => {
                std::thread::sleep(std::time::Duration::from_millis(8))
            }
            _ => break,
        }
    }
    op.GetResults()
}

fn manager() -> windows_core::Result<GlobalSystemMediaTransportControlsSessionManager> {
    block(&GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?)
}

fn hstr(v: &windows_core::Result<windows_core::HSTRING>) -> String {
    v.as_ref().map(|h| h.to_string_lossy()).unwrap_or_default()
}

/// Reads the session's thumbnail into a `data:` URI — `None` when the track
/// carries no art or the blob exceeds [`ART_CAP`].
fn read_art(props: &GlobalSystemMediaTransportControlsSessionMediaProperties) -> Option<String> {
    let stream = block(&props.Thumbnail().ok()?.OpenReadAsync().ok()?).ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > ART_CAP {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    block(&reader.LoadAsync(size as u32).ok()?).ok()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf).ok()?;
    let mime = hstr(&stream.ContentType());
    let mime = if mime.starts_with("image/") {
        mime
    } else {
        "image/jpeg".to_string()
    };
    Some(format!("data:{mime};base64,{}", coredesk_core::base64::encode(&buf)))
}

/// One polling pass — `Some(json)` only when something moved since the
/// caller's signature (track switch, play/pause flip, controls change, or
/// the first fetch of a track's art).
fn poll(last_sig: &mut String, art_key: &mut String, art_uri: &mut String) -> Option<String> {
    let Some(session) = manager().ok()?.GetCurrentSession().ok() else {
        if last_sig.is_empty() {
            return None;
        }
        *last_sig = String::new();
        art_uri.clear();
        *art_key = String::new();
        return Some("{\"t\":\"mediaInfo\",\"state\":\"none\"}".into());
    };
    let props = session.TryGetMediaPropertiesAsync().ok().and_then(|o| block(&o).ok());
    let info = session.GetPlaybackInfo().ok()?;
    let (status, controls) = (info.PlaybackStatus().ok()?, info.Controls().ok()?);
    let (title, artist, album) = props
        .as_ref()
        .map(|p| (hstr(&p.Title()), hstr(&p.Artist()), hstr(&p.AlbumTitle())))
        .unwrap_or_default();
    let state = match status {
        GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing => "playing",
        GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused => "paused",
        GlobalSystemMediaTransportControlsSessionPlaybackStatus::Stopped => "stopped",
        _ => "none",
    };
    let (cp, cpp, cn) = (
        controls.IsPreviousEnabled().unwrap_or(false),
        controls.IsPlayPauseToggleEnabled().unwrap_or(false),
        controls.IsNextEnabled().unwrap_or(false),
    );
    let key = format!("{title}|{artist}|{album}");
    if key != *art_key {
        art_uri.clear();
        art_key.clone_from(&key);
    }
    let mut sig = format!("{key}|{state}|{cp}|{cpp}|{cn}");
    // Refetch art once per track — a late-arriving thumbnail still lands.
    if art_uri.is_empty()
        && let Some(p) = props.as_ref()
        && let Some(art) = read_art(p)
    {
        *art_uri = art;
    }
    sig.push_str(&format!("|art:{}", !art_uri.is_empty()));
    if sig == *last_sig {
        return None;
    }
    *last_sig = sig;
    let mut v = serde_json::json!({
        "t": "mediaInfo",
        "state": state,
        "title": title,
        "artist": artist,
        "album": album,
        "canPrev": cp,
        "canPlayPause": cpp,
        "canNext": cn,
    });
    if !art_uri.is_empty() {
        v["art"] = art_uri.clone().into();
    }
    Some(v.to_string())
}

/// Spawned once when a visualizer host first exists — loops for the app
/// lifetime; posts `WM_APP_MEDIA_PROBE` with a parked token per change.
/// `FORCE` short-circuits the wait after a transport command. `control` is
/// the control window's HWND as `isize` — the raw pointer isn't `Send`.
pub fn start(control: isize) {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("coredesk-media".into())
            .spawn(move || {
                let control = HWND(control as _);
                let _com = coredesk_platform::com::MtaGuard::init();
                let (mut sig, mut art_key, mut art_uri) =
                    (String::new(), String::new(), String::new());
                loop {
                    if FORCE.swap(false, Ordering::Relaxed) {
                        sig.clear();
                    }
                    if let Some(json) = poll(&mut sig, &mut art_key, &mut art_uri) {
                        let token = publish(json);
                        window::post_message(control, WM_APP_MEDIA_PROBE, 0, token);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(POLL_MS));
                }
            });
    });
}

/// Transport button from the widget page — runs the GSMTC call on a throwaway
/// thread (the `block` poll can't sit on the UI thread), then bumps `FORCE`
/// so the polling worker republishes the flipped state immediately.
pub fn command(cmd: &str) {
    let cmd = cmd.to_string();
    let _ = std::thread::Builder::new()
        .name("coredesk-media-cmd".into())
        .spawn(move || {
            let _com = coredesk_platform::com::MtaGuard::init();
            let Ok(session) = manager().and_then(|m| m.GetCurrentSession()) else {
                return;
            };
            let r = match cmd.as_str() {
                "prev" => session
                    .TrySkipPreviousAsync()
                    .and_then(|o| block(&o)),
                "next" => session
                    .TrySkipNextAsync()
                    .and_then(|o| block(&o)),
                "play" => session.TryPlayAsync().and_then(|o| block(&o)),
                "pause" => session.TryPauseAsync().and_then(|o| block(&o)),
                _ => session
                    .TryTogglePlayPauseAsync()
                    .and_then(|o| block(&o)),
            };
            if let Err(e) = r {
                tracing::debug!(?cmd, ?e, "media transport command failed");
            }
            FORCE.store(true, Ordering::Relaxed);
        });
}
