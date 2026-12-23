//! Where the companion listens and who may connect: the address plan ([`plan`]), the checks of every connection
//! ([`peer_allowed`], [`host_allowed`]), binding to one interface (`SO_BINDTODEVICE`), and tailscaled's LocalAPI
//! (`whois` and this node's own status) over its Unix socket.
//!
//! It listens on two networks (0.5): Tailscale's own addresses and the Wi-Fi's IPv4 address (a home network's private
//! range). Binding to an address alone is not enough on Linux: with the weak host model a packet for 100.x that arrives
//! on wlan0 is accepted too. Each listening socket is therefore tied to its interface (`tailscale0` or `wlan0`,
//! `SO_BINDTODEVICE`), and each accepted connection must come from that network's kind of address ([`peer_allowed_on`]):
//! a Tailscale address on the Tailscale socket, a private one on the Wi-Fi socket. A browser on the Wi-Fi is never an
//! owner's device: it always pairs with the code (`api::Ctx::principal` looks at `Conn::lan`).

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// tailscaled's socket on ROCKNIX (`--socket=` in tailscaled.service).
pub const TAILSCALED_SOCKET: &str = "/run/tailscale/tailscaled.sock";

/// 100.64.0.0/10 (Tailscale's IPv4 addresses, the CGNAT range) or fd7a:115c:a1e0::/48 (its IPv6 range).
pub fn is_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (o[1] & 0xc0) == 64
        }
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_tailnet(IpAddr::V4(v4)),
            None => {
                let s = v6.segments();
                s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
            }
        },
    }
}

/// One address of one network interface.
#[derive(Clone, Debug, PartialEq)]
pub struct Iface {
    pub name: String,
    pub addr: IpAddr,
    /// The kernel's index of the interface: a `tailscale0` made anew (tailscaled restarted) has another one.
    pub index: u32,
}

/// A socket to open: this address, tied to this interface.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Listen {
    pub addr: SocketAddr,
    pub iface: String,
    /// The interface's index when the plan was made: part of the comparison, so that a socket tied to an interface
    /// that was made anew with the same name and address is opened again. 0 for fixed addresses.
    pub index: u32,
    /// The Wi-Fi (home network) socket: its browsers always pair with the code, nobody is let in by Tailscale.
    pub lan: bool,
}

/// The Wi-Fi interface: the one the Wi-Fi page joins with (`wifi::interface_name`): the USB adapter found at the start
/// on a handheld without a Wi-Fi chip (`wlx…`), else `wlan0`; `POCKETUI_WIFI_IFACE` in the virtual device.
pub fn wifi_iface() -> String {
    crate::wifi::interface_name()
}

/// An IPv4 address of a home network: 10/8, 172.16/12, 192.168/16, link-local 169.254/16, and 100.64/10 (what a phone
/// hotspot hands out). Never a public address: a Pocket that got one, or a browser that comes from one, is on no home
/// network, and the companion stays off it.
pub fn is_home(ip: IpAddr) -> bool {
    let v4 = match ip {
        IpAddr::V4(v4) => v4,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4,
            None => return false,
        },
    };
    let o = v4.octets();
    v4.is_private() || v4.is_link_local() || (o[0] == 100 && (o[1] & 0xc0) == 64)
}

/// Where to listen, given the interfaces: Tailscale's addresses on an interface called `tailscale…`, and the Wi-Fi's
/// home-network IPv4 address (`wifi_iface`). Never an unspecified or loopback address, never IPv6 on the Wi-Fi (a
/// global IPv6 address may be reachable from the internet), never another interface.
///
/// On Android it is [`plan_android`]: the home networks Android itself names Wi-Fi or Ethernet ([`android_links`]).
pub fn plan(ifaces: &[Iface], port: u16) -> Vec<Listen> {
    #[cfg(target_os = "android")]
    return plan_android(ifaces, port, &android_links());
    #[cfg(not(target_os = "android"))]
    plan_on(ifaces, port, &wifi_iface())
}

