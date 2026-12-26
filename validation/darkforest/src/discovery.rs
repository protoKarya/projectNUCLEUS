use crate::net::send_jsonrpc_newline;

const DISCOVERY_TIMEOUT_MS: u64 = 3000;
const LIVENESS_TIMEOUT_MS: u64 = 2000;
const CAPABILITY_TIMEOUT_MS: u64 = 2000;

/// Primal endpoint resolved through discovery or fallback
#[derive(Debug, Clone)]
pub struct ResolvedPrimal {
    pub name: String,
    pub port: u16,
    pub source: DiscoverySource,
    pub capabilities: Vec<String>,
    pub live: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoverySource {
    /// Port discovered at runtime via biomeOS or Songbird
    Discovered,
    /// Port set explicitly via environment variable
    EnvOverride,
    /// Compiled default used as last resort
    CompiledDefault,
}

impl std::fmt::Display for DiscoverySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Discovered => write!(f, "discovered"),
            Self::EnvOverride => write!(f, "env"),
            Self::CompiledDefault => write!(f, "default"),
        }
    }
}

/// Resolve all known primals using the discovery cascade:
/// 1. Try biomeOS `primal.list` for runtime topology
/// 2. Fall back to env vars for each primal
/// 3. Last resort: compiled defaults from `nucleus-primals` shared registry
pub fn resolve_primals(host: &str) -> Vec<ResolvedPrimal> {
    let discovered = try_biomeos_discovery(host);
    if !discovered.is_empty() {
        return discovered;
    }

    nucleus_primals::PRIMALS
        .iter()
        .map(|def| {
            let (port, source) = std::env::var(def.env_key)
                .ok()
                .and_then(|v| v.parse().ok())
                .map_or((def.default_port, DiscoverySource::CompiledDefault), |p| {
                    (p, DiscoverySource::EnvOverride)
                });
            ResolvedPrimal {
                name: def.slug.to_string(),
                port,
                source,
                capabilities: Vec::new(),
                live: false,
            }
        })
        .collect()
}

/// Resolve a single primal's port via env var or compiled default.
pub fn port_for(primal: &str) -> u16 {
    nucleus_primals::lookup(primal).map_or(0, nucleus_primals::resolve_port)
}

/// Ask biomeOS for the live primal topology via `primal.list`.
///
/// Wave 20 canonical response: `{ "primals": [...], "count": N }`
/// Also accepts legacy raw-array form for backward compat.
fn try_biomeos_discovery(host: &str) -> Vec<ResolvedPrimal> {
    let biomeos_port = port_for("biomeos");

    let payload = r#"{"jsonrpc":"2.0","method":"primal.list","params":{},"id":1}"#;
    let Some(body) = send_jsonrpc_newline(host, biomeos_port, payload, DISCOVERY_TIMEOUT_MS) else {
        return Vec::new();
    };

    let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
        return Vec::new();
    };

    let Some(result) = value.get("result") else {
        return Vec::new();
    };

    // Canonical: { "primals": [...], "count": N } — prefer envelope, fall back to raw array
    let Some(primals) = result
        .get("primals")
        .and_then(|p| p.as_array())
        .or_else(|| result.as_array())
    else {
        return Vec::new();
    };

    primals
        .iter()
        .filter_map(|entry| {
            let name = entry.get("name")?.as_str()?;
            // Canonical entry: { "name", "socket", optional "port", "capabilities", "pid", "status", "version" }
            // biomeOS `primal.list` emits `socket`/`socket_path` URLs
            // (`tcp://host:port` or `unix://…`) instead of a bare `port` —
            // recover the port from the URL when the field is absent.
            let port = entry
                .get("port")
                .and_then(serde_json::Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .or_else(|| tcp_port_from_url(entry.get("socket_path")))
                .or_else(|| tcp_port_from_url(entry.get("socket")))?;
            let capabilities = entry
                .get("capabilities")
                .and_then(|c| c.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            Some(ResolvedPrimal {
                name: name.to_string(),
                port,
                source: DiscoverySource::Discovered,
                capabilities,
                live: true,
            })
        })
        .collect()
}

/// Extract the port from a `tcp://host:port` socket URL.
///
/// Returns `None` for unix sockets and malformed URLs — those endpoints have
/// no TCP door to probe.
fn tcp_port_from_url(value: Option<&serde_json::Value>) -> Option<u16> {
    let url = value?.as_str()?;
    let rest = url.strip_prefix("tcp://")?;
    let port_str = rest.rsplit(':').next()?;
    port_str.parse().ok()
}

/// Probe a single primal for liveness via JSON-RPC `health.liveness`
pub fn probe_liveness(host: &str, primal: &mut ResolvedPrimal) {
    let payload = r#"{"jsonrpc":"2.0","method":"health.liveness","params":{},"id":1}"#;
    if let Some(body) = send_jsonrpc_newline(host, primal.port, payload, LIVENESS_TIMEOUT_MS)
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&body)
    {
        primal.live = v.get("result").is_some();
    }
}

