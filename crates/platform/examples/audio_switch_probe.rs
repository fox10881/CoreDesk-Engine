//! Round-trip verification of the audio output switch: moves the default to
//! the next device, confirms, and restores. Run manually on real hardware —
//! the blip is sub-second but audible, so this is never wired into CI.

use coredesk_platform::audio_out;
use coredesk_platform::com::MtaGuard;

fn main() {
    let _mta = MtaGuard::init().expect("mta");
    let original = audio_out::default_output().expect("has default");
    let other = audio_out::outputs()
        .into_iter()
        .find(|d| d.id != original)
        .expect("two devices");
    println!("switching to: {}", other.name);
    let ok = audio_out::set_default(&other.id);
    println!("set_default returned: {ok}");
    let now = audio_out::default_output().unwrap_or_default();
    println!("default now is target: {}", now == other.id);
    let back = audio_out::set_default(&original);
    let restored = audio_out::default_output().unwrap_or_default() == original;
    println!("restored original: {restored} (set returned {back})");
}