/// One network Android names Wi-Fi or Ethernet (never mobile data, never a VPN's tunnel): its interface and IPv4
/// addresses, as `NetworkRule.lanLinks` (android/java) gives them.
#[derive(Clone, Debug, PartialEq)]
pub struct LanLink {
    pub iface: String,
    pub addrs: Vec<Ipv4Addr>,
}

/// `NetworkRule.lanLinks`'s answer read: one line per network, the interface's name, a tab, its IPv4 addresses
/// separated by spaces. Lines without a name or an address are left out; nothing readable gives no link.
pub fn parse_lan_links(text: &str) -> Vec<LanLink> {
    text.lines()
        .filter_map(|line| {
            let (iface, addrs) = line.split_once('\t')?;
            let iface = iface.trim();
            let addrs: Vec<Ipv4Addr> = addrs.split_whitespace().filter_map(|a| a.parse().ok()).collect();
            (!iface.is_empty() && !addrs.is_empty()).then(|| LanLink { iface: iface.to_string(), addrs })
        })
        .collect()
}

/// The home networks Android names now (`PocketBase.lanLinks` over the bridge). Empty when Android can't say: then
/// nothing listens (closed, never a guess by the interface's name).
#[cfg(target_os = "android")]
pub fn android_links() -> Vec<LanLink> {
    match crate::platform::android::strings("lanLinks", &[]) {
        Ok(text) => parse_lan_links(&text),
        Err(e) => {
            eprintln!("web: Android didn't name its networks: {e}");
            Vec::new()
        }
    }
}