/// Query a primal's capabilities via JSON-RPC `capability.list`.
///
/// Wave 20 canonical response: `{ "capabilities": [...], "count": N, "primal": "name" }`
/// Also accepts legacy `{ "methods": [...] }` or raw array for backward compat.
pub fn probe_capabilities(host: &str, primal: &mut ResolvedPrimal) {
    let payload = r#"{"jsonrpc":"2.0","method":"capability.list","params":{},"id":1}"#;
    if let Some(body) = send_jsonrpc_newline(host, primal.port, payload, CAPABILITY_TIMEOUT_MS)
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&body)
        && let Some(result) = v.get("result")
    {
        // Canonical: { "capabilities": [...] } — fall back to "methods" or raw array
        let methods = result
            .get("capabilities")
            .or_else(|| result.get("methods"))
            .and_then(|m| m.as_array())
            .or_else(|| result.as_array());

        if let Some(arr) = methods {
            primal.capabilities = arr
                .iter()
                .filter_map(|m| m.as_str().map(String::from))
                .collect();
        }
    }
}

/// Find primals that advertise a specific capability
pub fn by_capability<'a>(
    primals: &'a [ResolvedPrimal],
    capability: &str,
) -> Vec<&'a ResolvedPrimal> {
    primals
        .iter()
        .filter(|p| p.capabilities.iter().any(|c| c == capability))
        .collect()
}

/// Capability tokens that identify a crypto provider (family match).
///
/// The mesh advertises specific crypto capabilities (`onion.encrypt`,
/// `btsp.negotiate`, …) rather than a generic `crypto`, so an exact-match
/// query misses the real providers. Kept specific enough to avoid matching
/// non-crypto capabilities (shading, compute, discovery, …).
const CRYPTO_CAPABILITY_TOKENS: &[&str] = &[
    "crypto",
    "encrypt",
    "decrypt",
    "cipher",
    "aead",
    "chacha",
    "btsp",
    "tls",
    "hmac",
    "signature",
    "keystore",
    "pki",
];

/// Primals advertising any crypto-family capability.
pub fn crypto_providers(primals: &[ResolvedPrimal]) -> Vec<&ResolvedPrimal> {
    primals
        .iter()
        .filter(|p| {
            p.capabilities.iter().any(|c| {
                let cl = c.to_lowercase();
                CRYPTO_CAPABILITY_TOKENS.iter().any(|t| cl.contains(t))
            })
        })
        .collect()
}

// ============================================================================
// Tower Atomic topology (IPC-aware)
// ============================================================================

/// Transport a primal is reachable through in the Tower Atomic mesh.
///
/// Tower Atomic is IPC-first: most primals expose a `unix://` door registered
/// in biomeOS `primal.list`, and only a subset also open a `tcp://` door. A
/// TCP-only validator sees a fraction of the real topology; `Transport`
/// records *how* each primal is linked so tower linkage can be reported
/// honestly instead of silently dropping every IPC-only primal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Reachable over a TCP door (`tcp://host:port`).
    Tcp,
    /// Reachable over the Tower Atomic IPC door (`unix://…` / named pipe).
    Ipc,
    /// Endpoint present but neither TCP nor a recognised IPC URL.
    Unknown,
}

impl std::fmt::Display for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tcp => write!(f, "tcp"),
            Self::Ipc => write!(f, "ipc"),
            Self::Unknown => write!(f, "unknown"),
        }
    }
}

/// A primal as linked into the Tower Atomic mesh, with transport + liveness.
#[derive(Debug, Clone)]
pub struct TowerPrimal {
    pub name: String,
    pub transport: Transport,
    /// TCP port when `transport == Tcp`, else 0.
    pub port: u16,
    /// Raw socket URL from biomeOS (`tcp://…` / `unix://…`), if any.
    pub socket_path: Option<String>,
    /// biomeOS lifecycle status (`running` / `unreachable`), if reported.
    pub biomeos_status: Option<String>,
    /// Whether biomeOS reports the primal as running.
    pub live: bool,
}

impl TowerPrimal {
    /// True when the primal has any Tower Atomic door (TCP or IPC).
    pub fn linked(&self) -> bool {
        !matches!(self.transport, Transport::Unknown)
    }
}

