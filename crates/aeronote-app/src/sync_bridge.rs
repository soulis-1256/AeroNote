use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use aeronote_domain::{
    ConflictRecord, DeviceKind, DomainError, DomainResult, EngineEvent, Hlc, NoteId, NoteKind,
    PeerId, PeerInfo, SyncEntry, SyncMetadataStore, SyncState,
};
use aeronote_storage::{parse_markdown, serialize_markdown};
use aeronote_sync::{
    LanSyncNode, ParsedPublicDoc, PinPairingSession, PublicDocCodec, QrPairingSession,
    SyncRoundSummary, SyncVaultHost, prune_expired_tombstones,
};
use chrono::{DateTime, Utc};

use crate::config::PairedPeerRecord;
use crate::engine::AeroNoteEngine;

/// Fixed deterministic `NoteId` reserved for syncing `private/vault.key` across paired devices.
const VAULT_KEY_FILENAME: &str = "private/vault.key";

#[must_use]
pub(crate) fn vault_key_sync_id() -> NoteId {
    NoteId::from_uuid(uuid::Uuid::from_bytes([
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x01,
    ]))
}

/// Bridges `AeroNoteEngine` to `aeronote-sync`'s hexagonal `SyncVaultHost` port.
#[derive(Debug, Clone)]
pub struct EngineSyncHost {
    engine: AeroNoteEngine,
}

impl EngineSyncHost {
    /// Creates a new sync host adapter wrapping `engine`.
    #[must_use]
    pub const fn new(engine: AeroNoteEngine) -> Self {
        Self { engine }
    }
}

impl PublicDocCodec for EngineSyncHost {
    fn parse(&self, raw: &[u8], fallback_filename: &str) -> DomainResult<ParsedPublicDoc> {
        let text = std::str::from_utf8(raw).map_err(|e| {
            DomainError::StorageFailure(format!("non-UTF-8 markdown during sync: {e}"))
        })?;
        let parsed = parse_markdown(text, fallback_filename, Utc::now())?;
        Ok(ParsedPublicDoc {
            frontmatter: parsed.frontmatter,
            body: parsed.body,
        })
    }

    fn serialize(&self, doc: &ParsedPublicDoc) -> DomainResult<Vec<u8>> {
        serialize_markdown(&doc.frontmatter, &doc.body).map(String::into_bytes)
    }
}

impl SyncVaultHost for EngineSyncHost {
    fn device_name(&self) -> String {
        self.engine
            .device_identity()
            .map_or_else(|_| "AeroNote".to_owned(), |d| d.device_name)
    }

    fn device_kind(&self) -> DeviceKind {
        self.engine
            .device_identity()
            .map_or(DeviceKind::Desktop, |d| d.device_kind)
    }

    fn is_peer_paired(&self, peer_id: &PeerId) -> DomainResult<bool> {
        self.engine.is_peer_paired(peer_id)
    }

    fn record_paired_peer(
        &self,
        peer_id: PeerId,
        device_name: String,
        device_kind: DeviceKind,
    ) -> DomainResult<()> {
        let live_ip = self.engine.active_sync_node().and_then(|n| {
            n.discovered_peers()
                .into_iter()
                .find(|p| p.id == peer_id)
                .and_then(|p| p.local_ip)
        });
        self.engine.add_paired_peer(PairedPeerRecord {
            id: peer_id,
            name: device_name,
            device_kind,
            paired_at: Utc::now(),
            last_synced_at: None,
            last_ip: live_ip,
        })
    }

    fn mark_peer_synced(&self, peer_id: &PeerId, synced_at: DateTime<Utc>) -> DomainResult<()> {
        self.engine.reconcile_conflicts();
        self.engine.mark_peer_last_synced(peer_id, synced_at)
    }

    fn next_hlc(&self) -> Hlc {
        self.engine.next_hlc()
    }

    fn receive_hlc(&self, remote: Hlc) -> Hlc {
        self.engine.receive_hlc(remote)
    }

    fn list_sync_entries(&self) -> DomainResult<Vec<SyncEntry>> {
        self.engine.list_sync_entries()
    }

    fn get_sync_entry(&self, id: NoteId) -> DomainResult<Option<SyncEntry>> {
        self.engine.storage().get_sync_entry(id)
    }

    fn read_file_bytes(&self, filename: &str) -> DomainResult<Vec<u8>> {
        self.engine.storage().read_raw_relative(filename)
    }

