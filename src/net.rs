//! Network interfaces: detection (Wi-Fi, Ethernet, mobile/USB tethering), per-interface
//! HTTP clients bound to that interface, live throughput, latency, health and failover.

use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const USER_AGENT: &str = concat!("XDM/", env!("CARGO_PKG_VERSION"), " (Extreme Download Manager; desktop download manager)");

#[derive(Serialize, Clone, Debug)]
pub struct NetIface {
    pub name: String,
    pub display: String,
    /// wifi | ethernet | mobile | other
    pub kind: String,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub is_default: bool,
    pub latency_ms: Option<u32>,
    pub healthy: bool,
    pub speed_bps: f64,
    pub total_bytes: u64,
}

#[derive(Default)]
pub struct Counter {
    total: AtomicU64,
    last_total: AtomicU64,
}

#[derive(Default)]
struct IfaceHealth {
    latency_ms: Option<u32>,
    healthy: bool,
    failures: u32,
    down_until: Option<Instant>,
}

/// A client tied to one network path.
#[derive(Clone)]
pub struct Path {
    pub iface: String,
    pub kind: String,
    pub client: reqwest::Client,
}

pub struct NetManager {
    counters: Mutex<HashMap<String, Arc<Counter>>>,
    speeds: Mutex<HashMap<String, f64>>,
    health: Mutex<HashMap<String, IfaceHealth>>,
    cache: Mutex<(Option<Instant>, Vec<NetIface>)>,
    clients: Mutex<HashMap<String, reqwest::Client>>,
    last_sample: Mutex<Instant>,
}

impl Default for NetManager {
    fn default() -> Self {
        NetManager {
            counters: Default::default(),
            speeds: Default::default(),
            health: Default::default(),
            cache: Mutex::new((None, vec![])),
            clients: Default::default(),
            last_sample: Mutex::new(Instant::now()),
        }
    }
}

pub fn build_client(iface: Option<&str>) -> reqwest::Client {
    let mut b = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(crate::engine::STALL_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::limited(10))
        .tcp_keepalive(Duration::from_secs(30));
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "android", target_os = "ios"))]
    if let Some(i) = iface {
        b = b.interface(i);
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android", target_os = "ios")))]
    if let Some(i) = iface {
        // Windows: bind the source address of that adapter.
        if let Some(ip) = list_raw().into_iter().find(|r| r.0 == i).and_then(|r| r.1.first().cloned()) {
            if let Ok(addr) = ip.parse() {
                b = b.local_address(Some(addr));
            }
        }
    }
    b.build().expect("http client")
}