/// Resolve the full Tower Atomic topology (TCP *and* IPC primals).
///
/// Unlike [`resolve_primals`] — which keeps only the TCP-probeable subset for
/// port-based probing — this returns every primal biomeOS `primal.list`
/// reports, tagged with its transport, so validator checks can report true
/// tower linkage. Deduplicates by name, preferring a TCP door when a primal
/// exposes both. Falls back to the compiled registry when biomeOS is offline.
pub fn resolve_tower_topology(host: &str) -> Vec<TowerPrimal> {
    if let Some(topology) = try_tower_discovery(host) {
        return topology;
    }
    nucleus_primals::PRIMALS
        .iter()
        .map(|def| {
            let port = std::env::var(def.env_key)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(def.default_port);
            TowerPrimal {
                name: def.slug.to_string(),
                transport: Transport::Tcp,
                port,
                socket_path: None,
                biomeos_status: None,
                live: false,
            }
        })
        .collect()
}

/// Query biomeOS `primal.list` and build the full tower topology, or `None`
/// when biomeOS is unreachable / the response is malformed.
fn try_tower_discovery(host: &str) -> Option<Vec<TowerPrimal>> {
    let biomeos_port = port_for("biomeos");
    let payload = r#"{"jsonrpc":"2.0","method":"primal.list","params":{},"id":1}"#;
    let body = send_jsonrpc_newline(host, biomeos_port, payload, DISCOVERY_TIMEOUT_MS)?;
    let value: serde_json::Value = serde_json::from_str(&body).ok()?;
    let result = value.get("result")?;
    let entries = result
        .get("primals")
        .and_then(|p| p.as_array())
        .or_else(|| result.as_array())?;

    // Deduplicate by name, preferring a TCP door over an IPC door.
    let mut by_name: Vec<TowerPrimal> = Vec::new();
    for entry in entries {
        let Some(tp) = parse_tower_entry(entry) else {
            continue;
        };
        match by_name.iter_mut().find(|p| p.name == tp.name) {
            Some(existing) => {
                // Prefer the probeable TCP door; keep the richer record.
                if existing.transport != Transport::Tcp && tp.transport == Transport::Tcp {
                    *existing = tp;
                }
            }
            None => by_name.push(tp),
        }
    }
    Some(by_name)
}

/// Parse one biomeOS `primal.list` entry into a [`TowerPrimal`].
fn parse_tower_entry(entry: &serde_json::Value) -> Option<TowerPrimal> {
    let name = entry.get("name")?.as_str()?.to_string();
    let status = entry
        .get("status")
        .and_then(|s| s.as_str())
        .map(String::from);
    let socket = entry
        .get("socket_path")
        .or_else(|| entry.get("socket"))
        .and_then(|s| s.as_str());

    // Transport + port: bare `port` field, then tcp:// URL, then unix:// IPC.
    let bare_port = entry
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .and_then(|p| u16::try_from(p).ok());
    let url_port = tcp_port_from_str(socket);
    let (transport, port) = if let Some(p) = bare_port.or(url_port) {
        (Transport::Tcp, p)
    } else if socket.is_some_and(|s| s.starts_with("unix://")) {
        (Transport::Ipc, 0)
    } else {
        (Transport::Unknown, 0)
    };

    let live = status.as_deref() == Some("running");
    Some(TowerPrimal {
        name,
        transport,
        port,
        socket_path: socket.map(String::from),
        biomeos_status: status,
        live,
    })
}

/// Extract the port from a `tcp://host:port` URL string.
fn tcp_port_from_str(url: Option<&str>) -> Option<u16> {
    let rest = url?.strip_prefix("tcp://")?;
    let port_str = rest.rsplit(':').next()?;
    port_str.parse().ok()
}

/// Primals linked into the Tower Atomic mesh (any TCP or IPC door).
pub fn tower_linked(primals: &[TowerPrimal]) -> Vec<&TowerPrimal> {
    primals.iter().filter(|p| p.linked()).collect()
}

/// Primals reachable over a TCP door.
pub fn tcp_linked(primals: &[TowerPrimal]) -> Vec<&TowerPrimal> {
    primals
        .iter()
        .filter(|p| p.transport == Transport::Tcp)
        .collect()
}