    fn apply_synced_file(
        &self,
        id: NoteId,
        kind: NoteKind,
        filename: &str,
        bytes: &[u8],
        hlc: Hlc,
        base_snapshot: Option<Vec<u8>>,
        source_peer: Option<&PeerId>,
    ) -> DomainResult<()> {
        let _write = self.engine.inner.writes.lock();
        let storage = self.engine.storage();
        match kind {
            NoteKind::PublicMd => {
                storage.apply_synced_public_file(id, filename, bytes, hlc, base_snapshot)?;
                self.engine
                    .emit_from_sync(EngineEvent::NoteUpdated { id }, source_peer);
            }
            NoteKind::PrivateEnc => {
                // Opaque ciphertext (or `private/vault.key`) synced safely even while Private Vault is locked!
                let hash = storage.write_synced_private_file(filename, bytes)?;
                storage.upsert_sync_entry(&SyncEntry {
                    id,
                    kind,
                    filename: filename.to_owned(),
                    content_hash: hash,
                    hlc,
                    is_deleted: false,
                    base_snapshot,
                })?;
                if filename == VAULT_KEY_FILENAME {
                    self.engine.notify_sync_dirty(source_peer.cloned());
                } else {
                    self.engine.reload_unlocked_private_vault()?;
                    self.engine
                        .emit_from_sync(EngineEvent::NoteUpdated { id }, source_peer);
                }
            }
            NoteKind::PublicAttachment | NoteKind::PrivateAttachment => {
                storage.apply_synced_attachment(id, kind, filename, bytes, hlc)?;
                self.engine
                    .emit_from_sync(EngineEvent::ExternalChangeReloaded { id }, source_peer);
            }
        }
        Ok(())
    }

    fn update_sync_meta(&self, entry: &SyncEntry) -> DomainResult<()> {
        self.engine.storage().upsert_sync_entry(entry)
    }

    fn apply_synced_delete(
        &self,
        id: NoteId,
        kind: NoteKind,
        filename: &str,
        hlc: Hlc,
        deleted_hash: Option<[u8; 32]>,
        source_peer: Option<&PeerId>,
    ) -> DomainResult<()> {
        let _write = self.engine.inner.writes.lock();
        let storage = self.engine.storage();
        match kind {
            NoteKind::PublicMd => {
                storage.apply_synced_public_delete(id, filename, hlc, deleted_hash)?;
                self.engine
                    .emit_from_sync(EngineEvent::NoteDeleted { id }, source_peer);
            }
            NoteKind::PrivateEnc => {
                storage.delete_private_ciphertext(id, hlc, deleted_hash)?;
                self.engine.reload_unlocked_private_vault()?;
                self.engine
                    .emit_from_sync(EngineEvent::NoteDeleted { id }, source_peer);
            }
            NoteKind::PublicAttachment | NoteKind::PrivateAttachment => {
                storage.apply_synced_attachment_delete(id, kind, filename, hlc)?;
                self.engine.notify_sync_dirty(source_peer.cloned());
            }
        }
        Ok(())
    }

    fn notify_conflict(&self, conflict: ConflictRecord) {
        self.engine.emit(EngineEvent::ConflictDetected { conflict });
    }
}

impl AeroNoteEngine {
    /// Starts the pure-LAN `iroh` 1.x + mDNS sync node (idempotent if already running).
    pub async fn start_lan_sync(&self, enable_mdns: bool) -> DomainResult<PeerId> {
        self.start_listener(enable_mdns, enable_mdns).await
    }

    /// A bounded background worker owns its own sync pass, without a second scheduler.
    pub async fn start_listener(&self, enable_mdns: bool, automatic: bool) -> DomainResult<PeerId> {
        let _lifecycle = self.inner.sync_lifecycle.lock().await;
        if let Some(node) = self.active_sync_node() {
            node.update_advertised_identity();
            if automatic {
                self.start_auto_sync();
            }
            return Ok(node.local_peer_id());
        }
        let seed = self.device_identity()?.secret_seed_bytes()?;
        let host = Arc::new(EngineSyncHost::new(self.clone()));
        let node = LanSyncNode::start(seed, host, enable_mdns).await?;
        let local_id = node.local_peer_id();
        self.set_active_sync_node(Some(node));
        self.set_sync_state(SyncState::Idle);
        if automatic {
            self.start_auto_sync();
        }
        Ok(local_id)
    }

    /// Stops the pure-LAN `iroh` sync node cleanly (e.g. when Android releases `MulticastLock`).
    pub async fn stop_lan_sync(&self) {
        let _lifecycle = self.inner.sync_lifecycle.lock().await;
        self.stop_auto_sync();
        if let Some(node) = self.take_active_sync_node() {
            node.shutdown().await;
            self.set_sync_state(SyncState::Idle);
        }
    }

