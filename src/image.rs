//! Owned snapshots. Never follow agent-supplied paths or URLs.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_IMAGES: usize = 8;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImageRef {
    pub mime_type: String,
    pub sha256: String,
    pub bytes: usize,
}

#[derive(Clone)]
pub struct Image {
    info: ImageRef,
    data: Arc<[u8]>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.info.fmt(f)
    }
}

impl Image {
    /// Check the declared format and file signature without decoding pixels.
    pub fn new(mime: &str, data: Vec<u8>) -> Result<Self> {
        if data.len() > MAX_IMAGE_BYTES
            || !matches!(
                mime,
                "image/png" | "image/jpeg" | "image/webp" | "image/gif"
            )
            || !infer::is_mime(&data, mime)
        {
            return Err(Error::Invalid);
        }
        let info = ImageRef {
            mime_type: mime.into(),
            sha256: format!("{:x}", Sha256::digest(&data)),
            bytes: data.len(),
        };
        Ok(Self {
            info,
            data: data.into(),
        })
    }
    pub fn info(&self) -> &ImageRef {
        &self.info
    }
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }
}

pub(crate) fn validate_images(images: &[Image]) -> Result<()> {
    if images.len() > MAX_IMAGES
        || images.iter().map(|i| i.info.bytes).sum::<usize>() > 2 * MAX_IMAGE_BYTES
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
