use mdns_sd::{ServiceDaemon, ServiceInfo, DaemonEvent, IfKind, RecvTimeoutError};
use std::net::{IpAddr, SocketAddrV4};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);

/// A simple wrapper for mDNS service registration
pub struct MdnsService {
    daemon: ServiceDaemon,
    service_fullname: Option<String>,
    daemon_shutdown: bool,
}

impl MdnsService {
    /// Create a new mDNS service instance
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let daemon = ServiceDaemon::new()?;
        Ok(Self {
            daemon,
            service_fullname: None,
            daemon_shutdown: false,
        })
    }

    /// Register an mDNS service
    /// 
    /// # Arguments
    /// * `name` - The instance name of the service (e.g., "my-device")
    /// * `protocol` - The service protocol (e.g., "_http._tcp" or "_ssh._tcp")
    /// * `address` - The actual bound IPv4 address and port
    /// 
    /// # Example
    /// ```no_run
    /// # use mot_core::mdns_service_manager::MdnsService;
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let mut mdns = MdnsService::new()?;
    /// mdns.register("my-device", "_http._tcp", "0.0.0.0:8080".parse()?)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn register(
        &mut self,
        name: &str,
        protocol: &str,
        address: SocketAddrV4,
    ) -> Result<(), Box<dyn std::error::Error>> {
        // Format the service type with .local. suffix
        let service_type = if protocol.ends_with(".local.") {
            protocol.to_string()
        } else {
            format!("{}.local.", protocol)
        };

        // Use the machine's hostname or a default
        let hostname = hostname::get()
            .unwrap_or_else(|_| "localhost".into())
            .to_string_lossy()
            .to_string();
        let service_hostname = format!("{}.local.", hostname);

        let service_info = make_service_info(name, &service_type, &service_hostname, address)?;

        // Store the fullname for potential unregistration
        self.service_fullname = Some(service_info.get_fullname().to_string());

        // Register the service
        self.daemon.register(service_info)?;

        Ok(())
    }

    /// Unregister the currently registered service
    pub fn unregister(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(fullname) = self.service_fullname.take() {
            let receiver = self.daemon.unregister(&fullname)?;
            // The daemon returns exactly one status. Do not wait for channel closure.
            receiver.recv_timeout(CLEANUP_TIMEOUT)?;
        }
        Ok(())
    }

    /// Keep the service running while monitoring the running flag
    /// Will automatically unregister when running becomes false
    pub fn run_with_interrupt(
        &mut self, 
        running: Arc<AtomicBool>
    ) -> Result<(), Box<dyn std::error::Error>> {
        let monitor = self.daemon.monitor()?;
        
        // Set a receive timeout so we can periodically check the running flag
        let timeout = Duration::from_millis(100);
        
        while running.load(Ordering::SeqCst) {
            match monitor.recv_timeout(timeout) {
                Ok(event) => {
                    if let DaemonEvent::Error(e) = event {
                        // Unregister before returning error
                        let _ = self.unregister();
                        return Err(Box::new(e));
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    // Timeout occurred, check running flag and continue
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    // Channel disconnected, exit gracefully
                    break;
                }
            }
        }
        
        // Try both operations even if unregister fails.
        let unregister_result = self.unregister();
        let shutdown_result = self.shutdown();
        unregister_result?;
        shutdown_result?;

        #[cfg(debug_assertions)]
        println!("mDNS service unregistered gracefully");
        
        Ok(())
    }

    /// Stop the daemon and wait a bounded time for acknowledgement.
    fn shutdown(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        if !self.daemon_shutdown {
            self.daemon_shutdown = true;
            self.daemon.shutdown()?.recv_timeout(CLEANUP_TIMEOUT)?;
        }
        Ok(())
    }

}

fn make_service_info(
    name: &str,
    service_type: &str,
    service_hostname: &str,
    address: SocketAddrV4,
) -> Result<ServiceInfo, Box<dyn std::error::Error>> {
    let properties: [(&str, &str); 0] = [];
    let bind_ip = *address.ip();
    let host_ips = if bind_ip.is_unspecified() {
        String::new()
    } else {
        bind_ip.to_string()
    };
    let mut service_info = ServiceInfo::new(
        service_type,
        name,
        service_hostname,
        host_ips.as_str(),
        address.port(),
        &properties[..],
    )?;
    if bind_ip.is_unspecified() {
        service_info = service_info.enable_addr_auto();
        service_info.set_interfaces(vec![IfKind::IPv4]);
    } else {
        service_info.set_interfaces(vec![IfKind::Addr(IpAddr::V4(bind_ip))]);
    }

    Ok(service_info)
}

impl Drop for MdnsService {
    fn drop(&mut self) {
        // Attempt to unregister on drop
        let _ = self.unregister();
        let _ = self.shutdown();
    }
}

// Example usage
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    #[test]
    fn advertised_address_and_port_follow_listener_binding() {
        let specific = make_service_info(
            "test", "_osc._udp.local.", "test.local.",
            "127.0.0.1:1234".parse().unwrap(),
        ).unwrap();
        assert_eq!(specific.get_port(), 1234);
        assert!(specific.get_addresses().contains(&"127.0.0.1".parse::<IpAddr>().unwrap()));
        assert!(!specific.is_addr_auto());

        let wildcard = make_service_info(
            "test", "_osc._udp.local.", "test.local.",
            "0.0.0.0:5678".parse().unwrap(),
        ).unwrap();
        assert_eq!(wildcard.get_port(), 5678);
        assert!(wildcard.is_addr_auto());
    }

    #[test]
    fn test_interrupt_registration() {
        let mut mdns = MdnsService::new().unwrap();
        let running = Arc::new(AtomicBool::new(true));
        
        // Register a simple HTTP service
        mdns.register("my-web-server", "_http._tcp", SocketAddrV4::new(std::net::Ipv4Addr::UNSPECIFIED, 8080)).unwrap();
        
        // Simulate an interrupt while the monitor is waiting.
        let running_clone = running.clone();
        let interrupt = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            running_clone.store(false, Ordering::SeqCst);
        });

        let start = std::time::Instant::now();
        mdns.run_with_interrupt(running).unwrap();
        interrupt.join().unwrap();
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(mdns.service_fullname.is_none());
        assert!(mdns.daemon_shutdown);
        // Repeated cleanup should be a no-op.
        mdns.unregister().unwrap();
        mdns.shutdown().unwrap();
    }
}
