//! Firmware (BIOS) endpoints (`/api/firmware*`).
//!
//! Verified against the RomM 5.5.2 OpenAPI document: `GET /api/firmware`,
//! `GET /api/firmware/{id}`, `GET /api/firmware/{id}/content/{file_name}` and
//! `POST /api/firmware` (multipart `files`, query `platform_id`).

use serde::{Deserialize, Serialize};

use super::Endpoint;
use crate::types::Firmware;

/// `GET /api/firmware` — firmware visible to the caller, optionally per platform.
#[derive(Debug, Clone, Default)]
pub struct ListFirmware {
    pub platform_id: Option<u64>,
    /// When set, only firmware whose file is (`true`) or is not (`false`) missing from disk.
    pub missing: Option<bool>,
}

impl Endpoint for ListFirmware {
    type Output = Vec<Firmware>;

    fn method(&self) -> &'static str {
        "GET"
    }

    fn path(&self) -> String {
        "/api/firmware".into()
    }

    fn query(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if let Some(platform_id) = self.platform_id {
            out.push(("platform_id".into(), platform_id.to_string()));
        }
        if let Some(missing) = self.missing {
            out.push(("missing".into(), missing.to_string()));
        }
        out
    }
}

/// `GET /api/firmware/{id}`.
#[derive(Debug, Clone)]
pub struct GetFirmware {
    pub id: u64,
}

impl Endpoint for GetFirmware {
    type Output = Firmware;

    fn method(&self) -> &'static str {
        "GET"
    }

    fn path(&self) -> String {
        format!("/api/firmware/{}", self.id)
    }
}

/// Response of `POST /api/firmware`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddFirmwareResponse {
    pub uploaded: u64,
    pub firmware: Vec<Firmware>,
}
