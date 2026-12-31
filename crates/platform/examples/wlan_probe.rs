use coredesk_platform::wlan::Wlan;

fn main() {
    let Some(w) = Wlan::open() else {
        println!("no wlan session");
        return;
    };
    for iface in w.interfaces() {
        println!("iface: {}", iface.description);
        w.scan(&iface.guid);
        std::thread::sleep(std::time::Duration::from_millis(1800));
        let nets = w.networks(&iface.guid);
        for n in &nets {
            println!(
                "  {} | sig {}% | {} | {} | profile: {:?}",
                n.ssid,
                n.signal,
                if n.secured { "secured" } else { "open" },
                if n.connected { "CONNECTED" } else { "" },
                n.profile
            );
        }
        println!("  total networks: {}", nets.len());
    }
}
