//! Background mDNS browsing for OSC services (`_osc._udp`), used by the OSC
//! Send node to pick a target.

use mdns_sd::{ServiceDaemon, ServiceEvent};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::thread;

const OSC_SERVICE: &str = "_osc._udp.local.";

/// Discovered OSC services by full name, as `ip:port` targets.
#[derive(Clone, Default)]
pub struct Discovery {
    services: Arc<Mutex<BTreeMap<String, String>>>,
    daemon: Option<ServiceDaemon>,
}

impl Discovery {
    /// Starts browsing. Failure leaves the list empty; the GUI still works.
    pub fn start() -> Discovery {
        let mut discovery = Discovery::default();
        let Ok(daemon) = ServiceDaemon::new() else { return discovery };
        let Ok(receiver) = daemon.browse(OSC_SERVICE) else { return discovery };
        let services = discovery.services.clone();
        thread::spawn(move || {
            while let Ok(event) = receiver.recv() {
                match event {
                    ServiceEvent::ServiceResolved(service) => {
                        if let Some(ip) = service.get_addresses_v4().into_iter().min() {
                            let target = format!("{ip}:{}", service.get_port());
                            services.lock().unwrap().insert(service.get_fullname().to_string(), target);
                        }
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => {
                        services.lock().unwrap().remove(&fullname);
                    }
                    ServiceEvent::SearchStopped(_) => break,
                    _ => {}
                }
            }
        });
        discovery.daemon = Some(daemon);
        discovery
    }

    /// (display name, target) pairs.
    pub fn services(&self) -> Vec<(String, String)> {
        self.services
            .lock()
            .unwrap()
            .iter()
            .map(|(name, target)| (display_name(name), target.clone()))
            .collect()
    }

    pub fn stop(&mut self) {
        if let Some(daemon) = self.daemon.take() {
            let _ = daemon.shutdown();
        }
    }
}

/// The instance part of a full service name: `studio._osc._udp.local.` → `studio`.
pub fn display_name(fullname: &str) -> String {
    fullname
        .strip_suffix(OSC_SERVICE)
        .map(|name| name.trim_end_matches('.'))
        .unwrap_or(fullname)
        .replace("\\.", ".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names_strip_the_service_type() {
        assert_eq!(display_name("mot-osc-listener._osc._udp.local."), "mot-osc-listener");
        assert_eq!(display_name("my\\.box._osc._udp.local."), "my.box");
        assert_eq!(display_name("other"), "other");
    }
}
