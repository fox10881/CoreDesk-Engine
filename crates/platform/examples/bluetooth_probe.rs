use coredesk_platform::bluetooth;
use coredesk_platform::com::MtaGuard;

fn main() {
    let _mta = MtaGuard::init().expect("mta init");

    let radios = bluetooth::radios();
    println!("radios: {}", radios.len());
    for (kind, on) in &radios {
        println!("  {:?} | {}", kind, if *on { "ON" } else { "off" });
    }
    match bluetooth::airplane_on() {
        None => println!("airplane: n/a (no radios)"),
        Some(true) => println!("airplane: ON"),
        Some(false) => println!("airplane: off"),
    }

    match bluetooth::radio_on() {
        None => println!("radio: NONE (no bluetooth radio on this machine)"),
        Some(true) => println!("radio: ON"),
        Some(false) => println!("radio: OFF"),
    }

    let devices = bluetooth::paired();
    println!("paired devices: {}", devices.len());
    for d in &devices {
        println!(
            "  {} | {} | {} | kind {:?} | container {:x}",
            d.name,
            if d.connected {
                "connected"
            } else {
                "paired   "
            },
            if d.low_energy { "LE " } else { "BR/EDR" },
            d.kind,
            d.container
        );
    }

    let batteries = bluetooth::batteries();
    println!("batteries: {}", batteries.len());
    for b in &batteries {
        println!(
            "  {} | {}% | container {:x}",
            b.name, b.percent, b.container
        );
    }
}
