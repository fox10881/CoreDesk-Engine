//! Widget preview capture: renders a clock or visualizer design offscreen in
//! a real WebView2 and saves the PNG beside the design file, so a custom
//! widget that arrives without a baked photo — a `.cde` import above all —
//! still shows up in the settings gallery with a real image instead of the
//! error text.
//!
//! The pipeline mirrors the offline `scripts/capture-clock-thumbnails.py`
//! bake exactly: a fixed clock (2026-06-18 10:08), an English locale
//! payload, neutral theme messages replayed into the page's own listeners,
//! intro animations fast-forwarded to their end state. One hidden host is
//! reused for a whole sweep; the script that does all of this is registered
//! once with `AddScriptToExecuteOnDocumentCreated`, so every navigation of
//! the sweep gets it ahead of the page's own scripts.
//!
//! Visualizer designs bake as short *animated* APNG loops: a still of an
//! audio widget is a flat idle line, which is exactly the wrong impression.
//! The sweep feeds the page a synthetic musical `vizSpectrum` stream — the
//! exact contract the live engine posts — captures a handful of frames
//! across one beat, and splices them with [`coredesk_core::png_anim`]. An
//! APNG is a valid PNG, so every existing consumer (gallery `<img>`, export
//! bundling, size/signature validation) accepts it unchanged.
//!
//! Everything runs on the UI thread inside the regular message loop — no
//! nested pumps after the controller's creation: the shim posts
//! `widgetCaptureReady` when the page settled, `CapturePreview` completes
//! through a posted handler, and a 100 ms timer drives the small state
//! machine. A widget that never settles is captured on the timeout floor;
//! one that breaks the capture entirely is skipped, never blocking the rest.

use crate::settings_host::WebEnvironment;
use crate::webview_comp::CompWebview;
use crate::widget_doc;
use coredesk_platform::window::{
    ClassOptions, MessageHandler, Window, WindowBuilder, WindowClass, style,
};
use coredesk_platform::{HWND, msg};
use std::cell::Cell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const CAPTURE_CLASS: &str = "CoreDeskEngine.WidgetCapture";
/// Raw-pixel capture bounds — the bake script's viewport for clocks, rasterization
/// scale forced to 1.0 so the PNG is exactly this whatever the monitor's DPI.
const CLOCK_W: i32 = 640;
const CLOCK_H: i32 = 360;
/// Visualizers live wide and short (the live host opens at 560x200 dip), so
/// the bake viewport keeps that letterbox or the bars look wrong.
const VIZ_W: i32 = 480;
const VIZ_H: i32 = 180;
/// Far outside any real monitor layout — even a left-of-primary stack of
/// ultrawides does not reach x = -32000, so the visible host window never
/// shows a pixel to the user.
const OFFSCREEN_X: i32 = -32000;
const OFFSCREEN_Y: i32 = -32000;

/// The shim cannot be trusted to arrive before a broken page hangs — the
/// first capture happens on whichever comes first: the ready post or this.
const READY_WAIT: Duration = Duration::from_millis(2500);
/// A ready post in the first moments after navigation almost always belongs
/// to the page being replaced — ignore readies this young.
const READY_MIN_AGE: Duration = Duration::from_millis(400);
/// The encode completion realistically lands in tens of milliseconds; past
/// this the capture is declared lost and the sweep moves on.
const ENCODE_WAIT: Duration = Duration::from_millis(4000);
/// Hard ceiling per widget, navigation to teardown.
const JOB_CAP: Duration = Duration::from_secs(12);
/// Animated bake: frames per loop and the spacing between captures. Six
/// frames at 130 ms covers most of a 120 BPM beat cycle; with the small
/// visualizer viewport the APNG stays a fraction of the gallery's 2 MB
/// validation ceiling even for noise-heavy particle designs.
const ANIM_FRAMES: usize = 6;
const ANIM_INTERVAL: Duration = Duration::from_millis(130);
/// The APNG frame delay written into the loop (1/10 s ≈ the capture cadence).
const ANIM_DELAY_NUM: u16 = 1;
const ANIM_DELAY_DEN: u16 = 10;

/// Which widget family a capture job belongs to — the bake parameters and
/// the filesystem category both key off it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureKind {
    Clock,
    Visualizer,
}

impl CaptureKind {
    fn dir(self) -> &'static str {
        match self {
            Self::Clock => coredesk_core::styles_fs::CLOCK_WIDGET_DIR,
            Self::Visualizer => coredesk_core::styles_fs::VISUALIZER_WIDGET_DIR,
        }
    }

    fn size(self) -> (i32, i32) {
        match self {
            Self::Clock => (CLOCK_W, CLOCK_H),
            Self::Visualizer => (VIZ_W, VIZ_H),
        }
    }

    /// Frames per preview: clocks are a static instant, visualizers a loop.
    fn frames(self) -> usize {
        match self {
            Self::Clock => 1,
            Self::Visualizer => ANIM_FRAMES,
        }
    }
}