/// (name, ipv4s, ipv6s) for interfaces that are up, not loopback.
fn list_raw() -> Vec<(String, Vec<String>, Vec<String>)> {
    let mut map: HashMap<String, (Vec<String>, Vec<String>)> = HashMap::new();
    if let Ok(ifs) = if_addrs::get_if_addrs() {
        for i in ifs {
            if i.is_loopback() {
                continue;
            }
            let e = map.entry(i.name.clone()).or_default();
            match i.ip() {
                std::net::IpAddr::V4(v4) => {
                    if !v4.is_link_local() {
                        e.0.push(v4.to_string())
                    }
                }
                std::net::IpAddr::V6(v6) => {
                    if (v6.segments()[0] & 0xffc0) != 0xfe80 {
                        e.1.push(v6.to_string())
                    }
                }
            }
        }
    }
    let mut v: Vec<_> = map
        .into_iter()
        .filter(|(_, (a, b))| !a.is_empty() || !b.is_empty())
        .map(|(n, (a, b))| (n, a, b))
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn run(cmd: &str, args: &[&str]) -> String {
    std::process::Command::new(cmd)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// Map device name → (display name, kind) using the platform's own description.
fn classify_all() -> HashMap<String, (String, String)> {
    let mut out = HashMap::new();
    #[cfg(target_os = "macos")]
    {
        let txt = run("/usr/sbin/networksetup", &["-listallhardwareports"]);
        let mut port = String::new();
        for line in txt.lines() {
            if let Some(p) = line.strip_prefix("Hardware Port: ") {
                port = p.trim().to_string();
            } else if let Some(d) = line.strip_prefix("Device: ") {
                let dev = d.trim().to_string();
                let l = port.to_ascii_lowercase();
                let kind = if l.contains("wi-fi") || l.contains("airport") {
                    "wifi"
                } else if l.contains("iphone") || l.contains("ipad") || l.contains("android") || l.contains("rndis") || l.contains("modem") || l.contains("bluetooth pan") || l.contains("mobile") || l.contains("cellular") {
                    "mobile"
                } else if l.contains("ethernet") || l.contains("lan") || l.contains("thunderbolt") || l.contains("usb 10/100") {
                    "ethernet"
                } else {
                    "other"
                };
                out.insert(dev, (port.clone(), kind.to_string()));
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                let p = e.path();
                let driver = std::fs::read_link(p.join("device/driver"))
                    .ok()
                    .and_then(|l| l.file_name().map(|f| f.to_string_lossy().to_string()))
                    .unwrap_or_default();
                let kind = if p.join("wireless").exists() || p.join("phy80211").exists() {
                    "wifi"
                } else if n.starts_with("wwan") || n.starts_with("usb") || ["rndis_host", "cdc_ether", "ipheth", "cdc_ncm", "cdc_mbim", "qmi_wwan"].contains(&driver.as_str()) {
                    "mobile"
                } else if n.starts_with("eth") || n.starts_with("en") {
                    "ethernet"
                } else {
                    "other"
                };
                let display = match kind {
                    "wifi" => "Wi-Fi",
                    "mobile" => "Mobile (USB tethering)",
                    "ethernet" => "Ethernet",
                    _ => "Network",
                };
                out.insert(n, (display.to_string(), kind.to_string()));
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        let txt = run("powershell", &["-NoProfile", "-Command", "Get-NetAdapter | Select-Object -Property Name,InterfaceDescription | ConvertTo-Csv -NoTypeInformation"]);
        for line in txt.lines().skip(1) {
            let parts: Vec<String> = line.split("\",\"").map(|s| s.trim_matches('"').to_string()).collect();
            if parts.len() >= 2 {
                let d = parts[1].to_ascii_lowercase();
                let kind = if d.contains("wireless") || d.contains("wi-fi") || d.contains("wlan") || d.contains("802.11") {
                    "wifi"
                } else if d.contains("remote ndis") || d.contains("mobile") || d.contains("cellular") || d.contains("wwan") || d.contains("apple mobile") {
                    "mobile"
                } else {
                    "ethernet"
                };
                out.insert(parts[0].clone(), (parts[0].clone(), kind.to_string()));
            }
        }
    }
    out
}

fn default_iface() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let txt = run("/sbin/route", &["-n", "get", "default"]);
        for l in txt.lines() {
            if let Some(i) = l.trim().strip_prefix("interface: ") {
                return Some(i.trim().to_string());
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(t) = std::fs::read_to_string("/proc/net/route") {
            for l in t.lines().skip(1) {
                let f: Vec<&str> = l.split_whitespace().collect();
                if f.len() > 2 && f[1] == "00000000" {
                    return Some(f[0].to_string());
                }
            }
        }
    }
    None
}

impl NetManager {
    pub fn interfaces(&self, refresh: bool) -> Vec<NetIface> {
        {
            let c = self.cache.lock().unwrap();
            if !refresh {
                if let Some(t) = c.0 {
                    if t.elapsed() < Duration::from_secs(10) {
                        return self.decorate(c.1.clone());
                    }
                }
            }
        }
        let classes = classify_all();
        let def = default_iface();
        let mut list = vec![];
        for (name, v4, v6) in list_raw() {
            // Skip virtual tunnels/bridges that never carry independent traffic.
            if name.starts_with("utun") || name.starts_with("awdl") || name.starts_with("llw") || name.starts_with("bridge") || name.starts_with("anpi") || name.starts_with("ap") || name.starts_with("docker") || name.starts_with("veth") || name.starts_with("vmnet") || name.starts_with("gif") || name.starts_with("stf") {
                continue;
            }
            if v4.is_empty() {
                continue;
            }
            let (display, kind) = classes.get(&name).cloned().unwrap_or_else(|| (name.clone(), "other".to_string()));
            list.push(NetIface {
                is_default: def.as_deref() == Some(name.as_str()),
                display,
                kind,
                ipv4: v4,
                ipv6: v6,
                name,
                latency_ms: None,
                healthy: true,
                speed_bps: 0.0,
                total_bytes: 0,
            });
        }
        list.sort_by_key(|i| (!i.is_default, i.name.clone()));
        *self.cache.lock().unwrap() = (Some(Instant::now()), list.clone());
        self.decorate(list)
    }

    fn decorate(&self, mut list: Vec<NetIface>) -> Vec<NetIface> {
        let speeds = self.speeds.lock().unwrap();
        let counters = self.counters.lock().unwrap();
        let health = self.health.lock().unwrap();
        for i in list.iter_mut() {
            i.speed_bps = *speeds.get(&i.name).unwrap_or(&0.0);
            i.total_bytes = counters.get(&i.name).map(|c| c.total.load(Ordering::Relaxed)).unwrap_or(0);
            if let Some(h) = health.get(&i.name) {
                i.latency_ms = h.latency_ms;
                i.healthy = h.healthy && h.down_until.map(|t| Instant::now() >= t).unwrap_or(true);
            }
        }
        list
    }

    pub fn client_for(&self, iface: Option<&str>) -> reqwest::Client {
        let key = iface.unwrap_or("").to_string();
        let mut m = self.clients.lock().unwrap();
        m.entry(key).or_insert_with(|| build_client(iface)).clone()
    }

    /// The paths a download should use for a network mode. Errors carry a sentence for the person.
    pub fn paths_for_mode(&self, mode: &str, mobile_allowed: bool) -> Result<(Vec<Path>, Option<String>), String> {
        let ifs = self.interfaces(false);
        let usable = |i: &&NetIface| i.healthy;
        let pick = |kind: &str| -> Vec<Path> {
            ifs.iter()
                .filter(usable)
                .filter(|i| i.kind == kind)
                .map(|i| Path { iface: i.name.clone(), kind: i.kind.clone(), client: self.client_for(Some(&i.name)) })
                .collect()
        };
        let default_path = || -> Path {
            let d = ifs.iter().find(|i| i.is_default);
            Path {
                iface: d.map(|i| i.name.clone()).unwrap_or_else(|| "default".into()),
                kind: d.map(|i| i.kind.clone()).unwrap_or_else(|| "other".into()),
                client: self.client_for(None),
            }
        };
        match mode {
            "wifi" => {
                let p = pick("wifi");
                if p.is_empty() {
                    Err("Wi-Fi isn't connected. Connect to Wi-Fi or switch the network mode to Automatic.".into())
                } else {
                    Ok((p, None))
                }
            }
            "mobile" => {
                if !mobile_allowed {
                    return Err("The mobile data limit has been reached. Raise the limit in Network Acceleration or switch to Wi-Fi.".into());
                }
                let p = pick("mobile");
                if p.is_empty() {
                    Err("No mobile data connection was found. Connect your phone by USB (tethering) and try again.".into())
                } else {
                    Ok((p, None))
                }
            }
            "hybrid" => {
                let mut paths = vec![];
                for i in ifs.iter().filter(usable) {
                    if !matches!(i.kind.as_str(), "wifi" | "ethernet" | "mobile") {
                        continue;
                    }
                    if i.kind == "mobile" && !mobile_allowed {
                        continue;
                    }
                    paths.push(Path { iface: i.name.clone(), kind: i.kind.clone(), client: self.client_for(Some(&i.name)) });
                }
                if paths.len() >= 2 {
                    Ok((paths, None))
                } else {
                    let why = if !mobile_allowed { "the mobile data limit has been reached" } else { "only one network is connected" };
                    Ok((vec![default_path()], Some(format!("Hybrid bonding unavailable: {why}. Using one network instead."))))
                }
            }
            _ => Ok((vec![default_path()], None)),
        }
    }

    pub fn counter(&self, iface: &str) -> Arc<Counter> {
        self.counters.lock().unwrap().entry(iface.to_string()).or_default().clone()
    }

    pub fn add_bytes(&self, iface: &str, n: u64) {
        self.counter(iface).total.fetch_add(n, Ordering::Relaxed);
    }

    /// Called once a second: converts byte counters into real measured speeds.
    pub fn sample(&self) {
        let mut last = self.last_sample.lock().unwrap();
        let dt = last.elapsed().as_secs_f64().max(0.001);
        *last = Instant::now();
        let counters = self.counters.lock().unwrap();
        let mut speeds = self.speeds.lock().unwrap();
        for (name, c) in counters.iter() {
            let tot = c.total.load(Ordering::Relaxed);
            let prev = c.last_total.swap(tot, Ordering::Relaxed);
            let inst = (tot.saturating_sub(prev)) as f64 / dt;
            let s = speeds.entry(name.clone()).or_insert(0.0);
            *s = if *s == 0.0 { inst } else { *s * 0.6 + inst * 0.4 };
            if *s < 1.0 {
                *s = 0.0;
            }
        }
    }

    pub fn aggregate_speed(&self) -> f64 {
        self.speeds.lock().unwrap().values().sum()
    }

    pub fn report_failure(&self, iface: &str) {
        let mut h = self.health.lock().unwrap();
        let e = h.entry(iface.to_string()).or_insert_with(|| IfaceHealth { healthy: true, ..Default::default() });
        e.failures += 1;
        if e.failures >= 3 {
            e.healthy = false;
            e.down_until = Some(Instant::now() + Duration::from_secs(30));
            e.failures = 0;
        }
    }

    pub fn report_success(&self, iface: &str) {
        let mut h = self.health.lock().unwrap();
        let e = h.entry(iface.to_string()).or_insert_with(|| IfaceHealth { healthy: true, ..Default::default() });
        e.failures = 0;
        e.healthy = true;
        e.down_until = None;
    }

    pub fn is_down(&self, iface: &str) -> bool {
        self.health
            .lock()
            .unwrap()
            .get(iface)
            .and_then(|h| h.down_until)
            .map(|t| Instant::now() < t)
            .unwrap_or(false)
    }

    /// Measure TCP connect latency through each interface (real round trip).
    pub async fn probe_latency(&self) {
        let ifs = self.interfaces(true);
        let mut handles = vec![];
        for i in ifs {
            let name = i.name.clone();
            handles.push(tokio::task::spawn_blocking(move || (name.clone(), tcp_probe(&name))));
        }
        for h in handles {
            if let Ok((name, res)) = h.await {
                let mut map = self.health.lock().unwrap();
                let e = map.entry(name).or_insert_with(|| IfaceHealth { healthy: true, ..Default::default() });
                match res {
                    Some(ms) => {
                        e.latency_ms = Some(ms);
                        e.healthy = true;
                    }
                    None => {
                        e.latency_ms = None;
                        e.healthy = false;
                    }
                }
            }
        }
    }
}

/// Connect to a well-known anycast address through one interface; returns milliseconds.
fn tcp_probe(iface: &str) -> Option<u32> {
    use socket2::{Domain, Protocol, SockAddr, Socket, Type};
    let addr: std::net::SocketAddr = "1.1.1.1:443".parse().ok()?;
    let sock = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP)).ok()?;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let idx = nix_if_index(iface)?;
        sock.bind_device_by_index_v4(std::num::NonZeroU32::new(idx)).ok()?;
    }
    #[cfg(target_os = "linux")]
    {
        sock.bind_device(Some(iface.as_bytes())).ok()?;
    }
    #[cfg(target_os = "windows")]
    {
        let ip = list_raw().into_iter().find(|r| r.0 == iface).and_then(|r| r.1.first().cloned())?;
        let local: std::net::SocketAddr = format!("{ip}:0").parse().ok()?;
        sock.bind(&SockAddr::from(local)).ok()?;
    }
    let t = Instant::now();
    sock.connect_timeout(&SockAddr::from(addr), Duration::from_secs(3)).ok()?;
    Some(t.elapsed().as_millis().max(1) as u32)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn nix_if_index(name: &str) -> Option<u32> {
    let c = std::ffi::CString::new(name).ok()?;
    extern "C" {
        fn if_nametoindex(name: *const std::os::raw::c_char) -> u32;
    }
    let i = unsafe { if_nametoindex(c.as_ptr()) };
    if i == 0 {
        None
    } else {
        Some(i)
    }
}
