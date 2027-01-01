use coredesk_platform::com::MtaGuard;
use coredesk_platform::hotspot;

fn main() {
    let _mta = MtaGuard::init().expect("mta init");
    match hotspot::is_on() {
        None => println!("hotspot: n/a (no shareable connection)"),
        Some(true) => println!("hotspot: ON"),
        Some(false) => println!("hotspot: off"),
    }
}