/// Document-created script: freeze the clock at the bake instant, force the
/// neutral English payload, replay neutral style/theme messages into the
/// page's own message listeners (the same shapes the bake script uses — both
/// families', widgets ignore the ones they do not handle), end intro
/// animations instantly, then post `widgetCaptureReady` once the load event,
/// fonts and two frames have all settled — with a trailing timer so a page
/// whose `load` never fires still signals eventually.
const CAPTURE_SHIM: &str = r#"(()=>{
const NativeDate=Date;
window.Date=class extends NativeDate{
  constructor(...args){super(...(args.length?args:[2026,5,18,10,8,0]));}
  static now(){return new NativeDate(2026,5,18,10,8,0).getTime();}
};
window.COREDESK_LOCALE={locale:'en',translations:{}};
const listeners=[];
try{
  const wv=window.chrome&&window.chrome.webview;
  if(wv){
    const orig=wv.addEventListener.bind(wv);
    wv.addEventListener=(name,fn)=>{if(name==='message')listeners.push(fn);return orig(name,fn);};
  }
}catch(_){}
addEventListener('DOMContentLoaded',()=>{
  try{
    document.documentElement.lang='en';
    document.documentElement.dir='ltr';
    const st=document.createElement('style');
    st.textContent='*,*::before,*::after{animation-duration:.001s!important;animation-delay:0s!important;transition-duration:.001s!important;transition-delay:0s!important}';
    (document.head||document.documentElement).appendChild(st);
  }catch(_){}
  const msgs=[
    {t:'clockStyle',adaptive:false,use24Hour:false},
    {t:'clockLocale',locale:'en',translations:{}},
    {t:'clockTheme',adaptive:false,use24Hour:false,isLightBackdrop:false},
    {t:'vizTheme',adaptive:false,eco:false,isLightBackdrop:false,luminance:32,accent:'#69b4ff'}
  ];
  for(const fn of listeners)for(const m of msgs){try{fn({data:m});}catch(_){}}
});
let signalled=false;
const signal=()=>{
  if(signalled)return;signalled=true;
  try{
    const wv=window.chrome&&window.chrome.webview;
    if(wv)wv.postMessage({type:'widgetCaptureReady'});
  }catch(_){}
};
addEventListener('load',()=>{
  const fonts=document.fonts&&document.fonts.ready?document.fonts.ready:Promise.resolve();
  fonts.then(()=>{try{requestAnimationFrame(()=>requestAnimationFrame(signal));}catch(_){signal();}});
  setTimeout(signal,1200);
});
setTimeout(signal,3000);
})();"#;

/// What the sweep walks: `Some` while a job sits between navigation and
/// teardown, with the phase channels shared into the WebView callbacks.
struct Job {
    id: String,
    kind: CaptureKind,
    started: Instant,
    encode_started: Option<Instant>,
    /// PNG frames collected so far — one for clocks, `ANIM_FRAMES` for a
    /// finished visualizer loop.
    frames: Vec<Vec<u8>>,
    /// When the latest frame completed — spaces the animated captures.
    frame_done_at: Option<Instant>,
}

pub struct WidgetCaptureSweep {
    pending: VecDeque<(CaptureKind, String)>,
    /// Ids already attempted this run, success or failure — a broken design
    /// must not rejoin the sweep on every housekeeping scan forever. Keyed
    /// `kind:id` so a name shared across families still captures both.
    attempted: std::collections::HashSet<String>,
    session: Option<Session>,
    job: Option<Job>,
    /// Set by the page shim's `widgetCaptureReady` post; cleared per job.
    ready: Rc<Cell<bool>>,
    /// Filled by the encode completion; cleared per frame.
    encoded: Rc<Cell<Option<windows_core::Result<Vec<u8>>>>>,
}

struct Session {
    comp: Option<CompWebview>,
    /// Ownership only — the HWND must outlive the composition tree.
    window: Window,
    /// Ownership only — unregistering while the window lives would orphan it.
    _class: WindowClass,
    /// The host's current pixel size — jobs resize it per family.
    size: (i32, i32),
}

impl WidgetCaptureSweep {
    pub fn new() -> Self {
        Self {
            pending: VecDeque::new(),
            attempted: std::collections::HashSet::new(),
            session: None,
            job: None,
            ready: Rc::new(Cell::new(false)),
            encoded: Rc::new(Cell::new(None)),
        }
    }