/// Android's plan: the home-network IPv4 addresses of the networks Android itself names Wi-Fi or Ethernet (`links`,
/// from `ConnectivityManager`'s transports: never mobile data, never a VPN's tunnel), each address also on that
/// interface now (`getifaddrs`), every browser pairing with the code (`lan`). The Tailscale app's daemon has no socket
/// an app can ask (`whois`), so nobody is let in as the owner's device and nothing listens on its tunnel.
///
/// An interface's name alone never counts: carriers hand out private and 100.64/10 addresses too, and vendors name
/// their interfaces as they like. No link named by Android, nothing listens.
pub fn plan_android(ifaces: &[Iface], port: u16, links: &[LanLink]) -> Vec<Listen> {
    let usable = |a: IpAddr| a.is_ipv4() && !a.is_unspecified() && !a.is_loopback() && is_home(a);
    let mut out: Vec<Listen> = Vec::new();
    for i in ifaces {
        let IpAddr::V4(v4) = i.addr else { continue };
        let named = links.iter().any(|l| l.iface == i.name && l.addrs.contains(&v4));
        if !named || !usable(i.addr) {
            continue;
        }
        let l = Listen { addr: SocketAddr::new(i.addr, port), iface: i.name.clone(), index: i.index, lan: true };
        if !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

/// `plan` with the Wi-Fi interface's name given (tests).
pub fn plan_on(ifaces: &[Iface], port: u16, wifi: &str) -> Vec<Listen> {
    let mut out: Vec<Listen> = Vec::new();
    for i in ifaces {
        if i.addr.is_unspecified() || i.addr.is_loopback() {
            continue;
        }
        // A CGNAT address handed out by a phone hotspot on wlan0 is in Tailscale's range: it counts as the Wi-Fi's.
        let tailnet = i.name.starts_with("tailscale") && is_tailnet(i.addr);
        let lan = !wifi.is_empty() && i.name == wifi && i.addr.is_ipv4() && is_home(i.addr);
        if !tailnet && !lan {
            continue;
        }
        let l = Listen { addr: SocketAddr::new(i.addr, port), iface: i.name.clone(), index: i.index, lan };
        if !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

/// The name the Pocket has on the Wi-Fi by mDNS ("sm8250.local"), when avahi-daemon runs: from its process title
/// (`avahi-daemon: running [SM8250.local]`), which carries the name it really got (`-2` after a clash). When
/// avahi-daemon runs with `--no-proc-title` (as on BaseOS), falls back to the system hostname (`<host>.local`).
pub fn mdns_name() -> Option<String> {
    mdns_name_under(Path::new("/"))
}

/// Pure, testable core of [`mdns_name`] rooted at `root`.
pub fn mdns_name_under(root: &Path) -> Option<String> {
    let mut no_proc_title = false;
    for e in std::fs::read_dir(root.join("proc")).ok()?.flatten() {
        let name = e.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(comm) = std::fs::read_to_string(e.path().join("comm")) else { continue };
        if comm.trim() != "avahi-daemon" {
            continue;
        }
        let Ok(cmd) = std::fs::read(e.path().join("cmdline")) else { continue };
        if let Some(n) = mdns_from_title(&String::from_utf8_lossy(&cmd)) {
            return Some(n);
        }
        if cmd.split(|&b| b == 0).any(|arg| arg == b"--no-proc-title") {
            no_proc_title = true;
        }
    }
    if no_proc_title {
        for rel in ["proc/sys/kernel/hostname", "run/hostname"] {
            if let Ok(raw) = std::fs::read_to_string(root.join(rel)) {
                let host = raw.trim().to_ascii_lowercase();
                if !host.is_empty()
                    && host.len() <= 63
                    && !host.starts_with('-')
                    && !host.ends_with('-')
                    && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return Some(format!("{host}.local"));
                }
            }
        }
    }
    None
}

/// "avahi-daemon: running [SM8250.local]" → "sm8250.local"; None while it is still registering or for anything else.
pub fn mdns_from_title(title: &str) -> Option<String> {
    let rest = title.trim_end_matches('\0').strip_prefix("avahi-daemon: running [")?;
    let name = rest.split(']').next()?.trim().to_ascii_lowercase();
    let ok = name.ends_with(".local") && name.len() > 6 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    ok.then_some(name)
}

/// `plan` for the Brick's own card (docs/TRIMUI-BRICK-MORE.md): when its tailscaled runs in userspace networking (the firmware has no
/// tunnel device, or the tunnel did not come up) there is no `tailscale0` to bind to, and tailscaled hands a connection to the node's
/// tailnet address on to 127.0.0.1 itself. Then the companion listens on 127.0.0.1 for Tailscale (besides the Wi-Fi socket) and every
/// browser pairs with a code, because tailscaled's `whois` sees only the loopback peer. With a tunnel it is `plan` as on every device.
#[cfg(feature = "brick")]
pub fn plan_userspace(ifaces: &[Iface], port: u16) -> Vec<Listen> {
    let mut plan = plan(ifaces, port);
    if plan.iter().all(|l| l.lan) {
        plan.insert(0, Listen { addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port), iface: String::new(), index: 0, lan: false });
    }
    plan
}

/// The plan for this device: `plan_userspace` where the card runs its own tailscaled (`remote::own_card`: the Brick's own
/// card, BaseOS), `plan` everywhere else.
#[cfg(feature = "brick")]
pub fn plan_here(ifaces: &[Iface], port: u16) -> Vec<Listen> {
    #[cfg(feature = "brick")]
    if crate::remote::own_card() {
        return plan_userspace(ifaces, port);
    }
    plan(ifaces, port)
}

/// Whether `l` is the loopback listener of `plan_userspace`: its connections come from tailscaled on this machine.
#[cfg(feature = "brick")]
pub fn is_userspace(l: &Listen) -> bool {
    l.iface.is_empty() && l.addr.ip().is_loopback()
}

/// Whether a connection from `peer` may be served on the Tailscale socket: only from a Tailscale address (a device on
/// the Wi-Fi that routes a packet for 100.x to the Pocket is refused even before the interface binding would drop it).
pub fn peer_allowed(peer: IpAddr) -> bool {
    is_tailnet(peer)
}

/// Whether a connection from `peer` may be served on `l`: a Tailscale address on the Tailscale socket, a home-network
/// address on the Wi-Fi socket (never one from the internet, should the router forward port 80 to the Pocket).
pub fn peer_allowed_on(l: &Listen, peer: IpAddr) -> bool {
    if l.lan {
        is_home(peer)
    } else {
        peer_allowed(peer)
    }
}

/// Whether the browser asked for one of the Pocket's own names or addresses (`host` as `Request::host` gives it).
/// Anything else is a page of another site that made its name point at the Pocket (DNS rebinding).
pub fn host_allowed(host: &str, names: &[String], listening: &[SocketAddr]) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = host.parse::<IpAddr>() {
        return listening.iter().any(|a| a.ip() == ip);
    }
    names.iter().any(|n| !n.is_empty() && n.trim_end_matches('.').eq_ignore_ascii_case(&host))
}

/// The machine's interfaces and their addresses (`getifaddrs`).
pub fn interfaces() -> Vec<Iface> {
    let mut out = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `head` with a list we only read and then free with freeifaddrs.
    unsafe {
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut cur = head;
        while !cur.is_null() {
            let ifa = &*cur;
            cur = ifa.ifa_next;
            if ifa.ifa_addr.is_null() || ifa.ifa_name.is_null() {
                continue;
            }
            let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
            let addr = match (*ifa.ifa_addr).sa_family as i32 {
                libc::AF_INET => {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    IpAddr::V4(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)))
                }
                libc::AF_INET6 => {
                    let sin6 = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                    IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.s6_addr))
                }
                _ => continue,
            };
            // SAFETY: if_nametoindex reads the NUL-terminated name getifaddrs gave.
            let index = libc::if_nametoindex(ifa.ifa_name);
            out.push(Iface { name, addr, index });
        }
        libc::freeifaddrs(head);
    }
    out
}

