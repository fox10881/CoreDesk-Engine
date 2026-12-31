//! Widget design documents — the file-backed WebView2 payloads behind the
//! clock and audio-visualizer widgets.
//!
//! Each design is a self-contained `<id>.html` resolved through the
//! two-layer `styles_fs` catalog ([`styles_fs::CLOCK_WIDGET_DIR`] /
//! [`styles_fs::VISUALIZER_WIDGET_DIR`]): a factory file next to the exe,
//! a user file under `%APPDATA%\CoreDeskEngine\Styles` shadowing it. The
//! host `NavigateToString`s [`build_widget_document`]'s output — the file
//! bytes with the `<!-- COREDESK_LOCALE -->` and
//! `<script src="i18n.js"></script>` markers (when present) swapped for the
//! live locale payload, so a mod file opts into localization by keeping
//! the markers.
//!
//! Inbound page→host messages run through [`widget_message_allowed`]'s
//! allowlist: a mod file is user-authored JavaScript, and the settings
//! message channel it shares with the settings UI must not be driven by
//! anything but the widget's own ready handshake.

use crate::clock_host::I18N_JS;

const WIDGET_CSP_META: &str = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src 'none'; connect-src 'none'; frame-src 'none';\">";

/// rAF de-freezer injected into Visualizer widget documents (installed *before*
/// the eco shim so eco's requests stay tracked): WebView2's runtime can stop
/// scheduling `requestAnimationFrame` while the widget's own `resize` handler
/// has already wiped the canvas — the widget then renders nothing forever
/// because the pending rAF id stays non-zero and the page's own `!raf` re-arm
/// guard never trips. The wrapper tracks every outstanding callback; a
/// `setInterval` watchdog (timers keep running when rAF is frozen) cancels any
/// callback stalled >250 ms and runs it synchronously, so the paint loop
/// re-arms itself and the canvas repaints even while Chromium still believes
/// the surface should stay idle.
const VIZ_RAF_SHIM: &str = "<script>(()=>{const realRaf=window.requestAnimationFrame.bind(window),realCancel=window.cancelAnimationFrame.bind(window),pending=new Map();let wv=null,stalled=false;const attach=()=>{try{const w=window.chrome&&window.chrome.webview;if(w&&w!==wv)wv=w;}catch(_){wv=null;}setTimeout(attach,wv?1000:50);};attach();const report=ev=>{try{if(wv)wv.postMessage({type:'vizDiag',ev:ev,vs:document.visibilityState,pending:pending.size});}catch(_){}};window.requestAnimationFrame=cb=>{let id=0;const run=now=>{pending.delete(id);cb(now);};id=realRaf(run);pending.set(id,{run:run,at:performance.now()});return id;};window.cancelAnimationFrame=id=>{pending.delete(id);realCancel(id);};setInterval(()=>{if(!pending.size){if(stalled){stalled=false;report('raf-ok');}return;}const now=performance.now();let drove=false;for(const[id,p]of pending){if(now-p.at>250){pending.delete(id);realCancel(id);try{p.run(now);drove=true;}catch(_){}}}if(drove&&!stalled){stalled=true;report('raf-stall');}},125);})();</script>";

/// Resize-safety shim injected into Visualizer widget documents (registered
/// before the page's own `resize` listener because the shim lands in `<head>`,
/// so it always sees the last painted frame): a paused visualizer — audio
/// slumber or an occluded desktop — intentionally stops its rAF loop, and the
/// page's `resize` handler clears the canvas backing store with no repaint
/// until the feed resumes: the widget stays blank through the whole pause.
/// This listener snapshots the pre-clear frame and, once the page's handler
/// ran (deferred one task), probes a tiny downsample — if the canvas is still
/// transparent the saved frame is painted back stretched over the new size.
/// A live page repaints itself so the probe finds pixels and does nothing.
const VIZ_RESIZE_SHIM: &str = "<script>(()=>{let off=null;addEventListener('resize',()=>{const c=document.querySelector('canvas');if(!c||!c.width||!c.height)return;try{if(!off)off=document.createElement('canvas');off.width=c.width;off.height=c.height;off.getContext('2d').drawImage(c,0,0);}catch(_){return;}setTimeout(()=>{try{const p=document.createElement('canvas');p.width=8;p.height=8;const px=p.getContext('2d');px.drawImage(c,0,0,8,8);const d=px.getImageData(0,0,8,8).data;let painted=false;for(let i=3;i<d.length;i+=4){if(d[i]>0){painted=true;break;}}if(painted)return;const x=c.getContext('2d');x.setTransform(1,0,0,1,0,0);x.clearRect(0,0,c.width,c.height);x.drawImage(off,0,0,c.width,c.height);}catch(_){}},0);});})();</script>";

/// Eco-mode 30 FPS `requestAnimationFrame` throttle injected into Visualizer
/// widget documents: when `vizTheme` carries `"eco": true`, `requestAnimationFrame`
/// paces callbacks at ~33.3 ms (30 FPS); when `"eco": false`, it runs at native
/// 60 FPS with zero overhead.
const VIZ_ECO_SHIM: &str = "<script>(()=>{const origRaf=window.requestAnimationFrame.bind(window),origCancel=window.cancelAnimationFrame.bind(window),tokens=new Map();let eco=false,last=0,attached=null;const handler=e=>{const m=e.data||{};if(m.t==='vizTheme'&&m.eco!==undefined)eco=!!m.eco;};const attach=()=>{try{const wv=window.chrome&&window.chrome.webview;if(wv&&wv!==attached){attached=wv;wv.addEventListener('message',handler);}}catch(_){attached=null;}setTimeout(attach,attached?500:10);};attach();window.requestAnimationFrame=cb=>{if(!eco)return origRaf(cb);let first=0;const token={id:0,cancelled:false};const step=now=>{if(token.cancelled)return;if(now-last<32){token.id=origRaf(step);return;}last=now;tokens.delete(first);cb(now);};token.id=origRaf(step);first=token.id;tokens.set(first,token);return first;};window.cancelAnimationFrame=id=>{const token=tokens.get(id);if(token){token.cancelled=true;tokens.delete(id);origCancel(token.id);return;}origCancel(id);};})();</script>";

