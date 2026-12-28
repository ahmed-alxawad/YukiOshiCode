//! The addresses of this computer's own network interfaces. The policy reads them at every check,
//! so an address that appears or disappears (VPN, Wi-Fi, a new LAN) counts from the next check on.

use std::io;
use std::net::IpAddr;

/// Lists the addresses the computer has now. Tests use a fake that can change between checks.
pub trait OwnAddresses: Send + Sync {
    fn addresses(&self) -> io::Result<Vec<IpAddr>>;
}

/// Reads the operating system's interface table (getifaddrs on macOS and Linux, the adapter
/// table on Windows). Errors are passed on: an unknown table must refuse, not allow.
pub struct SystemAddresses;

impl OwnAddresses for SystemAddresses {
    fn addresses(&self) -> io::Result<Vec<IpAddr>> {
        Ok(if_addrs::get_if_addrs()?.into_iter().map(|interface| interface.ip()).collect())
    }
}