/// A listening socket on `l.addr`, tied to `l.iface` so that nothing arriving on another interface reaches it.
#[cfg(target_os = "linux")]
#[cfg(not(feature = "brick"))]
pub fn bind(l: &Listen) -> std::io::Result<TcpListener> {
    use std::os::fd::FromRawFd;
    let family = if l.addr.is_ipv4() { libc::AF_INET } else { libc::AF_INET6 };
    // SAFETY: plain socket calls on a descriptor this function owns until it is handed to TcpListener (or closed).
    unsafe {
        let fd = libc::socket(family, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let fail = |fd: i32| {
            let e = std::io::Error::last_os_error();
            libc::close(fd);
            Err(e)
        };
        let one: libc::c_int = 1;
        let opt = |level, name, v: &libc::c_int| libc::setsockopt(fd, level, name, v as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
        if opt(libc::SOL_SOCKET, libc::SO_REUSEADDR, &one) != 0 {
            return fail(fd);
        }
        if family == libc::AF_INET6 && opt(libc::IPPROTO_IPV6, libc::IPV6_V6ONLY, &one) != 0 {
            return fail(fd);
        }
        let dev = std::ffi::CString::new(l.iface.as_bytes()).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        if libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_BINDTODEVICE, dev.as_ptr() as *const libc::c_void, dev.as_bytes_with_nul().len() as libc::socklen_t) != 0 {
            return fail(fd);
        }
        let rc = match l.addr {
            SocketAddr::V4(a) => {
                let mut sin: libc::sockaddr_in = std::mem::zeroed();
                sin.sin_family = libc::AF_INET as libc::sa_family_t;
                sin.sin_port = a.port().to_be();
                sin.sin_addr.s_addr = u32::from(*a.ip()).to_be();
                libc::bind(fd, &sin as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t)
            }
            SocketAddr::V6(a) => {
                let mut sin6: libc::sockaddr_in6 = std::mem::zeroed();
                sin6.sin6_family = libc::AF_INET6 as libc::sa_family_t;
                sin6.sin6_port = a.port().to_be();
                sin6.sin6_addr.s6_addr = a.ip().octets();
                libc::bind(fd, &sin6 as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t)
            }
        };
        if rc != 0 || libc::listen(fd, 16) != 0 {
            return fail(fd);
        }
        Ok(TcpListener::from_raw_fd(fd))
    }
}

#[cfg(feature = "brick")]
pub fn bind(l: &Listen) -> std::io::Result<TcpListener> {
    use std::os::fd::FromRawFd;
    let family = if l.addr.is_ipv4() { libc::AF_INET } else { libc::AF_INET6 };
    // SAFETY: plain socket calls on a descriptor this function owns until it is handed to TcpListener (or closed).
    unsafe {
        let fd = libc::socket(family, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let fail = |fd: i32| {
            let e = std::io::Error::last_os_error();
            libc::close(fd);
            Err(e)
        };
        let one: libc::c_int = 1;
        let opt = |level, name, v: &libc::c_int| libc::setsockopt(fd, level, name, v as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
        if opt(libc::SOL_SOCKET, libc::SO_REUSEADDR, &one) != 0 {
            return fail(fd);
        }
        if family == libc::AF_INET6 && opt(libc::IPPROTO_IPV6, libc::IPV6_V6ONLY, &one) != 0 {
            return fail(fd);
        }
        let dev = std::ffi::CString::new(l.iface.as_bytes()).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        if !l.iface.is_empty()
            && libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_BINDTODEVICE, dev.as_ptr() as *const libc::c_void, dev.as_bytes_with_nul().len() as libc::socklen_t) != 0 {
            return fail(fd);
        }
        let rc = match l.addr {
            SocketAddr::V4(a) => {
                let mut sin: libc::sockaddr_in = std::mem::zeroed();
                sin.sin_family = libc::AF_INET as libc::sa_family_t;
                sin.sin_port = a.port().to_be();
                sin.sin_addr.s_addr = u32::from(*a.ip()).to_be();
                libc::bind(fd, &sin as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t)
            }
            SocketAddr::V6(a) => {
                let mut sin6: libc::sockaddr_in6 = std::mem::zeroed();
                sin6.sin6_family = libc::AF_INET6 as libc::sa_family_t;
                sin6.sin6_port = a.port().to_be();
                sin6.sin6_addr.s6_addr = a.ip().octets();
                libc::bind(fd, &sin6 as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t)
            }
        };
        if rc != 0 || libc::listen(fd, 16) != 0 {
            return fail(fd);
        }
        Ok(TcpListener::from_raw_fd(fd))
    }
}

/// Elsewhere (Android, whose apps can't tie a socket to an interface; a desktop, for development) the address alone.
/// Every connection is still checked against the plan's kind of address (`peer_allowed_on`).
#[cfg(not(target_os = "linux"))]
pub fn bind(l: &Listen) -> std::io::Result<TcpListener> {
    TcpListener::bind(l.addr)
}

// --- tailscaled's LocalAPI ----------------------------------------------------------------------------------------

/// This node as tailscaled describes it (`/localapi/v0/status?peers=false`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SelfNode {
    /// The owner's user id; 0 when unknown.
    pub user_id: i64,
    /// The owner's login ("alex@example.com").
    pub login: String,
    /// A tagged node belongs to no user: nobody is its owner, so only pairing gets in.
    pub tagged: bool,
    pub hostname: String,
    /// The MagicDNS name without the trailing dot ("pocket.tail1234.ts.net").
    pub dns_name: String,
    /// The node's own tailnet addresses (`TailscaleIPs`): a browser may name the Pocket by them.
    #[cfg(feature = "brick")]
    pub addrs: Vec<IpAddr>,
}

impl SelfNode {
    pub fn parse(json: &str) -> Option<SelfNode> {
        let v: serde_json::Value = serde_json::from_str(json).ok()?;
        let s = v.get("Self")?;
        let user_id = s.get("UserID").and_then(|u| u.as_i64()).unwrap_or(0);
        let login = v
            .get("User")
            .and_then(|u| u.get(user_id.to_string()))
            .and_then(|u| u.get("LoginName"))
            .and_then(|l| l.as_str())
            .unwrap_or_default()
            .to_string();
        Some(SelfNode {
            user_id,
            login,
            tagged: s.get("Tags").and_then(|t| t.as_array()).is_some_and(|t| !t.is_empty()),
            hostname: s.get("HostName").and_then(|h| h.as_str()).unwrap_or_default().to_string(),
            dns_name: s.get("DNSName").and_then(|h| h.as_str()).unwrap_or_default().trim_end_matches('.').to_string(),
            #[cfg(feature = "brick")]
            addrs: s
                .get("TailscaleIPs")
                .and_then(|a| a.as_array())
                .map(|a| a.iter().filter_map(|i| i.as_str()?.parse::<IpAddr>().ok()).filter(|i| is_tailnet(*i)).collect())
                .unwrap_or_default(),
        })
    }

    /// The names a browser may use for the Pocket: the host name, the first part of the MagicDNS name, the full name.
    pub fn names(&self) -> Vec<String> {
        let mut out = vec![self.hostname.to_ascii_lowercase(), self.dns_name.to_ascii_lowercase()];
        if let Some(first) = self.dns_name.split('.').next() {
            out.push(first.to_ascii_lowercase());
        }
        let mut seen = Vec::new();
        out.retain(|n| !n.is_empty() && !seen.contains(n) && {
            seen.push(n.clone());
            true
        });
        out
    }
}

/// Who is at the other end of a tailnet connection (`/localapi/v0/whois`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Whois {
    pub user_id: i64,
    pub login: String,
    /// The peer device's name ("alexs-iphone").
    pub device: String,
    /// The node's stable id, for its CSRF token.
    pub node: String,
    pub tagged: bool,
}