    /// Returns this device's canonical Ed25519 `PeerId` whether LAN sync is running or idle.
    #[must_use]
    pub fn lan_peer_id(&self) -> PeerId {
        if let Some(node) = self.active_sync_node() {
            return node.local_peer_id();
        }
        if let Ok(ident) = self.device_identity()
            && let Ok(seed) = ident.secret_seed_bytes()
        {
            return aeronote_sync::peer_id_from_secret_seed(seed);
        }
        let fallback = self
            .device_identity()
            .map_or_else(|_| "offline".to_owned(), |d| d.fallback_peer_id());
        PeerId::new(fallback).unwrap_or_else(|_| unreachable!("fallback is non-empty"))
    }

    /// Returns current direct LAN socket addresses if LAN sync is running.
    #[must_use]
    pub fn lan_direct_addrs(&self) -> Vec<SocketAddr> {
        self.active_sync_node()
            .map_or_else(Vec::new, |n| n.direct_addrs())
    }

    /// Returns this device's preferred LAN IP address for display when sync is running.
    #[must_use]
    pub fn lan_local_ip(&self) -> Option<String> {
        self.active_sync_node().and_then(|n| n.local_display_ip())
    }

    /// Lists all discovered mDNS LAN peers plus persisted paired peers with live online status.
    pub fn all_lan_peers(&self) -> DomainResult<Vec<PeerInfo>> {
        let paired = self.paired_peers()?;
        let discovered = self
            .active_sync_node()
            .map_or_else(Vec::new, |n| n.discovered_peers());

        let mut merged: Vec<PeerInfo> = paired
            .into_iter()
            .map(|rec| {
                let live = discovered.iter().find(|d| d.id == rec.id);
                let mut info =
                    rec.to_peer_info(live.is_some(), live.and_then(|d| d.local_ip.clone()));
                if let Some(d) = live
                    && !d.name.starts_with("Device ")
                    && !d.name.starts_with("Peer ")
                {
                    info.name.clone_from(&d.name);
                }
                info
            })
            .collect();

        for d in discovered {
            if !merged.iter().any(|p| p.id == d.id) {
                merged.push(d);
            }
        }
        Ok(merged)
    }

    /// Starts a 60s QR code pairing session on the running LAN node.
    pub fn start_qr_pairing(&self) -> DomainResult<QrPairingSession> {
        let node = self
            .active_sync_node()
            .ok_or_else(|| DomainError::SyncFailure("LAN sync node is not running".to_owned()))?;
        node.start_qr_pairing()
    }

    /// Starts a 60s, max-3-attempt 6-digit SPAKE2 PIN pairing session.
    pub fn start_pin_pairing(&self) -> DomainResult<PinPairingSession> {
        let node = self
            .active_sync_node()
            .ok_or_else(|| DomainError::SyncFailure("LAN sync node is not running".to_owned()))?;
        node.start_pin_pairing()
    }

    /// Cancels any active pairing session.
    pub fn cancel_pairing(&self) {
        if let Some(node) = self.active_sync_node() {
            node.cancel_pairing();
        }
    }

    /// Pairs with a remote peer via a scanned `aeronote://pair?...` QR URI.
    pub async fn pair_with_qr(
        &self,
        qr_uri: &str,
        direct_addrs: Option<Vec<SocketAddr>>,
    ) -> DomainResult<PeerInfo> {
        let node = self
            .active_sync_node()
            .ok_or_else(|| DomainError::SyncFailure("LAN sync node is not running".to_owned()))?;
        node.pair_with_qr(qr_uri, direct_addrs).await
    }

    /// Pairs with a remote peer via 6-digit SPAKE2 PIN.
    pub async fn pair_with_pin(
        &self,
        peer_id: &PeerId,
        pin: &str,
        direct_addrs: Option<Vec<SocketAddr>>,
    ) -> DomainResult<PeerInfo> {
        let node = self
            .active_sync_node()
            .ok_or_else(|| DomainError::SyncFailure("LAN sync node is not running".to_owned()))?;
        node.pair_with_pin(peer_id, pin, direct_addrs).await
    }

    /// Runs an on-demand LAN sync round-trip with a specific paired peer.
    pub async fn sync_with_peer(
        &self,
        peer_id: &PeerId,
        direct_addrs: Option<Vec<SocketAddr>>,
    ) -> DomainResult<SyncRoundSummary> {
        self.sync_with_peer_with_probe_timeout(peer_id, direct_addrs, Duration::from_millis(1500))
            .await
    }