fn inject_csp(doc: String, is_visualizer: bool) -> String {
    let extra = if is_visualizer {
        format!("{WIDGET_CSP_META}{VIZ_RAF_SHIM}{VIZ_RESIZE_SHIM}{VIZ_ECO_SHIM}")
    } else {
        WIDGET_CSP_META.to_string()
    };
    let lower = doc.to_ascii_lowercase();
    if let Some(idx) = lower.find("<head>") {
        let insert_at = idx + "<head>".len();
        let mut out = String::with_capacity(doc.len() + extra.len() + 1);
        out.push_str(&doc[..insert_at]);
        out.push_str(&extra);
        out.push_str(&doc[insert_at..]);
        out
    } else {
        format!("{extra}{doc}")
    }
}

/// Builds the document a widget host navigates to for design `id` in
/// `category`: the resolved `.html` file with a strict CSP and locale
/// markers injected.
/// `None` when no file resolves (factory missing + no user override) or it
/// fails the size/UTF-8 checks — callers treat that like an unknown id.
pub(crate) fn build_widget_document(category: &str, id: &str) -> Option<String> {
    let is_viz = category == coredesk_core::styles_fs::VISUALIZER_WIDGET_DIR;
    let file = coredesk_core::styles_fs::load_widget_document(category, id)?;
    if !file.contains("<!-- COREDESK_LOCALE -->") && !file.contains("i18n.js") {
        return Some(inject_csp(file, is_viz));
    }
    let payload = coredesk_core::i18n::ui_payload()
        .to_string()
        .replace('<', "\\u003c");
    Some(inject_csp(
        file.replace(
            "<!-- COREDESK_LOCALE -->",
            &format!("<script>window.COREDESK_LOCALE={payload};</script>"),
        )
        .replace(
            "<script src=\"i18n.js\"></script>",
            &format!("<script>{I18N_JS}</script>"),
        ),
        is_viz,
    ))
}

/// The widget message allowlist: only `{"type": <allowed>}` reaches the
/// settings channel. Widget pages speak exactly one type (`clockReady` /
/// `vizReady`); anything else a modded document posts is dropped and
/// logged once per document load.
pub(crate) fn widget_message_allowed(json: &str, allowed: &[&str]) -> bool {
    let ok = serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|v| v["type"].as_str().map(str::to_owned))
        .is_some_and(|t| allowed.contains(&t.as_str()));
    if !ok {
        tracing::debug!(json, "widget page message dropped by allowlist");
    }
    ok
}

/// The document the offscreen preview capture navigates to. Unlike the live
/// widget document, the runtime locale payload is NOT baked in: the capture
/// shim (registered as a document-created script) supplies the neutral
/// English payload ahead of every page script, so baked photos stay
/// locale-independent like the factory set. The `i18n.js` helper is still
/// inlined — designs legitimately call into it; with empty translations it
/// falls through to the English source strings.
pub(crate) fn build_capture_document(category: &str, id: &str) -> Option<String> {
    let is_viz = category == coredesk_core::styles_fs::VISUALIZER_WIDGET_DIR;
    let file = coredesk_core::styles_fs::load_widget_document(category, id)?;
    let stripped = file
        .replace("<!-- COREDESK_LOCALE -->", "")
        .replace(
            "<script src=\"i18n.js\"></script>",
            &format!("<script>{I18N_JS}</script>"),
        );
    Some(inject_csp(stripped, is_viz))
}

/// Static English photo beside the resolved widget document. A custom override
/// must carry its own photo: never show a different factory design as its preview.
/// No widget document or script is executed when browsing the settings gallery.
pub(crate) fn clock_thumbnail(id: &str) -> Option<String> {
    widget_thumbnail(coredesk_core::styles_fs::CLOCK_WIDGET_DIR, id)
}

/// The gallery photo of any widget family: `<id>.preview.png` beside the
/// resolved design file, size-capped and signature-checked exactly like the
/// clock path. An animated APNG passes the same checks — it is a PNG.
pub(crate) fn widget_thumbnail(dir: &str, id: &str) -> Option<String> {
    style_thumbnail(dir, id, "html")
}

/// Gallery photo of any file-backed style family: `<id>.preview.png` beside
/// the resolved `<id>.<ext>` (widget html, effect json, styler json), capped
/// and signature-checked like the clock path. APNG passes the same checks.
pub(crate) fn style_thumbnail(dir: &str, id: &str, ext: &str) -> Option<String> {
    let path = coredesk_core::styles_fs::resolve_path_ext(
        &coredesk_core::styles_fs::factory_styles_root(),
        coredesk_core::styles_fs::user_styles_root().as_deref(),
        dir, id, ext,
    )?.with_extension("preview.png");
    if std::fs::metadata(&path).ok()?.len() > 2 * 1024 * 1024 { return None; }
    let bytes = std::fs::read(path).ok()?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") { return None; }
    Some(format!("data:image/png;base64,{}", coredesk_core::base64::encode(&bytes)))

}