impl Whois {
    pub fn parse(json: &str) -> Option<Whois> {
        let v: serde_json::Value = serde_json::from_str(json).ok()?;
        let node = v.get("Node")?;
        let profile = v.get("UserProfile");
        let user_id = node.get("User").and_then(|u| u.as_i64()).or_else(|| profile.and_then(|p| p.get("ID")).and_then(|i| i.as_i64())).unwrap_or(0);
        let name = node.get("ComputedName").or_else(|| node.get("Name")).and_then(|n| n.as_str()).unwrap_or_default();
        Some(Whois {
            user_id,
            login: profile.and_then(|p| p.get("LoginName")).and_then(|l| l.as_str()).unwrap_or_default().to_string(),
            device: name.split('.').next().unwrap_or_default().to_string(),
            node: node.get("StableID").and_then(|s| s.as_str()).map(str::to_string).or_else(|| node.get("ID").map(|i| i.to_string())).unwrap_or_default(),
            tagged: node.get("Tags").and_then(|t| t.as_array()).is_some_and(|t| !t.is_empty()),
        })
    }
}

/// The owner's own devices get in: same user as this node, neither of them tagged, a known user.
pub fn owner_allows(me: &SelfNode, peer: &Whois) -> bool {
    !me.tagged && !peer.tagged && me.user_id != 0 && peer.user_id == me.user_id && !peer.node.is_empty()
}