/// Primals linked only over the Tower Atomic IPC door (no TCP).
pub fn ipc_only(primals: &[TowerPrimal]) -> Vec<&TowerPrimal> {
    primals
        .iter()
        .filter(|p| p.transport == Transport::Ipc)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_all_have_env_keys() {
        for def in nucleus_primals::PRIMALS {
            assert!(!def.slug.is_empty());
            assert!(
                def.env_key.ends_with("_PORT"),
                "{} missing _PORT suffix",
                def.env_key
            );
            if def.slug != "dromedary" {
                assert!(
                    def.default_port > 1024,
                    "{} port {} in privileged range",
                    def.slug,
                    def.default_port
                );
            }
        }
    }

    #[test]
    fn resolve_primals_returns_all_defaults_offline() {
        let primals = resolve_primals("192.0.2.1");
        assert_eq!(primals.len(), 19);
        for p in &primals {
            assert!(
                matches!(
                    p.source,
                    DiscoverySource::CompiledDefault | DiscoverySource::EnvOverride
                ),
                "{} should be default or env, not {:?}",
                p.name,
                p.source,
            );
        }
    }

    #[test]
    fn discovery_source_display() {
        assert_eq!(format!("{}", DiscoverySource::Discovered), "discovered");
        assert_eq!(format!("{}", DiscoverySource::EnvOverride), "env");
        assert_eq!(format!("{}", DiscoverySource::CompiledDefault), "default");
    }

    #[test]
    fn by_capability_filters_correctly() {
        let primals = vec![
            ResolvedPrimal {
                name: "beardog".to_string(),
                port: 9100,
                source: DiscoverySource::CompiledDefault,
                capabilities: vec!["crypto.sign".to_string(), "crypto.verify".to_string()],
                live: true,
            },
            ResolvedPrimal {
                name: "songbird".to_string(),
                port: 9200,
                source: DiscoverySource::CompiledDefault,
                capabilities: vec!["discovery.query".to_string()],
                live: true,
            },
        ];
        let crypto = by_capability(&primals, "crypto.sign");
        assert_eq!(crypto.len(), 1);
        assert_eq!(crypto[0].name, "beardog");

        let none = by_capability(&primals, "nonexistent");
        assert!(none.is_empty());
    }

    #[test]
    fn crypto_providers_matches_family_not_exact() {
        let primals = vec![
            ResolvedPrimal {
                name: "beardog".to_string(),
                port: 9100,
                source: DiscoverySource::CompiledDefault,
                capabilities: vec!["onion.encrypt".to_string()],
                live: true,
            },
            ResolvedPrimal {
                name: "skunkbat".to_string(),
                port: 9750,
                source: DiscoverySource::CompiledDefault,
                capabilities: vec!["btsp.negotiate".to_string()],
                live: true,
            },
            ResolvedPrimal {
                name: "coralreef".to_string(),
                port: 9730,
                source: DiscoverySource::CompiledDefault,
                capabilities: vec!["wgsl".to_string(), "shader.compile.multi".to_string()],
                live: true,
            },
        ];
        let crypto = crypto_providers(&primals);
        let names: Vec<&str> = crypto.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["beardog", "skunkbat"]);
        // Exact "crypto" would have matched none of these.
        assert!(by_capability(&primals, "crypto").is_empty());
    }

    #[test]
    fn tcp_port_from_url_parses_tcp_urls() {
        use serde_json::json;
        assert_eq!(tcp_port_from_url(Some(&json!("tcp://127.0.0.1:9202"))), Some(9202));
        assert_eq!(tcp_port_from_url(Some(&json!("tcp://10.0.0.5:7800"))), Some(7800));
        // unix sockets and junk have no TCP door
        assert_eq!(tcp_port_from_url(Some(&json!("unix:///tmp/songbird.sock"))), None);
        assert_eq!(tcp_port_from_url(Some(&json!("tcp://127.0.0.1"))), None);
        assert_eq!(tcp_port_from_url(None), None);
    }

    #[test]
    fn port_for_returns_known_primal_port() {
        assert_eq!(port_for("beardog"), 9100);
        assert_eq!(port_for("biomeos"), 9800);
        assert_eq!(port_for("sweetgrass"), 9850);
    }

    #[test]
    fn port_for_returns_zero_for_unknown() {
        assert_eq!(port_for("nonexistent"), 0);
    }

    #[test]
    fn resolve_primals_all_have_names_and_ports() {
        let primals = resolve_primals("192.0.2.1");
        for p in &primals {
            assert!(!p.name.is_empty(), "primal has empty name");
            if p.name != "dromedary" {
                assert!(p.port > 1024, "{} port {} too low", p.name, p.port);
            }
        }
    }

    #[test]
    fn shared_registry_has_19_primals() {
        assert_eq!(nucleus_primals::PRIMALS.len(), 19);
    }

    #[test]
    fn resolve_uses_shared_registry_defaults() {
        let primals = resolve_primals("192.0.2.1");
        for def in nucleus_primals::PRIMALS {
            let resolved = primals.iter().find(|p| p.name == def.slug);
            assert!(
                resolved.is_some(),
                "shared registry slug '{}' missing from resolve output",
                def.slug
            );
            assert_eq!(
                resolved.unwrap().port,
                def.default_port,
                "{} port mismatch with shared registry",
                def.slug
            );
        }
    }

    #[test]
    fn resolved_primal_debug_format() {
        let p = ResolvedPrimal {
            name: "test".to_string(),
            port: 1234,
            source: DiscoverySource::Discovered,
            capabilities: vec![],
            live: false,
        };
        let debug = format!("{p:?}");
        assert!(debug.contains("test"));
        assert!(debug.contains("1234"));
    }

    #[test]
    fn parse_tower_entry_detects_tcp_transport() {
        let entry = serde_json::json!({
            "name": "loamspine",
            "socket": "tcp://127.0.0.1:9202",
            "status": "running"
        });
        let tp = parse_tower_entry(&entry).unwrap();
        assert_eq!(tp.name, "loamspine");
        assert_eq!(tp.transport, Transport::Tcp);
        assert_eq!(tp.port, 9202);
        assert!(tp.live);
        assert_eq!(tp.biomeos_status.as_deref(), Some("running"));
    }

    #[test]
    fn parse_tower_entry_detects_ipc_transport() {
        let entry = serde_json::json!({
            "name": "nestgate",
            "socket_path": "unix://N:/runtime/nestgate.sock",
            "status": "running"
        });
        let tp = parse_tower_entry(&entry).unwrap();
        assert_eq!(tp.transport, Transport::Ipc);
        assert_eq!(tp.port, 0);
        assert!(tp.live);
        assert!(tp.linked());
    }

    #[test]
    fn parse_tower_entry_unreachable_is_not_live() {
        let entry = serde_json::json!({
            "name": "compute",
            "socket": "unix://N:/runtime/compute.sock",
            "status": "unreachable"
        });
        let tp = parse_tower_entry(&entry).unwrap();
        assert!(!tp.live);
    }

    #[test]
    fn parse_tower_entry_requires_name() {
        let entry = serde_json::json!({ "socket": "tcp://127.0.0.1:1" });
        assert!(parse_tower_entry(&entry).is_none());
    }

    #[test]
    fn parse_tower_entry_bare_port_is_tcp() {
        let entry = serde_json::json!({ "name": "x", "port": 8080, "status": "running" });
        let tp = parse_tower_entry(&entry).unwrap();
        assert_eq!(tp.transport, Transport::Tcp);
        assert_eq!(tp.port, 8080);
    }

    #[test]
    fn tower_classification_helpers_partition_by_transport() {
        let topology = vec![
            TowerPrimal {
                name: "a".to_string(),
                transport: Transport::Tcp,
                port: 1,
                socket_path: None,
                biomeos_status: None,
                live: true,
            },
            TowerPrimal {
                name: "b".to_string(),
                transport: Transport::Ipc,
                port: 0,
                socket_path: None,
                biomeos_status: None,
                live: true,
            },
            TowerPrimal {
                name: "c".to_string(),
                transport: Transport::Unknown,
                port: 0,
                socket_path: None,
                biomeos_status: None,
                live: false,
            },
        ];
        let linked: Vec<&str> = tower_linked(&topology).iter().map(|p| p.name.as_str()).collect();
        let tcp: Vec<&str> = tcp_linked(&topology).iter().map(|p| p.name.as_str()).collect();
        let ipc: Vec<&str> = ipc_only(&topology).iter().map(|p| p.name.as_str()).collect();
        assert_eq!(linked, vec!["a", "b"]); // Unknown is not linked
        assert_eq!(tcp, vec!["a"]);
        assert_eq!(ipc, vec!["b"]);
    }

    #[test]
    fn resolve_tower_topology_offline_returns_registry() {
        let topology = resolve_tower_topology("192.0.2.1");
        assert_eq!(topology.len(), 19);
        for tp in &topology {
            assert_eq!(tp.transport, Transport::Tcp);
            assert!(!tp.live);
        }
    }

    #[test]
    fn transport_display() {
        assert_eq!(format!("{}", Transport::Tcp), "tcp");
        assert_eq!(format!("{}", Transport::Ipc), "ipc");
        assert_eq!(format!("{}", Transport::Unknown), "unknown");
    }
}
