use std::path::Path;

use aeronote_app::{AeroNoteEngine, CreateNoteRequest, EngineOptions, UpdateNoteRequest};
use aeronote_crypto::KdfParams;
use aeronote_domain::{DeviceKind, NoteId};

// Minimal headers with valid magic bytes for storage and sync tests.
pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\npublic image payload";
pub const JPEG: &[u8] = b"\xff\xd8\xff\xe0\x00\x10JFIF\0private image payload";

pub fn open(dir: &Path, device_kind: DeviceKind, enable_watcher: bool) -> AeroNoteEngine {
    AeroNoteEngine::open_with_options(&EngineOptions {
        vault_path: dir.to_path_buf(),
        device_kind,
        enable_watcher,
        enable_auto_lock: false,
        kdf_params: KdfParams {
            argon2_version: 0x13,
            memory_kib: 1_024,
            time_cost: 1,
            parallelism: 1,
        },
    })
    .expect("open fixture vault")
}

pub fn note(title: &str, body: &str) -> CreateNoteRequest {
    CreateNoteRequest {
        title: title.into(),
        content: body.into(),
        tags: vec![],
        pinned: false,
        done: false,
        private: false,
    }
}

pub fn edit(id: NoteId, body: &str) -> UpdateNoteRequest {
    UpdateNoteRequest {
        id,
        title: None,
        content: Some(body.into()),
        tags: None,
        expected_updated_at: None,
    }
}