/// tailscaled's LocalAPI over its Unix socket. HTTP/1.0, so the answer comes whole and the connection closes; every
/// call is bounded by two seconds.
#[derive(Clone, Debug)]
pub struct LocalApi {
    pub socket: PathBuf,
}

#[cfg(not(feature = "brick"))]
impl Default for LocalApi {
    fn default() -> Self {
        LocalApi { socket: PathBuf::from(TAILSCALED_SOCKET) }
    }
}

#[cfg(feature = "brick")]
impl Default for LocalApi {
    fn default() -> Self {
        // The Brick's card keeps tailscaled's socket in its own run folder (`POCKETUI_TAILSCALED_SOCKET`, set by its start script).
        LocalApi { socket: std::env::var_os("POCKETUI_TAILSCALED_SOCKET").filter(|v| !v.is_empty()).map_or_else(|| PathBuf::from(TAILSCALED_SOCKET), PathBuf::from) }
    }
}

/// Answers of more than this are not tailscaled's.
const LOCALAPI_MAX: u64 = 2 << 20;

impl LocalApi {
    pub fn get(&self, path: &str) -> Result<String, String> {
        get_unix(&self.socket, path)
    }

    pub fn self_node(&self) -> Result<SelfNode, String> {
        SelfNode::parse(&self.get("/localapi/v0/status?peers=false")?).ok_or_else(|| "tailscaled: no status".into())
    }