    /// Runs a LAN sync round-trip with a custom direct-IP fallback probe timeout (used by
    /// mobile background workers waking a sleeping Wi-Fi radio).
    pub async fn sync_with_peer_with_probe_timeout(
        &self,
        peer_id: &PeerId,
        direct_addrs: Option<Vec<SocketAddr>>,
        fast_probe_timeout: Duration,
    ) -> DomainResult<SyncRoundSummary> {
        let node = self
            .active_sync_node()
            .ok_or_else(|| DomainError::SyncFailure("Sync is off".to_owned()))?;
        let paired_rec = self.paired_peers()?.into_iter().find(|p| &p.id == peer_id);
        let peer_name = paired_rec.as_ref().map(|p| p.name.clone());
        let peer_label = peer_name.as_deref().unwrap_or("Device");

        let mut direct_addrs = match self.remote_addrs(peer_id, direct_addrs).await {
            Ok(addrs) => addrs,
            Err(DomainError::PeerUnreachable(_)) => {
                if matches!(self.sync_state(), SyncState::Syncing { .. }) {
                    self.set_sync_state(SyncState::Idle);
                }
                return Err(DomainError::PeerUnreachable(format!(
                    "{peer_label} is offline"
                )));
            }
            Err(err) => return Err(err),
        };

        // When a paired peer isn't currently discovered over mDNS and has no explicit remote route,
        // do a quick direct LAN probe to its last known IP rather than hanging on mDNS resolution.
        let mut fast_probe = false;
        if direct_addrs.is_none() && node.discovered_addrs(peer_id).is_empty() {
            if let Some(ip) = paired_rec
                .as_ref()
                .and_then(|r| r.last_ip.as_deref())
                .and_then(|raw| raw.parse::<IpAddr>().ok())
            {
                direct_addrs = Some(vec![SocketAddr::new(
                    ip,
                    aeronote_sync::engine::DEFAULT_LAN_PORT,
                )]);
                fast_probe = true;
            } else {
                return Err(DomainError::PeerUnreachable(format!(
                    "{peer_label} is offline"
                )));
            }
        }

        self.set_sync_state(SyncState::Syncing {
            peer_name: peer_name.clone(),
        });
        let result = if fast_probe {
            node.sync_with_peer_with_timeout(peer_id, direct_addrs, fast_probe_timeout)
                .await
        } else {
            node.sync_with_peer(peer_id, direct_addrs).await
        };

        match result {
            Ok(summary) => {
                self.set_sync_state(SyncState::Completed {
                    synced_at: Utc::now(),
                });
                Ok(summary)
            }
            Err(DomainError::PeerUnreachable(reason)) => {
                // Offline/sleeping companion devices (including mid-round disconnects when a phone
                // closes briefly) are normal and must not stick a global error badge.
                self.set_sync_state(SyncState::Idle);
                let msg = if reason.contains("disconnected") {
                    format!("{peer_label} disconnected before sync finished")
                } else {
                    format!("{peer_label} is offline")
                };
                Err(DomainError::PeerUnreachable(msg))
            }
            Err(err) => {
                let message = match &err {
                    DomainError::SyncFailure(msg) => msg.clone(),
                    other => other.to_string(),
                };
                self.set_sync_state(SyncState::Error { message });
                Err(err)
            }
        }
    }

    /// Prunes sync tombstones older than 90 days.
    pub fn prune_expired_tombstones(&self) -> DomainResult<usize> {
        let now_ms = u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0);
        prune_expired_tombstones(self.storage().as_ref(), now_ms)
    }

    pub(crate) fn record_vault_key_sync_entry(&self) -> DomainResult<()> {
        let Some(bytes) = self.storage().read_vault_key()? else {
            return Ok(());
        };
        let hash = *blake3::hash(&bytes).as_bytes();
        let id = vault_key_sync_id();
        let base_snapshot = self
            .storage()
            .get_sync_entry(id)?
            .and_then(|e| e.base_snapshot);
        self.storage().upsert_sync_entry(&SyncEntry {
            id,
            kind: NoteKind::PrivateEnc,
            filename: VAULT_KEY_FILENAME.to_owned(),
            content_hash: hash,
            hlc: self.next_hlc(),
            is_deleted: false,
            base_snapshot,
        })?;
        self.notify_sync_dirty(None);
        Ok(())
    }
}
