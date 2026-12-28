use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::str::FromStr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use aeronote_domain::{
    ConflictRecord, DeviceKind, DomainError, DomainResult, NoteId, PeerId, PeerInfo, SyncEntry,
};
use chrono::Utc;
use futures_util::StreamExt;
use iroh::address_lookup::UserData;
use iroh::endpoint::presets;
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey, TransportAddr};
use iroh_mdns_address_lookup::{DiscoveryEvent, MdnsAddressLookup};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tracing::{debug, info, warn};

use crate::host::SyncVaultHost;
use crate::merge::{PrimaryAfterConflict, ReconcileOutcome, reconcile_note, snapshot_hash};
use crate::pairing::{
    PinPairingSession, QrPairingSession, TLS_EXPORTER_LABEL, compute_qr_mac,
    compute_spake2_confirm_mac, ct_eq_32, parse_qr_uri, spake2_start_client, spake2_start_server,
};
use crate::protocol::{
    MDNS_SERVICE_NAME, ManifestItem, ManifestRequest, ManifestResponse, PAIR_ALPN,
    PairClientConfirm, PairClientHello, PairServerFinal, PairServerReply, SYNC_ALPN,
    SYNC_PROTOCOL_VERSION, SyncStreamCommand, SyncStreamReply, read_frame, write_frame,
};

type PendingPush = (ManifestItem, Option<Vec<u8>>, Option<Vec<u8>>);

#[cfg(feature = "test-hooks")]
tokio::task_local! {
    /// Test hook invoked after the initiator prepares a push, right before sending it.
    /// Scoped to a single sync future so parallel tests and other peers are unaffected.
    pub static BEFORE_PUSH: Box<dyn Fn(&ManifestItem) + Send + Sync>;
}

struct PendingBaseAdvance {
    id: NoteId,
    prev_base_hash: Option<[u8; 32]>,
    new_base: Vec<u8>,
}

struct ServedFile {
    served_hash: [u8; 32],
    prev_base_hash: Option<[u8; 32]>,
    bytes: Vec<u8>,
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const RECENT_PEER_TTL: Duration = Duration::from_secs(180);

/// Default deterministic UDP port for pure-LAN QUIC sync so desktop firewalls (`ufw`/`firewalld`)
/// can allow `AeroNote` on LAN subnets persistently across restarts. Falls back automatically to
/// an ephemeral OS port if already in use by another instance or test.
pub const DEFAULT_LAN_PORT: u16 = 42_771;

/// Derives the canonical Ed25519 `iroh` `EndpointId` string from a 32-byte device secret seed.
#[must_use]
pub fn peer_id_from_secret_seed(secret_seed: [u8; 32]) -> PeerId {
    let key = SecretKey::from_bytes(&secret_seed);
    PeerId::new(key.public().to_string())
        .unwrap_or_else(|_| unreachable!("Ed25519 pubkey non-empty"))
}

/// Summary statistics returned after a LAN sync round-trip with a paired peer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncRoundSummary {
    /// Peer ID that was synced.
    pub peer_id: String,
    /// Number of files fetched from peer.
    pub files_pulled: usize,
    /// Number of files pushed to peer.
    pub files_pushed: usize,
    /// Number of concurrent edits cleanly 3-way merged.
    pub clean_merges: usize,
    /// Number of conflicts preserved as conflict copies (zero data loss).
    pub conflicts_created: usize,
    /// Number of tombstones replicated.
    pub deletes_applied: usize,
}

#[derive(Debug, Clone)]
struct DiscoveredLanPeer {
    endpoint_id: EndpointId,
    addrs: Vec<SocketAddr>,
    name: Option<String>,
    device_kind: DeviceKind,
    mdns_live: bool,
    last_connected_at: Option<Instant>,
}

impl DiscoveredLanPeer {
    fn is_live(&self, now: Instant) -> bool {
        self.mdns_live
            || self
                .last_connected_at
                .is_some_and(|seen| now.saturating_duration_since(seen) <= RECENT_PEER_TTL)
    }
}

/// Active pairing sessions hosted on this device (mutually exclusive or simultaneous, 60s TTL).
#[derive(Debug, Default)]
struct ActivePairingState {
    qr: Option<QrPairingSession>,
    pin: Option<PinPairingSession>,
}

/// Pure-LAN QUIC + TLS 1.3 + mDNS synchronization node (`iroh` 1.x `presets::Minimal`).
///
/// Zero relays, zero PKARR, zero global DNS coordination, zero plaintext sockets.
pub struct LanSyncNode {
    endpoint: Endpoint,
    host: Arc<dyn SyncVaultHost>,
    discovered: Arc<RwLock<HashMap<EndpointId, DiscoveredLanPeer>>>,
    pairing: Arc<Mutex<ActivePairingState>>,
    peer_sync_locks: Mutex<HashMap<PeerId, Arc<tokio::sync::Mutex<()>>>>,
    shutdown_tx: watch::Sender<bool>,
}

impl std::fmt::Debug for LanSyncNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanSyncNode")
            .field("endpoint_id", &self.endpoint.id().to_string())
            .finish_non_exhaustive()
    }
}