    /// Queue a design for capture unless it already sits in the pipeline.
    pub fn enqueue(&mut self, kind: CaptureKind, id: &str) {
        let key = format!("{}:{id}", matches!(kind, CaptureKind::Visualizer) as u8);
        if self.attempted.contains(&key)
            || self
                .job
                .as_ref()
                .is_some_and(|j| j.id == id && j.kind == kind)
            || self.pending.iter().any(|(k, p)| p == id && *k == kind)
        {
            return;
        }
        self.pending.push_back((kind, id.to_string()));
    }

    pub fn is_idle(&self) -> bool {
        self.pending.is_empty() && self.job.is_none()
    }

    /// User-layer widget designs whose `<id>.preview.png` is missing — the
    /// scan every trigger point shares, across both families. Factory
    /// designs ship their photos, and only the user layer is writable, so
    /// factory-only gaps are not queued at all.
    pub fn scan_missing(&mut self) {
        use coredesk_core::styles_fs as sfs;
        let Some(root) = sfs::user_styles_root() else {
            return;
        };
        for kind in [CaptureKind::Clock, CaptureKind::Visualizer] {
            let dir = root.join(kind.dir());
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let path = entry.path();
                if !path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("html"))
                {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !sfs::is_valid_style_id(stem) {
                    continue;
                }
                if path.with_extension("preview.png").is_file() {
                    continue;
                }
                self.enqueue(kind, stem);
            }
        }
    }

    /// One state-machine step. Returns `false` when nothing remains — the
    /// caller then kills the driving timer; the next trigger re-arms it.
    pub fn tick(&mut self, env: Option<&WebEnvironment>) -> bool {
        if self.job.is_none() {
            // Between jobs: drop into the next design, or end the sweep.
            let Some((kind, id)) = self.pending.pop_front() else {
                self.teardown_session();
                return false;
            };
            if !Self::still_missing(kind, &id) {
                return true;
            }
            let Some(env) = env else {
                // No WebView2 environment — nothing can capture this sweep.
                tracing::warn!("widget capture: no WebView2 environment, sweep deferred");
                self.pending.clear();
                self.teardown_session();
                return false;
            };
            if !self.start_job(env, kind, id) {
                return !self.is_idle();
            }
            return true;
        }

        let (kind, elapsed) = {
            let job = self.job.as_ref().expect("job checked above");
            (job.kind, job.started.elapsed())
        };
        if elapsed > JOB_CAP {
            let id = self.job.as_ref().map(|j| j.id.clone()).unwrap_or_default();
            tracing::warn!(id = %id, "widget capture: job timed out — skipped");
            self.finish_job();
            return true;
        }

        // Keep the synthetic performance alive for the whole visualizer bake —
        // every frame must catch the bars mid-motion, not a frozen line.
        if kind == CaptureKind::Visualizer {
            self.feed_spectrum(elapsed);
        }

        let job = self.job.as_ref().expect("job checked above");

        match job.encode_started {
            None => {
                let frames_wanted = job.kind.frames();
                if job.frames.len() >= frames_wanted {
                    self.finish_with_write();
                    return true;
                }
                if job.frames.is_empty() {
                    // First frame: wait for the page to settle.
                    let ready = self.ready.get() && elapsed >= READY_MIN_AGE;
                    if ready || elapsed >= READY_WAIT {
                        self.begin_encode();
                    }
                } else {
                    // Later frames: strict cadence so the loop reads as motion.
                    let due = job
                        .frame_done_at
                        .is_none_or(|at| at.elapsed() >= ANIM_INTERVAL);
                    if due {
                        self.begin_encode();
                    }
                }
                true
            }
            Some(encode_started) => {
                if let Some(outcome) = self.encoded.take() {
                    match outcome {
                        Ok(bytes) => {
                            if let Some(job) = self.job.as_mut() {
                                job.frames.push(bytes);
                                job.frame_done_at = Some(Instant::now());
                                job.encode_started = None;
                            }
                        }
                        Err(e) => {
                            tracing::warn!(
                                id = %self.job.as_ref().map(|j| j.id.as_str()).unwrap_or("?"),
                                error = %e,
                                "widget capture: encode failed"
                            );
                            self.finish_job();
                        }
                    }
                    return true;
                }
                if encode_started.elapsed() > ENCODE_WAIT {
                    tracing::warn!("widget capture: encode completion never arrived — skipped");
                    self.finish_job();
                }
                true
            }
        }
    }

    fn still_missing(kind: CaptureKind, id: &str) -> bool {
        use coredesk_core::styles_fs as sfs;
        let Some(root) = sfs::user_styles_root() else {
            return false;
        };
        let html = root.join(kind.dir()).join(format!("{id}.html"));
        html.is_file() && !html.with_extension("preview.png").is_file()
    }

    fn start_job(&mut self, env: &WebEnvironment, kind: CaptureKind, id: String) -> bool {
        let Some(document) = widget_doc::build_capture_document(kind.dir(), &id) else {
            tracing::warn!(id, "widget capture: design unreadable — skipped");
            return false;
        };
        if self.session.is_none() {
            match self.open_session(env) {
                Ok(session) => self.session = Some(session),
                Err(e) => {
                    tracing::warn!(error = %e, "widget capture: host creation failed");
                    self.pending.clear();
                    return false;
                }
            }
        }
        self.ready.set(false);
        self.encoded.set(None);

        // Per-family viewport: the host window and the composition surface
        // resize together so the capture comes out exactly `kind.size()`.
        let (want_w, want_h) = kind.size();
        let mut resized = false;
        if let Some(session) = self.session.as_mut() {
            if session.size != (want_w, want_h) {
                if session
                    .window
                    .set_bounds(OFFSCREEN_X, OFFSCREEN_Y, want_w, want_h)
                    .is_ok()
                {
                    if let Some(comp) = session.comp.as_ref() {
                        comp.set_bounds(want_w, want_h);
                    }
                    session.size = (want_w, want_h);
                    resized = true;
                }
            }
        }
        let _ = resized;

        let Some(session) = self.session.as_ref() else {
            return false;
        };
        let Some(comp) = session.comp.as_ref() else {
            return false;
        };
        if let Err(e) = comp.navigate_to_string(&document) {
            tracing::warn!(id, error = %e, "widget capture: navigation failed — skipped");
            return false;
        }
        tracing::info!(id, kind = ?kind, "widget capture: rendering design for preview");
        let key = format!("{}:{id}", matches!(kind, CaptureKind::Visualizer) as u8);
        self.attempted.insert(key);
        self.job = Some(Job {
            id,
            kind,
            started: Instant::now(),
            encode_started: None,
            frames: Vec::new(),
            frame_done_at: None,
        });
        true
    }

    /// The hidden host: a visible-but-offscreen popup (visible so Chromium
    /// never treats the surface as occluded, offscreen so nothing ever
    /// reaches the user's eye). The blank first document exists only so the
    /// shim can be registered before the real navigation mints its token.
    fn open_session(&self, env: &WebEnvironment) -> windows_core::Result<Session> {
        let class = WindowClass::register(CAPTURE_CLASS, ClassOptions::default())?;
        let ready = self.ready.clone();
        let handler: MessageHandler = Box::new(
            move |_hwnd: HWND, message: u32, _wparam: usize, _lparam: isize| -> Option<isize> {
                match message {
                    msg::WM_ERASEBKGND => Some(1),
                    _ => None,
                }
            },
        );
        let window = WindowBuilder::new(&class)
            .style(style::POPUP | style::CLIPCHILDREN)
            .ex_style(style::EX_TOOLWINDOW | style::EX_NOACTIVATE)
            .bounds(OFFSCREEN_X, OFFSCREEN_Y, CLOCK_W, CLOCK_H)
            .create(handler)?;
        let (cw, ch) = window.client_size();
        let comp = CompWebview::create(
            env.inner(),
            window.hwnd(),
            96,
            (cw, ch),
            "<html><body></body></html>",
            move |json| {
                if json.contains("widgetCaptureReady") {
                    ready.set(true);
                }
            },
        )?;
        comp.add_script_on_document_created(CAPTURE_SHIM)?;
        window.show_no_activate();
        tracing::info!("widget capture: offscreen host ready");
        Ok(Session {
            comp: Some(comp),
            size: (cw, ch),
            window,
            _class: class,
        })
    }

    /// Posts one synthetic spectrum frame into the page — the exact
    /// `vizSpectrum` contract the live engine produces, shaped like music:
    /// a kick pulse near 120 BPM driving the bass bands, mids swaying with
    /// the bar, hats jittering fast up top, everything decaying towards the
    /// treble end. Deterministic per timestamp so frames differ but never
    /// jump discontinuously.
    fn feed_spectrum(&mut self, elapsed: Duration) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some(comp) = session.comp.as_ref() else {
            return;
        };
        const BANDS: usize = crate::visualizer_engine::BANDS;
        let t = elapsed.as_secs_f32();
        // ~120 BPM kick: sharp attack, fast decay, twice per beat cycle.
        let beat_phase = (t * 2.0).fract();
        let kick = (1.0 - beat_phase).max(0.0).powf(3.0);
        // Slower bar-level sway so the mids breathe across the loop.
        let sway = (t * 0.9).sin() * 0.5 + 0.5;
        let mut bands = String::with_capacity(BANDS * 5 + 2);
        bands.push('[');
        for i in 0..BANDS {
            let fi = i as f32;
            let pos = fi / (BANDS - 1) as f32;
            // Base envelope: bass strong, treble quiet.
            let envelope = (1.0 - pos).powf(1.6);
            // Per-band motion: kick dominates down low, fast jitter up high,
            // with a deterministic hash wobble so neighbouring bands differ.
            let wobble = ((fi * 12.9898 + (t * 60.0).floor() * 78.233).sin() * 43758.5453)
                .fract()
                .abs();
            let drive = if pos < 0.25 {
                kick
            } else if pos < 0.6 {
                sway * 0.7 + wobble * 0.3
            } else {
                wobble * (0.4 + 0.6 * kick)
            };
            let v = (envelope * (0.25 + 0.75 * drive)).clamp(0.02, 1.0);
            if i > 0 {
                bands.push(',');
            }
            bands.push_str(&format!("{v:.3}"));
        }
        bands.push(']');
        let level = (0.35 + 0.5 * kick).min(1.0);
        let peak = (0.55 + 0.45 * kick).min(1.0);
        comp.post_json(&format!(
            "{{\"t\":\"vizSpectrum\",\"bands\":{bands},\"level\":{level:.3},\"peak\":{peak:.3},\"paused\":false}}"
        ));
    }

    fn begin_encode(&mut self) {
        let Some(session) = self.session.as_ref() else {
            self.finish_job();
            return;
        };
        let Some(comp) = session.comp.as_ref() else {
            self.finish_job();
            return;
        };
        let encoded = self.encoded.clone();
        let result = comp.capture_preview_png(move |outcome| {
            encoded.set(Some(outcome));
        });
        match result {
            Ok(()) => {
                if let Some(job) = self.job.as_mut() {
                    job.encode_started = Some(Instant::now());
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "widget capture: CapturePreview call failed");
                self.finish_job();
            }
        }
    }

    /// All frames collected — splice (or pass through) and write.
    fn finish_with_write(&mut self) {
        let Some(job) = self.job.as_ref() else {
            return;
        };
        let refs: Vec<&[u8]> = job.frames.iter().map(Vec::as_slice).collect();
        let result = if refs.len() == 1 {
            Ok(refs[0].to_vec())
        } else {
            coredesk_core::png_anim::assemble_apng(&refs, ANIM_DELAY_NUM, ANIM_DELAY_DEN)
        };
        match result {
            Ok(bytes) => self.save_preview(&bytes),
            Err(e) => {
                tracing::warn!(id = %job.id, error = %e, "widget capture: APNG assembly failed")
            }
        }
        self.finish_job();
    }

    /// Writes the PNG beside the design file — the exact path the gallery's
    /// thumbnail lookup resolves. Bytes are validated like the gallery does
    /// so a corrupt capture can never masquerade as a photo.
    fn save_preview(&self, bytes: &[u8]) {
        let Some(job) = self.job.as_ref() else {
            return;
        };
        use coredesk_core::styles_fs as sfs;
        let valid = bytes.len() > 100
            && bytes.len() <= 2 * 1024 * 1024
            && bytes.starts_with(b"\x89PNG\r\n\x1a\n");
        if !valid {
            tracing::warn!(id = %job.id, len = bytes.len(), "widget capture: implausible PNG — not written");
            return;
        }
        let Some(root) = sfs::user_styles_root() else {
            return;
        };
        let dest: PathBuf = root
            .join(job.kind.dir())
            .join(format!("{}.html", job.id))
            .with_extension("preview.png");
        match std::fs::write(&dest, bytes) {
            Ok(()) => {
                tracing::info!(id = %job.id, bytes = bytes.len(), dest = %dest.display(), "widget capture: preview written")
            }
            Err(e) => {
                tracing::warn!(id = %job.id, error = %e, "widget capture: preview write failed")
            }
        }
    }

    fn finish_job(&mut self) {
        self.job = None;
        // The next navigation re-arms the channels; a fresh page always
        // starts unready and unencoded.
        self.ready.set(false);
        self.encoded.set(None);
    }

    fn teardown_session(&mut self) {
        if let Some(mut session) = self.session.take() {
            if let Some(comp) = session.comp.take() {
                comp.close();
            }
            drop(session);
        }
    }
}

impl Drop for WidgetCaptureSweep {
    fn drop(&mut self) {
        self.teardown_session();
    }
}
