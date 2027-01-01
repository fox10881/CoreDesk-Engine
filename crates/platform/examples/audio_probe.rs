use coredesk_platform::audio_out;
use coredesk_platform::com::MtaGuard;

fn main() {
    let _mta = MtaGuard::init().expect("mta init");
    let default = audio_out::default_output();
    println!("default: {}", default.as_deref().unwrap_or("(none)"));
    for d in audio_out::outputs() {
        let mark = if Some(&d.id) == default.as_ref() {
            " <-- current"
        } else {
            ""
        };
        println!("  {} | {}{}", d.name, d.id.get(..40).unwrap_or(&d.id), mark);
    }
}
