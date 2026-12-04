# Wi-Fi + mobile data: how XDM combines networks

## What is implemented
- **Detection.** macOS reads hardware port names (`networksetup -listallhardwareports`): "Wi-Fi" → Wi-Fi; "iPhone USB", "iPad USB", Android/RNDIS/Bluetooth PAN → mobile; Ethernet/LAN/Thunderbolt → Ethernet. Linux uses `/sys/class/net` (wireless dir, `rndis_host`/`cdc_ether`/`ipheth`/`qmi_wwan` drivers, `wwan*`). Windows uses `Get-NetAdapter` descriptions.
- **Binding.** Each interface gets its own HTTP client bound to it: `IP_BOUND_IF` on macOS, `SO_BINDTODEVICE` on Linux (reqwest `interface()`), and source-address binding on Windows.
- **Hybrid bonding = multi-path range downloading.** Each file is split into segments; workers are spread round-robin over the interfaces, and free workers split the largest remaining segment. A faster path therefore finishes more segments, and the speed adds up for real. Bytes are counted per interface as they arrive, so the speeds and data-use figures you see are measured, not estimated.
- **Failover.** After 3 consecutive failures an interface is skipped for 30 s and its segment is picked up by another path.
- **Mobile data limit.** Once this month's mobile bytes reach the limit, mobile workers stop taking new segments.

## Limits
- Bandwidth adds up only when the server supports HTTP byte ranges, which most file servers and CDNs do. For other servers, or for HLS/DASH streams handled by FFmpeg, one path is used.
- A phone hotspot joined over Wi-Fi *is* the Wi-Fi interface. Real mobile data needs USB tethering (or a second Wi-Fi adapter).
- macOS may route traffic back over the default interface when a bound interface has no route. The latency probe marks such interfaces unhealthy.

## Optional: remote bonding relay (not included)
Combining arbitrary single-connection traffic (MPTCP-style) needs a server you control. The device opens one tunnel per interface (for example WireGuard or QUIC); the relay fetches the file and spreads it across the tunnels; the client puts it back together. This is a separate, paid piece of infrastructure, so it isn't shipped here, and the app shows "Bonding relay: Not configured". Multipath TCP would also need server-side support (Linux ≥ 5.6 `net.mptcp.enabled=1`), and macOS only exposes it to apps through Network.framework's `multipathServiceType`.
