//! Only browse the PTP service. A discovery never initiates a TCP connection.
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    net::Ipv4Addr,
    sync::mpsc,
    time::{Duration, Instant},
};

const SERVICE: &str = "_ptp._tcp.local.";
#[derive(Default)]
pub struct Discovery(Option<mpsc::Receiver<String>>);

fn candidates(
    name: &str,
    addresses: impl IntoIterator<Item = Ipv4Addr>,
    port: u16,
) -> Vec<serde_json::Value> {
    let Some(label) = name.strip_suffix("._ptp._tcp.local.") else {
        return vec![];
    };
    if port == 0 || label.is_empty() || label.len() > 128 || label.chars().any(char::is_control) {
        return vec![];
    }
    addresses
        .into_iter()
        .filter(|addr| addr.is_private() || addr.is_link_local())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(4)
        .map(|addr| json!({"name":label,"host":addr,"port":port}))
        .collect()
}

fn browse() -> Result<Vec<serde_json::Value>, mdns_sd::Error> {
    let mdns = ServiceDaemon::new()?;
    let result = (|| {
        let rx = mdns.browse(SERVICE)?;
        let start = Instant::now();
        let mut found = BTreeMap::new();
        while start.elapsed() < Duration::from_secs(6) && found.len() < 32 {
            if let Ok(event) = rx.recv_timeout(Duration::from_millis(200)) {
                match event {
                    ServiceEvent::ServiceResolved(service) => {
                        let name = service.get_fullname();
                        let rows = candidates(name, service.get_addresses_v4(), service.get_port());
                        if !rows.is_empty() {
                            found.insert(name.to_owned(), rows);
                        }
                    }
                    ServiceEvent::ServiceRemoved(_, name) => {
                        found.remove(&name);
                    }
                    _ => (),
                }
            }
        }
        let _ = mdns.stop_browse(SERVICE);
        Ok(found.into_values().flatten().collect())
    })();
    let _ = mdns.shutdown();
    result
}

impl Discovery {
    pub fn start(&mut self) -> String {
        if self.0.is_some() {
            return "Discovery already in progress".into();
        }
        let (tx, rx) = mpsc::channel();
        self.0 = Some(rx);
        std::thread::spawn(move || {
            let event = match browse() {
                Ok(items) => json!({"devices":items}),
                Err(_) => json!({"error":"Local discovery unavailable. Enter an address."}),
            };
            let _ = tx.send(event.to_string());
        });
        String::new()
    }
    pub fn take(&mut self) -> String {
        let Some(rx) = &self.0 else {
            return String::new();
        };
        let value = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return String::new(),
            _ => json!({"error":"Discovery stopped"}).to_string(),
        };
        self.0 = None;
        value
    }
}

#[test]
fn service_records_only_suggest_local_camera_addresses() {
    let ips = [
        Ipv4Addr::LOCALHOST,
        Ipv4Addr::new(192, 168, 0, 2),
        Ipv4Addr::new(169, 254, 1, 2),
        Ipv4Addr::new(8, 8, 8, 8),
    ];
    let items = candidates("A camera._ptp._tcp.local.", ips, 15740);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["port"], 15740);
    assert_eq!(items[1]["host"], "192.168.0.2");
    assert!(candidates("A camera._http._tcp.local.", ips, 80).is_empty());
    assert!(candidates("A camera._ptp._tcp.local.", ips, 0).is_empty());
}