    pub fn whois(&self, peer: SocketAddr) -> Result<Whois, String> {
        let addr = match peer {
            SocketAddr::V4(a) => format!("{}:{}", a.ip(), a.port()),
            SocketAddr::V6(a) => format!("%5B{}%5D:{}", a.ip(), a.port()),
        };
        Whois::parse(&self.get(&format!("/localapi/v0/whois?addr={}", addr.replace(':', "%3A")))?).ok_or_else(|| "tailscaled: unknown peer".into())
    }
}

#[cfg(unix)]
fn get_unix(socket: &Path, path: &str) -> Result<String, String> {
    let mut s = std::os::unix::net::UnixStream::connect(socket).map_err(|e| format!("tailscaled: {e}"))?;
    let limit = Some(Duration::from_secs(2));
    let _ = s.set_read_timeout(limit);
    let _ = s.set_write_timeout(limit);
    // tailscaled refuses LocalAPI requests that carry an Origin or Referer, and checks the Host.
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: local-tailscaled.sock\r\n\r\n").as_bytes()).map_err(|e| format!("tailscaled: {e}"))?;
    let mut raw = Vec::new();
    s.take(LOCALAPI_MAX).read_to_end(&mut raw).map_err(|e| format!("tailscaled: {e}"))?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").ok_or("tailscaled: no answer")?;
    let status = head.split_whitespace().nth(1).unwrap_or("");
    if status != "200" {
        return Err(format!("tailscaled: {status}"));
    }
    Ok(body.to_string())
}

#[cfg(test)]
mod mdns_tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn mdns_name_supports_no_proc_title_and_passes_host_allowed() {
        let root = TestDir::new("mdns-no-proc-title");
        std::fs::create_dir_all(root.join("proc/42")).unwrap();
        std::fs::write(root.join("proc/42/comm"), "avahi-daemon\n").unwrap();
        std::fs::write(
            root.join("proc/42/cmdline"),
            b"/usr/sbin/avahi-daemon\0--daemonize\0--no-drop-root\0--no-proc-title\0",
        )
        .unwrap();
        assert_eq!(mdns_name_under(&root), None, "no hostname file yet");

        std::fs::create_dir_all(root.join("proc/sys/kernel")).unwrap();
        std::fs::write(root.join("proc/sys/kernel/hostname"), "RG35XXPlus\n").unwrap();
        let name = mdns_name_under(&root).expect("fallback to kernel hostname");
        assert_eq!(name, "rg35xxplus.local");
        assert!(
            host_allowed("rg35xxplus.local", std::slice::from_ref(&name), &[]),
            "browser Host header for .local must be accepted instead of HTTP 421"
        );
        assert!(!host_allowed("evil.example", std::slice::from_ref(&name), &[]));

        // Fallback to /run/hostname when /proc/sys/kernel/hostname is absent or invalid.
        std::fs::remove_file(root.join("proc/sys/kernel/hostname")).unwrap();
        std::fs::create_dir_all(root.join("run")).unwrap();
        std::fs::write(root.join("run/hostname"), "pocket-rg40xxv\n").unwrap();
        assert_eq!(mdns_name_under(&root).as_deref(), Some("pocket-rg40xxv.local"));

        // Process title (e.g. clash suffix -2.local) still wins over --no-proc-title fallback.
        std::fs::create_dir_all(root.join("proc/99")).unwrap();
        std::fs::write(root.join("proc/99/comm"), "avahi-daemon\n").unwrap();
        std::fs::write(root.join("proc/99/cmdline"), b"avahi-daemon: running [SM8250-2.local]\0").unwrap();
        assert_eq!(mdns_name_under(&root).as_deref(), Some("sm8250-2.local"));
    }
}