impl LanSyncNode {
    /// Starts a pure-LAN `iroh` 1.x endpoint with `presets::Minimal` and optional mDNS discovery.
    ///
    /// Uses the persistent Ed25519 32-byte seed from `device.toml` so this device's
    /// cryptographic `EndpointId` remains stable across restarts.
    pub async fn start(
        secret_seed: [u8; 32],
        host: Arc<dyn SyncVaultHost>,
        enable_mdns: bool,
    ) -> DomainResult<Arc<Self>> {
        let endpoint = bind_lan_endpoint(secret_seed).await?;
        endpoint.set_user_data_for_address_lookup(encode_mdns_user_data(
            host.device_kind(),
            &host.device_name(),
        ));

        let discovered = Arc::new(RwLock::new(HashMap::new()));
        let pairing = Arc::new(Mutex::new(ActivePairingState::default()));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        if enable_mdns {
            match MdnsAddressLookup::builder()
                .service_name(MDNS_SERVICE_NAME)
                .build(endpoint.id())
            {
                Ok(mdns) => {
                    // Subscribe BEFORE registering with the endpoint and spawning the loop so
                    // early mDNS responses are never lost before the subscriber attaches.
                    let mut stream = mdns.subscribe().await;
                    if let Ok(services) = endpoint.address_lookup() {
                        services.add(mdns.clone());
                    }
                    let discovered_clone = Arc::clone(&discovered);
                    let mut mdns_shutdown = shutdown_rx.clone();
                    let self_id = endpoint.id();
                    tokio::spawn(async move {
                        loop {
                            tokio::select! {
                                item = stream.next() => {
                                    let Some(event) = item else { break; };
                                    match event {
                                        DiscoveryEvent::Discovered { endpoint_info, .. } => {
                                            if endpoint_info.endpoint_id == self_id {
                                                continue;
                                            }
                                            let ips: Vec<SocketAddr> = endpoint_info
                                                .data
                                                .ip_addrs()
                                                .copied()
                                                .collect();
                                            let parsed_identity = endpoint_info
                                                .data
                                                .user_data()
                                                .and_then(|u| decode_mdns_user_data(u.as_ref()));
                                            if let Ok(mut map) = discovered_clone.write() {
                                                let entry = map
                                                    .entry(endpoint_info.endpoint_id)
                                                    .or_insert_with(|| DiscoveredLanPeer {
                                                        endpoint_id: endpoint_info.endpoint_id,
                                                        addrs: Vec::new(),
                                                        name: None,
                                                        device_kind: DeviceKind::Desktop,
                                                        mdns_live: true,
                                                        last_connected_at: None,
                                                    });
                                                entry.mdns_live = true;
                                                if !ips.is_empty() || entry.addrs.is_empty() {
                                                    entry.addrs = ips;
                                                }
                                                if let Some((kind, name)) = parsed_identity {
                                                    entry.device_kind = kind;
                                                    entry.name = Some(name);
                                                }
                                            }
                                        }
                                        DiscoveryEvent::Expired { endpoint_id } => {
                                            if let Ok(mut map) = discovered_clone.write() {
                                                map.remove(&endpoint_id);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                _ = mdns_shutdown.changed() => {
                                    if *mdns_shutdown.borrow() {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                }
                Err(err) => {
                    warn!("mDNS LAN address lookup unavailable on this interface: {err}");
                }
            }
        }

        let node = Arc::new(Self {
            endpoint,
            host,
            discovered,
            pairing,
            peer_sync_locks: Mutex::new(HashMap::new()),
            shutdown_tx,
        });

        node.spawn_accept_loop(shutdown_rx);
        info!(
            "AeroNote pure-LAN iroh endpoint listening as {}",
            node.endpoint.id()
        );
        Ok(node)
    }

    /// Returns this node's cryptographic Ed25519 `PeerId` (`EndpointId`).
    #[must_use]
    pub fn local_peer_id(&self) -> PeerId {
        PeerId::new(self.endpoint.id().to_string())
            .unwrap_or_else(|_| unreachable!("iroh EndpointId Display is never empty"))
    }

    /// Returns this node's current LAN socket addresses (`ip:port`).
    #[must_use]
    pub fn direct_addrs(&self) -> Vec<SocketAddr> {
        self.endpoint.addr().ip_addrs().copied().collect()
    }

    /// Returns this node's preferred display LAN IP address (favoring the host's physical
    /// LAN interface over VPN tunnels like `hadal-wg`, Docker bridges, or Tailscale).
    #[must_use]
    pub fn local_display_ip(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        if let Some(ip) = detect_linux_physical_lan_ip() {
            return Some(ip.to_string());
        }
        pick_display_ip(&self.direct_addrs())
    }

    /// Re-publishes this device's name and form factor in mDNS `UserData` after a rename.
    pub fn update_advertised_identity(&self) {
        self.endpoint
            .set_user_data_for_address_lookup(encode_mdns_user_data(
                self.host.device_kind(),
                &self.host.device_name(),
            ));
    }

    /// Lists live nearby peers discovered via mDNS or recent authenticated connections.
    #[must_use]
    pub fn discovered_peers(&self) -> Vec<PeerInfo> {
        let now = Instant::now();
        let Ok(guard) = self.discovered.read() else {
            return Vec::new();
        };
        guard
            .values()
            .filter(|p| p.is_live(now))
            .filter_map(|p| {
                let peer_id = PeerId::new(p.endpoint_id.to_string()).ok()?;
                let paired = self.host.is_peer_paired(&peer_id).unwrap_or(false);
                Some(PeerInfo {
                    name: p
                        .name
                        .clone()
                        .unwrap_or_else(|| format!("Device {}", peer_id.short_fingerprint())),
                    id: peer_id,
                    device_kind: p.device_kind,
                    paired,
                    online: true,
                    local_ip: pick_display_ip(&p.addrs),
                    paired_at: None,
                    last_synced_at: None,
                })
            })
            .collect()
    }

    fn record_live_connection(
        &self,
        endpoint_id: EndpointId,
        addrs: Vec<SocketAddr>,
        name: Option<String>,
        device_kind: Option<DeviceKind>,
    ) {
        if endpoint_id == self.endpoint.id() {
            return;
        }
        let Ok(mut map) = self.discovered.write() else {
            return;
        };
        if addrs.is_empty() && !map.contains_key(&endpoint_id) {
            return;
        }
        let entry = map.entry(endpoint_id).or_insert_with(|| DiscoveredLanPeer {
            endpoint_id,
            addrs: Vec::new(),
            name: None,
            device_kind: device_kind.unwrap_or(DeviceKind::Desktop),
            mdns_live: false,
            last_connected_at: None,
        });
        entry.last_connected_at = Some(Instant::now());
        if !addrs.is_empty() {
            let mut merged = addrs;
            for existing in &entry.addrs {
                if !merged.contains(existing) {
                    merged.push(*existing);
                }
            }
            entry.addrs = merged;
        }
        if let Some(name) = name
            && !name.trim().is_empty()
        {
            entry.name = Some(name);
        }
        if let Some(kind) = device_kind {
            entry.device_kind = kind;
        }
    }

    fn mark_peer_unreachable(&self, peer_id: &PeerId) {
        let Ok(endpoint_id) = EndpointId::from_str(peer_id.as_str()) else {
            return;
        };
        let Ok(mut map) = self.discovered.write() else {
            return;
        };
        let remove = if let Some(entry) = map.get_mut(&endpoint_id) {
            entry.last_connected_at = None;
            !entry.mdns_live
        } else {
            false
        };
        if remove {
            map.remove(&endpoint_id);
        }
    }

    /// Opens a fresh 60s QR code pairing session on this device.
    pub fn start_qr_pairing(&self) -> DomainResult<QrPairingSession> {
        let session = QrPairingSession::generate(&self.local_peer_id(), &self.host.device_name())?;
        if let Ok(mut guard) = self.pairing.lock() {
            guard.qr = Some(session.clone());
        }
        Ok(session)
    }

    /// Opens a fresh 60s, max-3-attempts 6-digit SPAKE2 PIN pairing session on this device.
    pub fn start_pin_pairing(&self) -> DomainResult<PinPairingSession> {
        let session = PinPairingSession::generate()?;
        if let Ok(mut guard) = self.pairing.lock() {
            guard.pin = Some(session.clone());
        }
        Ok(session)
    }

    /// Cancels any active pairing session immediately.
    pub fn cancel_pairing(&self) {
        if let Ok(mut guard) = self.pairing.lock() {
            guard.qr = None;
            guard.pin = None;
        }
    }

    /// Pairs with a remote peer using a scanned `aeronote://pair?v=1&...` QR URI.
    pub async fn pair_with_qr(
        &self,
        qr_uri: &str,
        direct_addrs: Option<Vec<SocketAddr>>,
    ) -> DomainResult<PeerInfo> {
        let parsed = parse_qr_uri(qr_uri)?;
        let addr = self.resolve_endpoint_addr(&parsed.peer_id, direct_addrs)?;

        let conn = tokio::time::timeout(CONNECT_TIMEOUT, self.endpoint.connect(addr, PAIR_ALPN))
            .await
            .map_err(|_| DomainError::SyncFailure("pairing connection timed out".to_owned()))?
            .map_err(|e| DomainError::SyncFailure(format!("pairing connect failed: {e}")))?;

        let client_id = self.endpoint.id().to_string();
        let server_id = conn.remote_id().to_string();
        let exporter = export_pairing_keying_material(&conn, &client_id, &server_id)?;

        let mut client_nonce = [0u8; 16];
        getrandom::fill(&mut client_nonce)
            .map_err(|e| DomainError::CryptoFailure(format!("CSPRNG failed: {e}")))?;

        let client_mac = compute_qr_mac(
            &parsed.secret,
            b"client",
            &exporter,
            &client_id,
            &server_id,
            &client_nonce,
        )?;

        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| DomainError::SyncFailure(format!("pair stream open failed: {e}")))?;

        write_frame(
            &mut send,
            &PairClientHello::Qr {
                device_name: self.host.device_name(),
                device_kind: self.host.device_kind(),
                client_nonce,
                client_mac,
            },
        )
        .await?;

        let reply: PairServerReply = read_frame(&mut recv).await?;
        let (peer_name, peer_kind) = match reply {
            PairServerReply::QrAccepted {
                device_name,
                device_kind,
                server_mac,
            } => {
                let expected = compute_qr_mac(
                    &parsed.secret,
                    b"server",
                    &exporter,
                    &client_id,
                    &server_id,
                    &client_nonce,
                )?;
                if !ct_eq_32(&expected, &server_mac) {
                    return Err(DomainError::AccessDenied(
                        "peer failed QR secret server authentication".to_owned(),
                    ));
                }
                (device_name, device_kind)
            }
            PairServerReply::Rejected { reason } => {
                return Err(DomainError::AccessDenied(format!(
                    "pairing rejected by peer: {reason}"
                )));
            }
            PairServerReply::PinStep { .. } => {
                return Err(DomainError::SyncFailure(
                    "unexpected PIN response during QR pairing".to_owned(),
                ));
            }
        };

        let remote_peer_id = PeerId::new(server_id)?;
        self.record_live_connection(
            conn.remote_id(),
            extract_connection_addrs(&conn),
            Some(peer_name.clone()),
            Some(peer_kind),
        );
        let local_ip = self.discovered_ip_for(&conn.remote_id());
        self.host
            .record_paired_peer(remote_peer_id.clone(), peer_name.clone(), peer_kind)?;
        conn.close(0u32.into(), b"paired");

        Ok(PeerInfo {
            id: remote_peer_id,
            name: peer_name,
            device_kind: peer_kind,
            paired: true,
            online: true,
            local_ip,
            paired_at: Some(Utc::now()),
            last_synced_at: None,
        })
    }

    /// Pairs with a remote peer using a 6-digit SPAKE2 PIN bound to both `EndpointId`s
    /// and the TLS 1.3 session exporter.
    pub async fn pair_with_pin(
        &self,
        target_peer_id: &PeerId,
        pin: &str,
        direct_addrs: Option<Vec<SocketAddr>>,
    ) -> DomainResult<PeerInfo> {
        let normalized_pin: String = pin
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect();
        if normalized_pin.len() != 6 || !normalized_pin.chars().all(|c| c.is_ascii_digit()) {
            return Err(DomainError::InvalidInput(
                "pairing PIN must be exactly 6 digits".to_owned(),
            ));
        }
        let trimmed_pin = normalized_pin.as_str();

        let addr = self.resolve_endpoint_addr(target_peer_id, direct_addrs)?;
        let conn = tokio::time::timeout(CONNECT_TIMEOUT, self.endpoint.connect(addr, PAIR_ALPN))
            .await
            .map_err(|_| DomainError::SyncFailure("PIN pairing connection timed out".to_owned()))?
            .map_err(|e| DomainError::SyncFailure(format!("PIN pairing connect failed: {e}")))?;

        let client_id = self.endpoint.id().to_string();
        let server_id = conn.remote_id().to_string();
        let exporter = export_pairing_keying_material(&conn, &client_id, &server_id)?;

        let (spake_state, client_spake_msg) =
            spake2_start_client(trimmed_pin, &client_id, &server_id);
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| DomainError::SyncFailure(format!("PIN pair stream open failed: {e}")))?;

        write_frame(
            &mut send,
            &PairClientHello::PinStart {
                device_name: self.host.device_name(),
                device_kind: self.host.device_kind(),
                spake_msg: client_spake_msg,
            },
        )
        .await?;

        let reply: PairServerReply = read_frame(&mut recv).await?;
        let (peer_name, peer_kind, server_spake_msg, server_confirm_mac) = match reply {
            PairServerReply::PinStep {
                device_name,
                device_kind,
                spake_msg,
                server_confirm_mac,
            } => (device_name, device_kind, spake_msg, server_confirm_mac),
            PairServerReply::Rejected { reason } => {
                return Err(DomainError::AccessDenied(format!(
                    "PIN pairing rejected: {reason}"
                )));
            }
            PairServerReply::QrAccepted { .. } => {
                return Err(DomainError::SyncFailure(
                    "unexpected QR reply during PIN pairing".to_owned(),
                ));
            }
        };

        let shared_key = spake_state
            .finish(&server_spake_msg)
            .map_err(|_| DomainError::AccessDenied("SPAKE2 key agreement failed".to_owned()))?;
        let expected_server_mac =
            compute_spake2_confirm_mac(&shared_key, b"server", &exporter, &client_id, &server_id)?;
        if !ct_eq_32(&expected_server_mac, &server_confirm_mac) {
            return Err(DomainError::AccessDenied(
                "PIN mismatch or active MITM detected".to_owned(),
            ));
        }

        let client_confirm_mac =
            compute_spake2_confirm_mac(&shared_key, b"client", &exporter, &client_id, &server_id)?;
        write_frame(&mut send, &PairClientConfirm { client_confirm_mac }).await?;

        let final_verdict: PairServerFinal = read_frame(&mut recv).await?;
        if !final_verdict.accepted {
            return Err(DomainError::AccessDenied(
                final_verdict
                    .reason
                    .unwrap_or_else(|| "peer rejected PIN confirmation".to_owned()),
            ));
        }

        let remote_peer_id = PeerId::new(server_id)?;
        self.record_live_connection(
            conn.remote_id(),
            extract_connection_addrs(&conn),
            Some(peer_name.clone()),
            Some(peer_kind),
        );
        let local_ip = self.discovered_ip_for(&conn.remote_id());
        self.host
            .record_paired_peer(remote_peer_id.clone(), peer_name.clone(), peer_kind)?;
        conn.close(0u32.into(), b"paired");

        Ok(PeerInfo {
            id: remote_peer_id,
            name: peer_name,
            device_kind: peer_kind,
            paired: true,
            online: true,
            local_ip,
            paired_at: Some(Utc::now()),
            last_synced_at: None,
        })
    }

    fn discovered_ip_for(&self, endpoint_id: &EndpointId) -> Option<String> {
        let now = Instant::now();
        let guard = self.discovered.read().ok()?;
        guard
            .get(endpoint_id)
            .filter(|p| p.is_live(now))
            .and_then(|p| pick_display_ip(&p.addrs))
    }

    fn peer_sync_lock(&self, peer_id: &PeerId) -> DomainResult<Arc<tokio::sync::Mutex<()>>> {
        let mut map = self
            .peer_sync_locks
            .lock()
            .map_err(|_| DomainError::SyncFailure("peer sync lock poisoned".to_owned()))?;
        Ok(Arc::clone(
            map.entry(peer_id.clone())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        ))
    }

    fn classify_sync_stream_error(&self, target_peer_id: &PeerId, err: DomainError) -> DomainError {
        if is_transport_disconnect(&err) {
            debug!("sync stream to {target_peer_id} dropped mid-round: {err}");
            self.mark_peer_unreachable(target_peer_id);
            DomainError::PeerUnreachable("peer disconnected mid-sync".to_owned())
        } else {
            err
        }
    }

    /// Runs a full bidirectional manifest + parallel-stream delta sync with a paired peer.
    pub async fn sync_with_peer(
        &self,
        target_peer_id: &PeerId,
        direct_addrs: Option<Vec<SocketAddr>>,
    ) -> DomainResult<SyncRoundSummary> {
        self.sync_with_peer_with_timeout(target_peer_id, direct_addrs, CONNECT_TIMEOUT)
            .await
    }

    /// Runs a full bidirectional manifest + parallel-stream delta sync with a custom connect timeout.
    #[allow(clippy::too_many_lines)]
    pub async fn sync_with_peer_with_timeout(
        &self,
        target_peer_id: &PeerId,
        direct_addrs: Option<Vec<SocketAddr>>,
        connect_timeout: Duration,
    ) -> DomainResult<SyncRoundSummary> {
        if !self.host.is_peer_paired(target_peer_id)? {
            return Err(DomainError::AccessDenied(format!(
                "refusing to sync with unpaired peer {target_peer_id}"
            )));
        }

        if direct_addrs.as_ref().is_none_or(Vec::is_empty)
            && self.discovered_addrs(target_peer_id).is_empty()
        {
            return Err(DomainError::PeerUnreachable("device is offline".to_owned()));
        }

        let peer_lock = self.peer_sync_lock(target_peer_id)?;
        let addr = self.resolve_endpoint_addr(target_peer_id, direct_addrs)?;

        // Up to 4 attempts in case both peers dialed each other at the exact same instant
        // and the higher-ID peer asked us to yield so its incoming sync completes cleanly first.
        let mut attempt = 0u8;
        let (_sync_guard, conn, local_device_name, local_map, resp) = loop {
            attempt += 1;
            let sync_guard = Arc::clone(&peer_lock).lock_owned().await;

            let conn = match tokio::time::timeout(
                connect_timeout,
                self.endpoint.connect(addr.clone(), SYNC_ALPN),
            )
            .await
            {
                Ok(Ok(conn)) => conn,
                Ok(Err(err)) => {
                    debug!("sync connect to {target_peer_id} failed: {err}");
                    self.mark_peer_unreachable(target_peer_id);
                    return Err(DomainError::PeerUnreachable("device is offline".to_owned()));
                }
                Err(_) => {
                    debug!("sync connect to {target_peer_id} timed out");
                    self.mark_peer_unreachable(target_peer_id);
                    return Err(DomainError::PeerUnreachable("device is offline".to_owned()));
                }
            };

            // 1. Manifest Exchange on stream 0
            let local_device_name = self.host.device_name();
            let local_entries = self.host.list_sync_entries()?;
            let local_map: HashMap<NoteId, SyncEntry> =
                local_entries.iter().cloned().map(|e| (e.id, e)).collect();

            let (mut m_send, mut m_recv) = conn.open_bi().await.map_err(|e| {
                self.classify_sync_stream_error(
                    target_peer_id,
                    DomainError::SyncFailure(format!("manifest stream open failed: {e}")),
                )
            })?;
            let req = ManifestRequest {
                protocol_version: SYNC_PROTOCOL_VERSION,
                device_name: local_device_name.clone(),
                device_kind: self.host.device_kind(),
                entries: local_entries.iter().map(entry_to_manifest_item).collect(),
            };
            write_frame(&mut m_send, &req)
                .await
                .map_err(|err| self.classify_sync_stream_error(target_peer_id, err))?;
            let _ = m_send.finish();
            let resp: ManifestResponse = read_frame(&mut m_recv)
                .await
                .map_err(|err| self.classify_sync_stream_error(target_peer_id, err))?;
            if resp.protocol_version != SYNC_PROTOCOL_VERSION {
                conn.close(0u32.into(), b"protocol-mismatch");
                return Err(DomainError::SyncFailure(format!(
                    "incompatible sync protocol version: {} (expected {SYNC_PROTOCOL_VERSION}); please update AeroNote on both devices",
                    resp.protocol_version
                )));
            }
            self.record_live_connection(
                conn.remote_id(),
                extract_connection_addrs(&conn),
                Some(resp.device_name.clone()),
                Some(resp.device_kind),
            );
            if resp.busy {
                conn.close(0u32.into(), b"sync-yield");
                drop(sync_guard);
                if attempt >= 4 {
                    return Err(DomainError::SyncFailure(
                        "peer is busy with another sync session; please retry".to_owned(),
                    ));
                }
                tokio::time::sleep(Duration::from_millis(60 * u64::from(attempt))).await;
                continue;
            }
            break (sync_guard, conn, local_device_name, local_map, resp);
        };

        let remote_peer_name = resp.device_name.clone();
        let mut remote_base_hashes: HashMap<NoteId, Option<[u8; 32]>> = HashMap::new();
        let mut remote_map: HashMap<NoteId, SyncEntry> = resp
            .entries
            .into_iter()
            .map(|item| {
                let _ = self.host.receive_hlc(item.hlc);
                let id = item.id;
                remote_base_hashes.insert(id, item.base_hash);
                (
                    id,
                    SyncEntry {
                        id,
                        kind: item.kind,
                        filename: item.filename,
                        content_hash: item.content_hash,
                        hlc: item.hlc,
                        is_deleted: item.is_deleted,
                        base_snapshot: None,
                    },
                )
            })
            .collect();

        // 2. Determine which remote alive files we need to pull in parallel
        let mut to_fetch: Vec<NoteId> = Vec::new();
        let all_ids: HashSet<NoteId> = local_map.keys().chain(remote_map.keys()).copied().collect();
        for id in &all_ids {
            if let Some(r) = remote_map.get(id)
                && !r.is_deleted
            {
                let needs_fetch = match local_map.get(id) {
                    None => true,
                    Some(l) => l.is_deleted || l.content_hash != r.content_hash,
                };
                if needs_fetch {
                    to_fetch.push(*id);
                }
            }
        }

        // Parallel QUIC stream fetches!
        let mut fetched_bytes: HashMap<NoteId, Vec<u8>> = HashMap::new();
        let mut fetch_set = JoinSet::new();
        for id in to_fetch {
            let c = conn.clone();
            fetch_set.spawn(async move {
                let (mut s, mut r) = c
                    .open_bi()
                    .await
                    .map_err(|e| DomainError::SyncFailure(format!("fetch stream open: {e}")))?;
                write_frame(&mut s, &SyncStreamCommand::FetchFile { id }).await?;
                let _ = s.finish();
                let reply: SyncStreamReply = read_frame(&mut r).await?;
                match reply {
                    SyncStreamReply::FileData { item, bytes } => Ok((id, item, bytes)),
                    SyncStreamReply::Error(msg) => Err(DomainError::SyncFailure(msg)),
                    SyncStreamReply::Ack => Err(DomainError::SyncFailure(
                        "unexpected Ack for FetchFile".to_owned(),
                    )),
                }
            });
        }
        while let Some(joined) = fetch_set.join_next().await {
            let (id, mut item, maybe_bytes) = joined
                .map_err(|e| DomainError::SyncFailure(format!("fetch task panicked: {e}")))?
                .map_err(|err| self.classify_sync_stream_error(target_peer_id, err))?;
            let _ = self.host.receive_hlc(item.hlc);
            if let Some(bytes) = maybe_bytes {
                item.content_hash = *blake3::hash(&bytes).as_bytes();
                fetched_bytes.insert(id, bytes);
            }
            remote_base_hashes.insert(id, item.base_hash);
            remote_map.insert(
                id,
                SyncEntry {
                    id,
                    kind: item.kind,
                    filename: item.filename,
                    content_hash: item.content_hash,
                    hlc: item.hlc,
                    is_deleted: item.is_deleted,
                    base_snapshot: None,
                },
            );
        }

        // 3. Reconcile every NoteId deterministically against LIVE local state & collect pushes
        let mut summary = SyncRoundSummary {
            peer_id: target_peer_id.to_string(),
            ..SyncRoundSummary::default()
        };
        let mut pushes: Vec<PendingPush> = Vec::new();
        let mut post_push_bases: Vec<PendingBaseAdvance> = Vec::new();
        let now = Utc::now();

        for id in all_ids {
            // Re-read LIVE local entry after network fetch RTT so mid-sync edits on the
            // initiator are NEVER overwritten by stale pre-fetch metadata!
            let mut live_local = self.host.get_sync_entry(id)?;
            let local_bytes_owned = match live_local.as_mut() {
                Some(l) if !l.is_deleted => match self.host.read_file_bytes(&l.filename) {
                    Ok(bytes) => {
                        l.content_hash = *blake3::hash(&bytes).as_bytes();
                        Some(bytes)
                    }
                    Err(_) => None,
                },
                _ => None,
            };
            let local_entry = live_local.as_ref();
            let remote_entry = remote_map.get(&id);
            let remote_bytes_slice = fetched_bytes.get(&id).map(Vec::as_slice);
            let remote_base_hash = remote_base_hashes.get(&id).copied().flatten();

            let next_hlc = self.host.next_hlc();
            let outcome = reconcile_note(
                local_entry.map(|l| (l, local_bytes_owned.as_deref())),
                remote_entry.map(|r| (r, remote_bytes_slice)),
                remote_base_hash,
                &local_device_name,
                &remote_peer_name,
                next_hlc,
                now,
                self.host.as_ref(),
            )?;

            match outcome {
                ReconcileOutcome::NoOp { update_base } => {
                    if let (Some(l), Some(base)) = (local_entry, update_base) {
                        let mut updated = l.clone();
                        updated.base_snapshot = Some(base);
                        self.host.update_sync_meta(&updated)?;
                    }
                }
                ReconcileOutcome::PushLocal => {
                    if let Some(l) = local_entry {
                        if !l.is_deleted && local_bytes_owned.is_none() {
                            warn!(
                                "skipping push for {} ({}): local file missing on disk",
                                l.id, l.filename
                            );
                            continue;
                        }
                        let base = if l.kind.is_attachment() {
                            None
                        } else {
                            local_bytes_owned.clone()
                        };
                        if !l.is_deleted
                            && !l.kind.is_attachment()
                            && let Some(ref raw) = local_bytes_owned
                        {
                            post_push_bases.push(PendingBaseAdvance {
                                id: l.id,
                                prev_base_hash: snapshot_hash(l),
                                new_base: raw.clone(),
                            });
                        }
                        pushes.push((entry_to_manifest_item(l), local_bytes_owned, base));
                    }
                }
                ReconcileOutcome::AcceptRemoteFile {
                    filename,
                    bytes,
                    hlc,
                } => {
                    let kind = remote_entry.map_or(aeronote_domain::NoteKind::PublicMd, |r| r.kind);
                    let next_base = (!kind.is_attachment()).then(|| bytes.clone());
                    self.host.apply_synced_file(
                        id,
                        kind,
                        &filename,
                        &bytes,
                        hlc,
                        next_base,
                        Some(target_peer_id),
                    )?;
                    summary.files_pulled += 1;
                }
                ReconcileOutcome::AcceptRemoteDelete { hlc } => {
                    let (kind, filename) = local_entry
                        .or(remote_entry)
                        .map_or((aeronote_domain::NoteKind::PublicMd, String::new()), |e| {
                            (e.kind, e.filename.clone())
                        });
                    self.host.apply_synced_delete(
                        id,
                        kind,
                        &filename,
                        hlc,
                        remote_base_hash,
                        Some(target_peer_id),
                    )?;
                    summary.deletes_applied += 1;
                }
                ReconcileOutcome::CleanMerge {
                    filename,
                    merged_bytes,
                    hlc,
                } => {
                    let kind = local_entry.map_or(aeronote_domain::NoteKind::PublicMd, |l| l.kind);
                    let hash = *blake3::hash(&merged_bytes).as_bytes();
                    let prev_base = local_entry.and_then(|l| l.base_snapshot.clone());
                    let prev_base_hash = prev_base.as_deref().map(|b| *blake3::hash(b).as_bytes());
                    self.host.apply_synced_file(
                        id,
                        kind,
                        &filename,
                        &merged_bytes,
                        hlc,
                        prev_base,
                        Some(target_peer_id),
                    )?;
                    post_push_bases.push(PendingBaseAdvance {
                        id,
                        prev_base_hash,
                        new_base: merged_bytes.clone(),
                    });
                    pushes.push((
                        ManifestItem {
                            id,
                            kind,
                            filename,
                            content_hash: hash,
                            hlc,
                            is_deleted: false,
                            base_hash: remote_entry.map(|r| r.content_hash),
                        },
                        Some(merged_bytes.clone()),
                        Some(merged_bytes),
                    ));
                    summary.clean_merges += 1;
                }
                ReconcileOutcome::ConflictPreserved {
                    primary,
                    conflict_copy,
                } => {
                    let orig_filename = local_entry
                        .or(remote_entry)
                        .map_or_else(String::new, |e| e.filename.clone());
                    let orig_kind = local_entry
                        .or(remote_entry)
                        .map_or(aeronote_domain::NoteKind::PublicMd, |e| e.kind);

                    // Write conflict copy locally & replicate it to remote
                    let copy_hash = *blake3::hash(&conflict_copy.bytes).as_bytes();
                    self.host.apply_synced_file(
                        conflict_copy.id,
                        conflict_copy.kind,
                        &conflict_copy.filename,
                        &conflict_copy.bytes,
                        conflict_copy.hlc,
                        Some(conflict_copy.bytes.clone()),
                        Some(target_peer_id),
                    )?;
                    pushes.push((
                        ManifestItem {
                            id: conflict_copy.id,
                            kind: conflict_copy.kind,
                            filename: conflict_copy.filename.clone(),
                            content_hash: copy_hash,
                            hlc: conflict_copy.hlc,
                            is_deleted: false,
                            base_hash: None,
                        },
                        Some(conflict_copy.bytes.clone()),
                        Some(conflict_copy.bytes),
                    ));

                    let resolved_orig_filename = match primary {
                        PrimaryAfterConflict::KeepLocalAndPush { hlc } => {
                            if let Some(local_bytes) = local_bytes_owned {
                                let local_hash = *blake3::hash(&local_bytes).as_bytes();
                                let prev_base = local_entry.and_then(|l| l.base_snapshot.clone());
                                let prev_base_hash =
                                    prev_base.as_deref().map(|b| *blake3::hash(b).as_bytes());
                                self.host.apply_synced_file(
                                    id,
                                    orig_kind,
                                    &orig_filename,
                                    &local_bytes,
                                    hlc,
                                    prev_base,
                                    Some(target_peer_id),
                                )?;
                                post_push_bases.push(PendingBaseAdvance {
                                    id,
                                    prev_base_hash,
                                    new_base: local_bytes.clone(),
                                });
                                pushes.push((
                                    ManifestItem {
                                        id,
                                        kind: orig_kind,
                                        filename: orig_filename.clone(),
                                        content_hash: local_hash,
                                        hlc,
                                        is_deleted: false,
                                        base_hash: remote_entry.map(|r| r.content_hash),
                                    },
                                    Some(local_bytes.clone()),
                                    Some(local_bytes),
                                ));
                            }
                            orig_filename
                        }
                        PrimaryAfterConflict::AcceptRemoteAndPush {
                            filename,
                            bytes,
                            hlc,
                        } => {
                            let winning_hash = *blake3::hash(&bytes).as_bytes();
                            self.host.apply_synced_file(
                                id,
                                orig_kind,
                                &filename,
                                &bytes,
                                hlc,
                                Some(bytes.clone()),
                                Some(target_peer_id),
                            )?;
                            pushes.push((
                                ManifestItem {
                                    id,
                                    kind: orig_kind,
                                    filename: filename.clone(),
                                    content_hash: winning_hash,
                                    hlc,
                                    is_deleted: false,
                                    base_hash: remote_entry.map(|r| r.content_hash),
                                },
                                Some(bytes.clone()),
                                Some(bytes),
                            ));
                            filename
                        }
                        PrimaryAfterConflict::DeleteOriginal { hlc, deleted_hash } => {
                            self.host.apply_synced_delete(
                                id,
                                orig_kind,
                                &orig_filename,
                                hlc,
                                deleted_hash,
                                Some(target_peer_id),
                            )?;
                            pushes.push((
                                ManifestItem {
                                    id,
                                    kind: orig_kind,
                                    filename: orig_filename.clone(),
                                    content_hash: [0u8; 32],
                                    hlc,
                                    is_deleted: true,
                                    base_hash: deleted_hash,
                                },
                                None,
                                None,
                            ));
                            orig_filename
                        }
                    };

                    if conflict_copy.conflict_of.is_some() {
                        self.host.notify_conflict(ConflictRecord {
                            conflict_note_id: conflict_copy.id,
                            original_note_id: id,
                            original_filename: resolved_orig_filename,
                            conflict_filename: conflict_copy.filename,
                            kind: conflict_copy.kind,
                            peer_name: Some(remote_peer_name.clone()),
                            detected_at: now,
                        });
                        summary.conflicts_created += 1;
                    }
                }
            }
        }

        // 4. Push local winners, clean merges, tombstones, and conflict copies in parallel
        let mut push_set = JoinSet::new();
        for (item, bytes, base_snapshot) in pushes {
            #[cfg(feature = "test-hooks")]
            let _ = BEFORE_PUSH.try_with(|edit| edit(&item));
            let c = conn.clone();
            push_set.spawn(async move {
                let (mut s, mut r) = c
                    .open_bi()
                    .await
                    .map_err(|e| DomainError::SyncFailure(format!("push stream open: {e}")))?;
                write_frame(
                    &mut s,
                    &SyncStreamCommand::PushEntry {
                        item,
                        bytes,
                        base_snapshot,
                    },
                )
                .await?;
                let _ = s.finish();
                let reply: SyncStreamReply = read_frame(&mut r).await?;
                match reply {
                    SyncStreamReply::Ack => Ok(()),
                    SyncStreamReply::Error(msg) => Err(DomainError::SyncFailure(msg)),
                    SyncStreamReply::FileData { .. } => Err(DomainError::SyncFailure(
                        "unexpected FileData for PushEntry".to_owned(),
                    )),
                }
            });
        }
        while let Some(joined) = push_set.join_next().await {
            joined
                .map_err(|e| DomainError::SyncFailure(format!("push task panicked: {e}")))?
                .map_err(|err| self.classify_sync_stream_error(target_peer_id, err))?;
            summary.files_pushed += 1;
        }

        // Only advance `base_snapshot` AFTER the peer acknowledged the push.
        // Advance even if the user kept typing locally while the push was in flight:
        // the pushed revision is the exact common ancestor between the peer and our newer edit.
        for pending in post_push_bases {
            if let Ok(Some(mut live)) = self.host.get_sync_entry(pending.id)
                && !live.is_deleted
                && snapshot_hash(&live) == pending.prev_base_hash
            {
                let new_hash = *blake3::hash(&pending.new_base).as_bytes();
                if pending.prev_base_hash != Some(new_hash) {
                    live.base_snapshot = Some(pending.new_base);
                    let _ = self.host.update_sync_meta(&live);
                }
            }
        }

        // Signal clean session close
        let (mut d_send, mut d_recv) = conn.open_bi().await.map_err(|e| {
            self.classify_sync_stream_error(
                target_peer_id,
                DomainError::SyncFailure(format!("done stream open: {e}")),
            )
        })?;
        write_frame(&mut d_send, &SyncStreamCommand::Done)
            .await
            .map_err(|err| self.classify_sync_stream_error(target_peer_id, err))?;
        let _ = d_send.finish();
        let _: SyncStreamReply = read_frame(&mut d_recv)
            .await
            .map_err(|err| self.classify_sync_stream_error(target_peer_id, err))?;
        conn.close(0u32.into(), b"sync-complete");

        self.host.mark_peer_synced(target_peer_id, Utc::now())?;
        Ok(summary)
    }

    /// Gracefully closes the `iroh` endpoint and stops mDNS discovery & accept loops.
    pub async fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        self.endpoint.close().await;
    }

    // -------------------------------------------------------------------------
    // Incoming connection accept loop & Zero-Trust handlers
    // -------------------------------------------------------------------------

    fn spawn_accept_loop(self: &Arc<Self>, mut shutdown_rx: watch::Receiver<bool>) {
        let node = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    incoming = node.endpoint.accept() => {
                        let Some(incoming) = incoming else { break; };
                        let node_for_conn = Arc::clone(&node);
                        tokio::spawn(async move {
                            match incoming.await {
                                Ok(conn) => {
                                    if let Err(err) = node_for_conn.handle_incoming_connection(conn).await {
                                        debug!("incoming LAN connection ended: {err}");
                                    }
                                }
                                Err(err) => debug!("incoming QUIC handshake failed: {err}"),
                            }
                        });
                    }
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                }
            }
        });
    }

    async fn handle_incoming_connection(
        &self,
        conn: iroh::endpoint::Connection,
    ) -> DomainResult<()> {
        let alpn = conn.alpn().to_vec();
        let remote_id_str = conn.remote_id().to_string();
        let remote_peer_id = PeerId::new(remote_id_str.clone())?;

        if alpn == SYNC_ALPN {
            // ZERO-TRUST ACCEPTANCE:
            // Immediately close connection if EndpointId is not pinned in peers.toml!
            if !self.host.is_peer_paired(&remote_peer_id)? {
                warn!("rejecting unpaired sync peer {remote_peer_id}");
                conn.close(1u32.into(), b"unpaired-peer");
                return Err(DomainError::AccessDenied(format!(
                    "rejected unpaired sync peer {remote_peer_id}"
                )));
            }
            return self.handle_sync_responder(conn, &remote_peer_id).await;
        }

        if alpn == PAIR_ALPN {
            return self.handle_pair_responder(conn, remote_peer_id).await;
        }

        conn.close(2u32.into(), b"unknown-alpn");
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    async fn handle_pair_responder(
        &self,
        conn: iroh::endpoint::Connection,
        remote_peer_id: PeerId,
    ) -> DomainResult<()> {
        let server_id = self.endpoint.id().to_string();
        let client_id = remote_peer_id.as_str().to_owned();
        let exporter = export_pairing_keying_material(&conn, &client_id, &server_id)?;

        let (mut send, mut recv) = conn
            .accept_bi()
            .await
            .map_err(|e| DomainError::SyncFailure(format!("pair accept_bi failed: {e}")))?;
        let hello: PairClientHello = read_frame(&mut recv).await?;

        match hello {
            PairClientHello::Qr {
                device_name,
                device_kind,
                client_nonce,
                client_mac,
            } => {
                let maybe_secret = self
                    .pairing
                    .lock()
                    .ok()
                    .and_then(|g| g.qr.as_ref().filter(|s| s.is_valid()).map(|s| s.secret));
                let Some(secret) = maybe_secret else {
                    write_frame(
                        &mut send,
                        &PairServerReply::Rejected {
                            reason: "no active QR pairing session".to_owned(),
                        },
                    )
                    .await?;
                    let _ = send.finish();
                    wait_peer_close(&conn).await;
                    return Ok(());
                };

                let expected_client = compute_qr_mac(
                    &secret,
                    b"client",
                    &exporter,
                    &client_id,
                    &server_id,
                    &client_nonce,
                )?;
                if !ct_eq_32(&expected_client, &client_mac) {
                    write_frame(
                        &mut send,
                        &PairServerReply::Rejected {
                            reason: "invalid QR authentication tag".to_owned(),
                        },
                    )
                    .await?;
                    let _ = send.finish();
                    wait_peer_close(&conn).await;
                    return Ok(());
                }

                let server_mac = compute_qr_mac(
                    &secret,
                    b"server",
                    &exporter,
                    &client_id,
                    &server_id,
                    &client_nonce,
                )?;
                self.record_live_connection(
                    conn.remote_id(),
                    extract_connection_addrs(&conn),
                    Some(device_name.clone()),
                    Some(device_kind),
                );
                self.host
                    .record_paired_peer(remote_peer_id, device_name, device_kind)?;
                if let Ok(mut guard) = self.pairing.lock() {
                    guard.qr = None;
                }
                write_frame(
                    &mut send,
                    &PairServerReply::QrAccepted {
                        device_name: self.host.device_name(),
                        device_kind: self.host.device_kind(),
                        server_mac,
                    },
                )
                .await?;
                let _ = send.finish();
                wait_peer_close(&conn).await;
            }
            PairClientHello::PinStart {
                device_name,
                device_kind,
                spake_msg,
            } => {
                let maybe_pin = self.pairing.lock().ok().and_then(|g| {
                    g.pin
                        .as_ref()
                        .filter(|s| s.is_valid())
                        .map(|s| s.pin.clone())
                });
                let Some(pin) = maybe_pin else {
                    write_frame(
                        &mut send,
                        &PairServerReply::Rejected {
                            reason: "no active PIN pairing session (or expired/rate-limited)"
                                .to_owned(),
                        },
                    )
                    .await?;
                    let _ = send.finish();
                    wait_peer_close(&conn).await;
                    return Ok(());
                };

                let (spake_state, server_spake_msg) =
                    spake2_start_server(&pin, &client_id, &server_id);
                let Ok(shared_key) = spake_state.finish(&spake_msg) else {
                    self.record_pin_failure();
                    write_frame(
                        &mut send,
                        &PairServerReply::Rejected {
                            reason: "invalid SPAKE2 message".to_owned(),
                        },
                    )
                    .await?;
                    let _ = send.finish();
                    wait_peer_close(&conn).await;
                    return Ok(());
                };

                let server_confirm_mac = compute_spake2_confirm_mac(
                    &shared_key,
                    b"server",
                    &exporter,
                    &client_id,
                    &server_id,
                )?;
                write_frame(
                    &mut send,
                    &PairServerReply::PinStep {
                        device_name: self.host.device_name(),
                        device_kind: self.host.device_kind(),
                        spake_msg: server_spake_msg,
                        server_confirm_mac,
                    },
                )
                .await?;

                let Ok(confirm) = read_frame::<_, PairClientConfirm>(&mut recv).await else {
                    self.record_pin_failure();
                    return Ok(());
                };
                let expected_client_mac = compute_spake2_confirm_mac(
                    &shared_key,
                    b"client",
                    &exporter,
                    &client_id,
                    &server_id,
                )?;
                if !ct_eq_32(&expected_client_mac, &confirm.client_confirm_mac) {
                    self.record_pin_failure();
                    write_frame(
                        &mut send,
                        &PairServerFinal {
                            accepted: false,
                            reason: Some("invalid pairing PIN".to_owned()),
                        },
                    )
                    .await?;
                    let _ = send.finish();
                    wait_peer_close(&conn).await;
                    return Ok(());
                }

                self.record_live_connection(
                    conn.remote_id(),
                    extract_connection_addrs(&conn),
                    Some(device_name.clone()),
                    Some(device_kind),
                );
                self.host
                    .record_paired_peer(remote_peer_id, device_name, device_kind)?;
                if let Ok(mut guard) = self.pairing.lock() {
                    guard.pin = None;
                }
                write_frame(
                    &mut send,
                    &PairServerFinal {
                        accepted: true,
                        reason: None,
                    },
                )
                .await?;
                let _ = send.finish();
                wait_peer_close(&conn).await;
            }
        }
        Ok(())
    }

    fn record_pin_failure(&self) {
        if let Ok(mut guard) = self.pairing.lock()
            && let Some(session) = guard.pin.as_mut()
        {
            session.record_failed_attempt();
            if !session.is_valid() {
                guard.pin = None;
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn handle_sync_responder(
        &self,
        conn: iroh::endpoint::Connection,
        remote_peer_id: &PeerId,
    ) -> DomainResult<()> {
        // Stream 0: ManifestRequest -> ManifestResponse
        let (mut m_send, mut m_recv) = conn
            .accept_bi()
            .await
            .map_err(|e| DomainError::SyncFailure(format!("manifest accept_bi failed: {e}")))?;
        let req: ManifestRequest = match read_frame(&mut m_recv).await {
            Ok(req) => req,
            Err(err) => {
                // If a newer/older peer sent an incompatible wire schema (for example, an
                // unknown NoteKind variant), reply with our protocol version before closing so
                // the peer shows a clear upgrade prompt instead of "connection lost".
                let incompatible = ManifestResponse {
                    protocol_version: SYNC_PROTOCOL_VERSION,
                    device_name: self.host.device_name(),
                    device_kind: self.host.device_kind(),
                    entries: Vec::new(),
                    busy: false,
                };
                let _ = write_frame(&mut m_send, &incompatible).await;
                let _ = m_send.finish();
                wait_peer_close(&conn).await;
                return Err(err);
            }
        };
        if req.protocol_version != SYNC_PROTOCOL_VERSION {
            let incompatible = ManifestResponse {
                protocol_version: SYNC_PROTOCOL_VERSION,
                device_name: self.host.device_name(),
                device_kind: self.host.device_kind(),
                entries: Vec::new(),
                busy: false,
            };
            let _ = write_frame(&mut m_send, &incompatible).await;
            let _ = m_send.finish();
            wait_peer_close(&conn).await;
            return Err(DomainError::SyncFailure(format!(
                "unsupported sync protocol version: {} (expected {SYNC_PROTOCOL_VERSION})",
                req.protocol_version
            )));
        }

        // Deterministic simultaneous-sync tie-breaker:
        // Hold per-peer sync lock across the entire responder session so an incoming sync
        // and outgoing sync for the same peer NEVER overlap. To avoid deadlock when both
        // peers dial simultaneously, the higher PeerId never blocks - it replies `busy: true`
        // so the lower PeerId releases its lock and lets the higher PeerId's sync complete first!
        let peer_lock = self.peer_sync_lock(remote_peer_id)?;
        let local_device_name = self.host.device_name();
        let _responder_guard = if self.local_peer_id().as_str() > remote_peer_id.as_str() {
            if let Ok(guard) = Arc::clone(&peer_lock).try_lock_owned() {
                guard
            } else {
                let busy_resp = ManifestResponse {
                    protocol_version: SYNC_PROTOCOL_VERSION,
                    device_name: local_device_name,
                    device_kind: self.host.device_kind(),
                    entries: Vec::new(),
                    busy: true,
                };
                write_frame(&mut m_send, &busy_resp).await?;
                let _ = m_send.finish();
                wait_peer_close(&conn).await;
                return Ok(());
            }
        } else {
            Arc::clone(&peer_lock).lock_owned().await
        };

        let remote_peer_name = req.device_name.clone();
        let mut remote_manifest: HashMap<NoteId, ManifestItem> = HashMap::new();
        for item in req.entries {
            let _ = self.host.receive_hlc(item.hlc);
            remote_manifest.insert(item.id, item);
        }

        let local_entries = self.host.list_sync_entries()?;
        let sent_manifest: HashMap<NoteId, SyncEntry> =
            local_entries.iter().cloned().map(|e| (e.id, e)).collect();

        // Populate missing `base_snapshot` immediately for NoOp-converged entries so future
        // sequential edits fast-forward cleanly regardless of which peer initiates!
        for local in &local_entries {
            if !local.is_deleted
                && !local.kind.is_attachment()
                && local.base_snapshot.is_none()
                && let Some(remote) = remote_manifest.get(&local.id)
                && !remote.is_deleted
                && remote.content_hash == local.content_hash
                && let Ok(bytes) = self.host.read_file_bytes(&local.filename)
                && *blake3::hash(&bytes).as_bytes() == local.content_hash
            {
                let mut updated = local.clone();
                updated.base_snapshot = Some(bytes);
                let _ = self.host.update_sync_meta(&updated);
            }
        }

        let resp = ManifestResponse {
            protocol_version: SYNC_PROTOCOL_VERSION,
            device_name: local_device_name.clone(),
            device_kind: self.host.device_kind(),
            entries: local_entries.iter().map(entry_to_manifest_item).collect(),
            busy: false,
        };
        write_frame(&mut m_send, &resp).await?;
        let _ = m_send.finish();

        // Track served files (to advance responder `base_snapshot` on clean Done) and
        // pushed IDs so we never confuse a pulled file with a pushed replacement.
        let mut served_files: HashMap<NoteId, ServedFile> = HashMap::new();
        let mut pushed_ids: HashSet<NoteId> = HashSet::new();

        // Subsequent streams: serve FetchFile / PushEntry until Done
        loop {
            let Ok((mut send, mut recv)) = conn.accept_bi().await else {
                break;
            };
            let cmd: SyncStreamCommand = match read_frame(&mut recv).await {
                Ok(cmd) => cmd,
                Err(_) => break,
            };
            match cmd {
                SyncStreamCommand::FetchFile { id } => {
                    let found = self.host.get_sync_entry(id)?;
                    let reply = match found {
                        Some(entry) if !entry.is_deleted => {
                            match self.host.read_file_bytes(&entry.filename) {
                                Ok(bytes) => {
                                    let served_hash = *blake3::hash(&bytes).as_bytes();
                                    let prev_base_hash = snapshot_hash(&entry);
                                    if !entry.kind.is_attachment() {
                                        served_files.insert(
                                            id,
                                            ServedFile {
                                                served_hash,
                                                prev_base_hash,
                                                bytes: bytes.clone(),
                                            },
                                        );
                                    }
                                    let mut item = entry_to_manifest_item(&entry);
                                    item.content_hash = served_hash;
                                    SyncStreamReply::FileData {
                                        item,
                                        bytes: Some(bytes),
                                    }
                                }
                                Err(err) => SyncStreamReply::Error(err.to_string()),
                            }
                        }
                        Some(entry) => SyncStreamReply::FileData {
                            item: entry_to_manifest_item(&entry),
                            bytes: None,
                        },
                        None => SyncStreamReply::Error(format!("note {id} not found")),
                    };
                    write_frame(&mut send, &reply).await?;
                    let _ = send.finish();
                }
                SyncStreamCommand::PushEntry {
                    item,
                    bytes,
                    base_snapshot,
                } => {
                    let _ = self.host.receive_hlc(item.hlc);
                    pushed_ids.insert(item.id);
                    let res = self.apply_responder_push(
                        &sent_manifest,
                        &local_device_name,
                        remote_peer_id,
                        &remote_peer_name,
                        &item,
                        bytes,
                        base_snapshot,
                    );
                    match res {
                        Ok(()) => write_frame(&mut send, &SyncStreamReply::Ack).await?,
                        Err(err) => {
                            write_frame(&mut send, &SyncStreamReply::Error(err.to_string()))
                                .await?;
                        }
                    }
                    let _ = send.finish();
                }
                SyncStreamCommand::Done => {
                    // Responder served `FetchFile` and initiator accepted it without pushing back ->
                    // advance responder's `base_snapshot` to the served revision even if the user
                    // kept typing locally while the round was in flight (served revision is now the
                    // exact common ancestor between the initiator and our newer local edit!).
                    for (id, served) in served_files {
                        if pushed_ids.contains(&id) {
                            continue;
                        }
                        if let Ok(Some(mut live)) = self.host.get_sync_entry(id)
                            && !live.is_deleted
                            && snapshot_hash(&live) == served.prev_base_hash
                            && served.prev_base_hash != Some(served.served_hash)
                        {
                            live.base_snapshot = Some(served.bytes);
                            let _ = self.host.update_sync_meta(&live);
                        }
                    }
                    // Record the authenticated peer's live QUIC address and sync timestamp BEFORE
                    // sending Done Ack so both peers observe updated state immediately on completion.
                    self.record_live_connection(
                        conn.remote_id(),
                        extract_connection_addrs(&conn),
                        Some(req.device_name.clone()),
                        Some(req.device_kind),
                    );
                    self.host.mark_peer_synced(remote_peer_id, Utc::now())?;
                    write_frame(&mut send, &SyncStreamReply::Ack).await?;
                    let _ = send.finish();
                    wait_peer_close(&conn).await;
                    break;
                }
            }
        }
        Ok(())
    }

    /// Compare-and-swap guard on incoming `PushEntry`: prevents overwriting local edits made
    /// while a sync round was in flight (or during simultaneous bidirectional sync).
    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    fn apply_responder_push(
        &self,
        sent_manifest: &HashMap<NoteId, SyncEntry>,
        local_device_name: &str,
        remote_peer_id: &PeerId,
        remote_peer_name: &str,
        item: &ManifestItem,
        bytes: Option<Vec<u8>>,
        base_snapshot: Option<Vec<u8>>,
    ) -> DomainResult<()> {
        let mut current_live = self.host.get_sync_entry(item.id)?;
        let live_bytes_owned = match current_live.as_mut() {
            Some(l) if !l.is_deleted => match self.host.read_file_bytes(&l.filename) {
                Ok(raw) => {
                    l.content_hash = *blake3::hash(&raw).as_bytes();
                    Some(raw)
                }
                Err(_) => None,
            },
            _ => None,
        };

        let advertised = sent_manifest.get(&item.id);
        let drifted_in_flight = match (advertised, current_live.as_ref()) {
            (None, None) => false,
            (None, Some(_)) | (Some(_), None) => true,
            (Some(adv), Some(live)) => {
                adv.is_deleted != live.is_deleted
                    || adv.content_hash != live.content_hash
                    || adv.hlc != live.hlc
            }
        };

        if !drifted_in_flight {
            if item.is_deleted {
                if current_live
                    .as_ref()
                    .is_none_or(|e| !e.is_deleted || e.hlc < item.hlc)
                {
                    self.host.apply_synced_delete(
                        item.id,
                        item.kind,
                        &item.filename,
                        item.hlc,
                        item.base_hash,
                        Some(remote_peer_id),
                    )?;
                }
                return Ok(());
            }
            let Some(raw) = bytes else {
                return Err(DomainError::SyncFailure(
                    "PushEntry missing bytes for non-deleted note".to_owned(),
                ));
            };
            let incoming_hash = *blake3::hash(&raw).as_bytes();
            if let Some(mut live) = current_live
                && !live.is_deleted
                && live.content_hash == incoming_hash
                && live.filename == item.filename
            {
                if item.kind.is_attachment() {
                    if live.hlc < item.hlc {
                        live.hlc = item.hlc;
                        self.host.update_sync_meta(&live)?;
                    }
                    return Ok(());
                }
                let cur_base_hash = snapshot_hash(&live);
                let new_base = base_snapshot.or(Some(raw));
                let new_base_hash = new_base.as_deref().map(|b| *blake3::hash(b).as_bytes());
                if cur_base_hash != new_base_hash || live.hlc < item.hlc {
                    live.hlc = live.hlc.max(item.hlc);
                    live.base_snapshot = new_base;
                    self.host.update_sync_meta(&live)?;
                }
                return Ok(());
            }
            let next_base = if item.kind.is_attachment() {
                None
            } else {
                base_snapshot.or(Some(raw.clone()))
            };
            return self.host.apply_synced_file(
                item.id,
                item.kind,
                &item.filename,
                &raw,
                item.hlc,
                next_base,
                Some(remote_peer_id),
            );
        }

        // Responder's local state drifted while this sync was in flight!
        // Reconcile incoming push against LIVE local state instead of blindly overwriting.
        warn!(
            "mid-sync drift detected on responder for note {}; reconciling instead of overwriting",
            item.id
        );
        let remote_entry = SyncEntry {
            id: item.id,
            kind: item.kind,
            filename: item.filename.clone(),
            content_hash: if item.is_deleted {
                [0u8; 32]
            } else {
                bytes
                    .as_deref()
                    .map_or(item.content_hash, |b| *blake3::hash(b).as_bytes())
            },
            hlc: item.hlc,
            is_deleted: item.is_deleted,
            base_snapshot: None,
        };
        let now = Utc::now();
        let next_hlc = self.host.next_hlc();
        let outcome = reconcile_note(
            current_live
                .as_ref()
                .map(|l| (l, live_bytes_owned.as_deref())),
            Some((&remote_entry, bytes.as_deref())),
            item.base_hash,
            local_device_name,
            remote_peer_name,
            next_hlc,
            now,
            self.host.as_ref(),
        )?;

        match outcome {
            ReconcileOutcome::NoOp { update_base } => {
                if let (Some(mut l), Some(base)) = (current_live, update_base) {
                    l.base_snapshot = Some(base);
                    self.host.update_sync_meta(&l)?;
                }
            }
            ReconcileOutcome::PushLocal => {
                // Keep our newer local live revision intact; next sync will push it cleanly!
                // If remote sent a base_snapshot that matches what remote had, keep our existing base.
            }
            ReconcileOutcome::AcceptRemoteFile {
                filename,
                bytes: accepted,
                hlc,
            } => {
                self.host.apply_synced_file(
                    item.id,
                    item.kind,
                    &filename,
                    &accepted,
                    hlc,
                    base_snapshot.or(Some(accepted.clone())),
                    Some(remote_peer_id),
                )?;
            }
            ReconcileOutcome::AcceptRemoteDelete { hlc } => {
                let filename = current_live
                    .as_ref()
                    .map_or_else(|| item.filename.clone(), |l| l.filename.clone());
                self.host.apply_synced_delete(
                    item.id,
                    item.kind,
                    &filename,
                    hlc,
                    item.base_hash,
                    Some(remote_peer_id),
                )?;
            }
            ReconcileOutcome::CleanMerge {
                filename,
                merged_bytes,
                hlc,
            } => {
                // Keep incoming `bytes` (what initiator holds) as base_snapshot so next sync
                // fast-forwards initiator cleanly to `merged_bytes`! Pass `source_peer: None`
                // so auto-sync pushes the newly merged revision back to the initiator.
                self.host.apply_synced_file(
                    item.id,
                    item.kind,
                    &filename,
                    &merged_bytes,
                    hlc,
                    bytes.or_else(|| Some(merged_bytes.clone())),
                    None,
                )?;
            }
            ReconcileOutcome::ConflictPreserved {
                primary,
                conflict_copy,
            } => {
                let orig_filename = current_live
                    .as_ref()
                    .map_or_else(|| item.filename.clone(), |l| l.filename.clone());
                self.host.apply_synced_file(
                    conflict_copy.id,
                    conflict_copy.kind,
                    &conflict_copy.filename,
                    &conflict_copy.bytes,
                    conflict_copy.hlc,
                    Some(conflict_copy.bytes.clone()),
                    None,
                )?;
                let resolved_orig = match primary {
                    PrimaryAfterConflict::KeepLocalAndPush { hlc } => {
                        if let Some(local_bytes) = live_bytes_owned {
                            self.host.apply_synced_file(
                                item.id,
                                item.kind,
                                &orig_filename,
                                &local_bytes,
                                hlc,
                                bytes.or_else(|| Some(local_bytes.clone())),
                                None,
                            )?;
                        }
                        orig_filename
                    }
                    PrimaryAfterConflict::AcceptRemoteAndPush {
                        filename,
                        bytes: accepted,
                        hlc,
                    } => {
                        self.host.apply_synced_file(
                            item.id,
                            item.kind,
                            &filename,
                            &accepted,
                            hlc,
                            Some(accepted.clone()),
                            Some(remote_peer_id),
                        )?;
                        filename
                    }
                    PrimaryAfterConflict::DeleteOriginal { hlc, deleted_hash } => {
                        self.host.apply_synced_delete(
                            item.id,
                            item.kind,
                            &orig_filename,
                            hlc,
                            deleted_hash,
                            None,
                        )?;
                        orig_filename
                    }
                };
                if conflict_copy.conflict_of.is_some() {
                    self.host.notify_conflict(ConflictRecord {
                        conflict_note_id: conflict_copy.id,
                        original_note_id: item.id,
                        original_filename: resolved_orig,
                        conflict_filename: conflict_copy.filename,
                        kind: conflict_copy.kind,
                        peer_name: Some(remote_peer_name.to_owned()),
                        detected_at: now,
                    });
                }
            }
        }
        Ok(())
    }

    /// LAN routes can coexist with an explicitly configured private network route.
    #[must_use]
    pub fn discovered_addrs(&self, peer: &PeerId) -> Vec<SocketAddr> {
        let now = Instant::now();
        EndpointId::from_str(peer.as_str())
            .ok()
            .and_then(|id| {
                self.discovered
                    .read()
                    .ok()?
                    .get(&id)
                    .filter(|p| p.is_live(now))
                    .map(|p| p.addrs.clone())
            })
            .unwrap_or_default()
    }

    fn resolve_endpoint_addr(
        &self,
        peer_id: &PeerId,
        explicit_addrs: Option<Vec<SocketAddr>>,
    ) -> DomainResult<EndpointAddr> {
        let endpoint_id = EndpointId::from_str(peer_id.as_str())
            .map_err(|e| DomainError::InvalidInput(format!("invalid Ed25519 EndpointId: {e}")))?;

        let addrs = if let Some(list) = explicit_addrs {
            list
        } else {
            self.discovered_addrs(peer_id)
        };

        if addrs.is_empty() {
            Ok(EndpointAddr::new(endpoint_id))
        } else {
            Ok(EndpointAddr::from_parts(
                endpoint_id,
                addrs.into_iter().map(TransportAddr::Ip),
            ))
        }
    }
}

fn is_transport_disconnect(err: &DomainError) -> bool {
    let DomainError::SyncFailure(msg) = err else {
        return false;
    };
    let lower = msg.to_ascii_lowercase();
    lower.contains("connection lost")
        || lower.contains("early eof")
        || lower.contains("unexpected eof")
        || lower.contains("stopped")
        || lower.contains("connection closed")
        || lower.contains("application closed")
        || lower.contains("locally closed")
        || lower.contains("reset by peer")
        || lower.contains("broken pipe")
        || lower.contains("timed out")
        || lower.contains("stream open")
}

fn extract_connection_addrs(conn: &iroh::endpoint::Connection) -> Vec<SocketAddr> {
    let mut selected = Vec::new();
    let mut others = Vec::new();
    for path in conn.paths().iter() {
        if let TransportAddr::Ip(addr) = path.remote_addr() {
            let addr = *addr;
            if path.is_selected() {
                if !selected.contains(&addr) {
                    selected.push(addr);
                }
            } else if !others.contains(&addr) {
                others.push(addr);
            }
        }
    }
    for addr in others {
        if !selected.contains(&addr) {
            selected.push(addr);
        }
    }
    selected
}

async fn bind_lan_endpoint(secret_seed: [u8; 32]) -> DomainResult<Endpoint> {
    let secret_key = SecretKey::from_bytes(&secret_seed);
    let alpns = vec![SYNC_ALPN.to_vec(), PAIR_ALPN.to_vec()];
    let preferred_builder = Endpoint::builder(presets::Minimal)
        .secret_key(secret_key.clone())
        .alpns(alpns.clone())
        .clear_ip_transports()
        .bind_addr(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, DEFAULT_LAN_PORT));
    if let Ok(builder) = preferred_builder {
        match builder.bind().await {
            Ok(ep) => return Ok(ep),
            Err(err) => {
                debug!(
                    "default LAN port {DEFAULT_LAN_PORT} unavailable ({err}); falling back to ephemeral port"
                );
            }
        }
    }
    Endpoint::builder(presets::Minimal)
        .secret_key(secret_key)
        .alpns(alpns)
        .bind()
        .await
        .map_err(|e| DomainError::SyncFailure(format!("failed to bind iroh LAN endpoint: {e}")))
}

fn entry_to_manifest_item(entry: &SyncEntry) -> ManifestItem {
    ManifestItem {
        id: entry.id,
        kind: entry.kind,
        filename: entry.filename.clone(),
        content_hash: if entry.is_deleted {
            [0; 32]
        } else {
            entry.content_hash
        },
        hlc: entry.hlc,
        is_deleted: entry.is_deleted,
        base_hash: snapshot_hash(entry),
    }
}

fn export_pairing_keying_material(
    conn: &iroh::endpoint::Connection,
    client_id: &str,
    server_id: &str,
) -> DomainResult<[u8; 32]> {
    let mut exporter = [0u8; 32];
    let context = format!("{client_id}|{server_id}");
    conn.export_keying_material(&mut exporter, TLS_EXPORTER_LABEL, context.as_bytes())
        .map_err(|e| {
            DomainError::CryptoFailure(format!("TLS 1.3 session keying export failed: {e:?}"))
        })?;
    Ok(exporter)
}

async fn wait_peer_close(conn: &iroh::endpoint::Connection) {
    let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
}

fn encode_mdns_user_data(kind: DeviceKind, name: &str) -> Option<UserData> {
    let prefix = match kind {
        DeviceKind::Desktop => "d|",
        DeviceKind::Mobile => "m|",
    };
    let clean: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    if clean.is_empty() {
        return None;
    }
    let payload = format!("{prefix}{clean}");
    UserData::try_from(payload).ok()
}

fn decode_mdns_user_data(raw: &str) -> Option<(DeviceKind, String)> {
    let (kind, rest) = if let Some(rest) = raw.strip_prefix("m|") {
        (DeviceKind::Mobile, rest)
    } else {
        let rest = raw.strip_prefix("d|")?;
        (DeviceKind::Desktop, rest)
    };
    let name = rest.trim();
    if name.is_empty() {
        return None;
    }
    Some((kind, name.to_owned()))
}

/// Picks the cleanest LAN IP address to display (preferring private RFC1918 IPv4).
#[must_use]
/// Returns `true` for loopback, VPN tunnels, container bridges, and virtual NICs whose
/// addresses should not masquerade as the host's physical LAN IP in Sync UIs.
#[cfg(any(target_os = "linux", test))]
fn is_virtual_or_vpn_iface(iface: &str) -> bool {
    let lower = iface.to_ascii_lowercase();
    lower == "lo"
        || [
            "hadal",
            "wg",
            "tun",
            "tap",
            "tailscale",
            "utun",
            "mullvad",
            "nord",
            "proton",
            "docker",
            "br-",
            "veth",
            "virbr",
            "podman",
            "cni",
            "flannel",
            "lxc",
            "incus",
            "kube",
            "waydroid",
            "zt",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

/// Parses `/proc/net/route` text and returns a routable LAN probe IP (default gateway on the
/// best physical interface, falling back to a physical subnet address) for non-sending UDP lookup.
#[cfg(any(target_os = "linux", test))]
fn parse_linux_lan_probe_target(route_table: &str) -> Option<std::net::Ipv4Addr> {
    let mut best_gw: Option<(u32, std::net::Ipv4Addr)> = None;
    let mut best_subnet: Option<(u32, std::net::Ipv4Addr)> = None;

    for line in route_table.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 8 {
            continue;
        }
        let iface = cols[0];
        if is_virtual_or_vpn_iface(iface) {
            continue;
        }
        let Ok(dest) = u32::from_str_radix(cols[1], 16) else {
            continue;
        };
        let Ok(gw) = u32::from_str_radix(cols[2], 16) else {
            continue;
        };
        let Ok(flags) = u32::from_str_radix(cols[3], 16) else {
            continue;
        };
        let Ok(metric) = cols[6].parse::<u32>() else {
            continue;
        };
        // Require RTF_UP (0x1).
        if (flags & 0x1) == 0 {
            continue;
        }
        // `/proc/net/route` encodes IPv4 addresses in host byte order (little-endian on x86_64/arm64).
        if dest == 0 && gw != 0 {
            let gw_ip = std::net::Ipv4Addr::from(gw.to_ne_bytes());
            if !gw_ip.is_loopback()
                && !gw_ip.is_unspecified()
                && best_gw.is_none_or(|(m, _)| metric < m)
            {
                best_gw = Some((metric, gw_ip));
            }
        } else if dest != 0 {
            let mut octets = dest.to_ne_bytes();
            if octets[3] == 0 {
                octets[3] = 1;
            }
            let sub_ip = std::net::Ipv4Addr::from(octets);
            if sub_ip.is_private() && best_subnet.is_none_or(|(m, _)| metric < m) {
                best_subnet = Some((metric, sub_ip));
            }
        }
    }

    best_gw.or(best_subnet).map(|(_, ip)| ip)
}

#[cfg(target_os = "linux")]
fn detect_linux_physical_lan_ip() -> Option<std::net::Ipv4Addr> {
    let table = std::fs::read_to_string("/proc/net/route").ok()?;
    let target = parse_linux_lan_probe_target(&table)?;
    // UDP connect performs a pure kernel route lookup without transmitting any packets.
    let sock = std::net::UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    sock.connect((target, 9)).ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_unspecified() => Some(v4),
        _ => None,
    }
}

fn is_likely_container_bridge_v4(v4: std::net::Ipv4Addr) -> bool {
    let [a, b, c, d] = v4.octets();
    a == 172 && (17..=31).contains(&b) && c == 0 && d == 1
}

fn is_cgnat_v4(v4: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = v4.octets();
    a == 100 && (64..=127).contains(&b)
}

/// Picks the best LAN IP for UI display from a set of advertised socket addresses.
///
/// Prefers `192.168.0.0/16` (typical home/office LAN) ahead of non-Docker `172.16.0.0/12`,
/// `10.0.0.0/8` (often occupied by VPN tunnels like `10.14.0.2`), and `100.64.0.0/10` CGNAT.
#[must_use]
pub fn pick_display_ip(addrs: &[SocketAddr]) -> Option<String> {
    let mut best: Option<(u8, IpAddr)> = None;
    for addr in addrs {
        let ip = addr.ip();
        if ip.is_loopback() || ip.is_unspecified() {
            continue;
        }
        let rank = match ip {
            IpAddr::V4(v4) if v4.octets()[0] == 192 && v4.octets()[1] == 168 => 0,
            IpAddr::V4(v4)
                if v4.octets()[0] == 172
                    && (16..=31).contains(&v4.octets()[1])
                    && !is_likely_container_bridge_v4(v4) =>
            {
                1
            }
            IpAddr::V4(v4) if v4.octets()[0] == 10 => 2,
            IpAddr::V4(v4) if is_cgnat_v4(v4) => 3,
            IpAddr::V4(v4) if !v4.is_link_local() => 4,
            IpAddr::V4(_) => 5,
            IpAddr::V6(v6) if (v6.segments()[0] & 0xfe00) == 0xfc00 => 6,
            IpAddr::V6(_) => 7,
        };
        if best.is_none_or(|(r, _)| rank < r) {
            best = Some((rank, ip));
        }
    }
    best.map(|(_, ip)| ip.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mdns_user_data_round_trips_kind_and_name() {
        let encoded = encode_mdns_user_data(DeviceKind::Mobile, "Amber Otter").expect("encode");
        let (kind, name) = decode_mdns_user_data(encoded.as_ref()).expect("decode");
        assert_eq!(kind, DeviceKind::Mobile);
        assert_eq!(name, "Amber Otter");

        let desktop = encode_mdns_user_data(DeviceKind::Desktop, "soulis-cachyos").expect("encode");
        let (dkind, dname) = decode_mdns_user_data(desktop.as_ref()).expect("decode");
        assert_eq!(dkind, DeviceKind::Desktop);
        assert_eq!(dname, "soulis-cachyos");
    }

    #[test]
    fn pick_display_ip_prefers_real_lan_ipv4_over_vpn_docker_tailscale_and_ipv6() {
        let addrs: Vec<SocketAddr> = vec![
            "[::1]:42771".parse().expect("addr"),
            "127.0.0.1:42771".parse().expect("addr"),
            "10.14.0.2:42771".parse().expect("addr"),
            "100.115.3.7:42771".parse().expect("addr"),
            "172.17.0.1:42771".parse().expect("addr"),
            "[fe80::1]:42771".parse().expect("addr"),
            "192.168.2.15:42771".parse().expect("addr"),
        ];
        assert_eq!(pick_display_ip(&addrs).as_deref(), Some("192.168.2.15"));
    }

    #[test]
    fn parse_linux_lan_probe_target_skips_vpn_and_docker_interfaces() {
        let sample = "\
Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT
hadal-wg\t00000000\t02000E0A\t0003\t0\t0\t50\t00000000\t0\t0\t0
docker0\t000011AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0
enp9s0\t00000000\t0102A8C0\t0003\t0\t0\t20100\t00000000\t0\t0\t0
enp9s0\t0002A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0
";
        assert_eq!(
            parse_linux_lan_probe_target(sample),
            Some(std::net::Ipv4Addr::new(192, 168, 2, 1))
        );
    }

    struct StubSyncHost {
        paired_peer: PeerId,
    }

    impl crate::merge::PublicDocCodec for StubSyncHost {
        fn parse(
            &self,
            _raw: &[u8],
            _fallback_filename: &str,
        ) -> DomainResult<crate::merge::ParsedPublicDoc> {
            Err(DomainError::SyncFailure("unused in stub".to_owned()))
        }

        fn serialize(&self, _doc: &crate::merge::ParsedPublicDoc) -> DomainResult<Vec<u8>> {
            Err(DomainError::SyncFailure("unused in stub".to_owned()))
        }
    }

    impl SyncVaultHost for StubSyncHost {
        fn device_name(&self) -> String {
            "Test Responder".to_owned()
        }

        fn device_kind(&self) -> DeviceKind {
            DeviceKind::Desktop
        }

        fn is_peer_paired(&self, peer_id: &PeerId) -> DomainResult<bool> {
            Ok(peer_id == &self.paired_peer)
        }

        fn record_paired_peer(&self, _: PeerId, _: String, _: DeviceKind) -> DomainResult<()> {
            Ok(())
        }

        fn mark_peer_synced(&self, _: &PeerId, _: chrono::DateTime<Utc>) -> DomainResult<()> {
            Ok(())
        }

        fn next_hlc(&self) -> aeronote_domain::Hlc {
            aeronote_domain::Hlc::new(1, 0, 1)
        }

        fn receive_hlc(&self, remote: aeronote_domain::Hlc) -> aeronote_domain::Hlc {
            remote
        }

        fn list_sync_entries(&self) -> DomainResult<Vec<SyncEntry>> {
            Ok(Vec::new())
        }

        fn get_sync_entry(&self, _: NoteId) -> DomainResult<Option<SyncEntry>> {
            Ok(None)
        }

        fn read_file_bytes(&self, _: &str) -> DomainResult<Vec<u8>> {
            Err(DomainError::SyncFailure("not found".to_owned()))
        }

        fn apply_synced_file(
            &self,
            _: NoteId,
            _: aeronote_domain::NoteKind,
            _: &str,
            _: &[u8],
            _: aeronote_domain::Hlc,
            _: Option<Vec<u8>>,
            _: Option<&PeerId>,
        ) -> DomainResult<()> {
            Ok(())
        }

        fn update_sync_meta(&self, _: &SyncEntry) -> DomainResult<()> {
            Ok(())
        }

        fn apply_synced_delete(
            &self,
            _: NoteId,
            _: aeronote_domain::NoteKind,
            _: &str,
            _: aeronote_domain::Hlc,
            _: Option<[u8; 32]>,
            _: Option<&PeerId>,
        ) -> DomainResult<()> {
            Ok(())
        }

        fn notify_conflict(&self, _: ConflictRecord) {}
    }

    #[tokio::test]
    async fn protocol_version_mismatch_replies_with_manifest_response() {
        let client_seed = [0x11u8; 32];
        let server_seed = [0x22u8; 32];
        let client_peer_id = peer_id_from_secret_seed(client_seed);

        let host = Arc::new(StubSyncHost {
            paired_peer: client_peer_id,
        });
        let server = LanSyncNode::start(server_seed, host, false)
            .await
            .expect("start server");

        let client_ep = Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::from_bytes(&client_seed))
            .bind()
            .await
            .expect("bind client");

        let server_id = EndpointId::from_str(server.local_peer_id().as_str()).expect("id");
        let addrs: Vec<TransportAddr> = server
            .direct_addrs()
            .into_iter()
            .map(TransportAddr::Ip)
            .collect();
        let conn = client_ep
            .connect(EndpointAddr::from_parts(server_id, addrs), SYNC_ALPN)
            .await
            .expect("connect");

        let (mut send, mut recv) = conn.open_bi().await.expect("open_bi");
        write_frame(
            &mut send,
            &ManifestRequest {
                protocol_version: 2,
                device_name: "Old Phone".to_owned(),
                device_kind: DeviceKind::Mobile,
                entries: Vec::new(),
            },
        )
        .await
        .expect("write v2 manifest");
        let _ = send.finish();

        let resp: ManifestResponse = read_frame(&mut recv)
            .await
            .expect("responder must reply with ManifestResponse instead of dropping stream");
        assert_eq!(resp.protocol_version, SYNC_PROTOCOL_VERSION);
        assert!(!resp.busy);

        conn.close(0u32.into(), b"protocol-mismatch");
        client_ep.close().await;
        server.shutdown().await;
    }

    #[test]
    fn mid_round_connection_drops_classify_as_transport_disconnects() {
        assert!(is_transport_disconnect(&DomainError::SyncFailure(
            "stream read length failed: connection lost".to_owned()
        )));
        assert!(is_transport_disconnect(&DomainError::SyncFailure(
            "stream read payload failed: early eof".to_owned()
        )));
        assert!(is_transport_disconnect(&DomainError::SyncFailure(
            "push stream open: connection closed".to_owned()
        )));
        assert!(!is_transport_disconnect(&DomainError::SyncFailure(
            "incompatible sync protocol version: 2".to_owned()
        )));
        assert!(!is_transport_disconnect(&DomainError::SyncFailure(
            "postcard decode error: unexpected tag".to_owned()
        )));
    }
}
