//! One explicitly selected version, a unique upload name, a finite expiry,
//! and a handle that can only release that newly created object.
use crate::{Fault, Result, Transport, auth, checked, limited};
use agent_protocol::{Document, Service};
use reqwest::{
    Body,
    multipart::{Form, Part},
};
use serde_json::Value;
use std::time::Duration;

pub struct TemporaryFile {
    root: String,
    handle: String,
}
impl TemporaryFile {
    pub fn id(&self) -> &str {
        &self.handle
    }
}

impl Transport {
    pub async fn parse_original(
        &self,
        service: &Service,
        model: &str,
        key: &str,
        d: &Document,
        body: Body,
        seconds: u32,
    ) -> Result<TemporaryFile> {
        let root = agent_domain::originals::deepseek_root(service, model).ok_or(Fault::Rejected)?;
        let purpose = agent_domain::originals::purpose(d).map_err(|_| Fault::Rejected)?;
        let ext = d
            .name
            .rsplit_once('.')
            .map(|(_, e)| e)
            .filter(|s| {
                !s.is_empty() && s.len() <= 18 && s.bytes().all(|c| c.is_ascii_alphanumeric())
            })
            .unwrap_or(if d.mime.starts_with("text/") {
                "txt"
            } else {
                "bin"
            });
        let filename = format!("pa-{}.{}", agent_protocol::new_id(), ext);
        let file = Part::stream_with_length(body, d.size.try_into().map_err(|_| Fault::Format)?)
            .file_name(filename.clone())
            .mime_str(&d.mime)
            .map_err(|_| Fault::Format)?;
        let form = Form::new()
            .text("purpose", purpose)
            .text("expires_after[anchor]", "created_at")
            .text(
                "expires_after[seconds]",
                seconds.clamp(3600, 90000).to_string(),
            )
            .part("file", file);
        let req = self
            .0
            .post(format!("{root}/files"))
            .multipart(form)
            .timeout(Duration::from_secs(270));
        let reply = limited(checked(auth(req, key)).await?, 32 * 1024).await?;
        let row: Value = serde_json::from_slice(&reply).map_err(|_| Fault::Format)?;
        let id = row["id"].as_str().ok_or(Fault::Format)?;
        if !id.starts_with("file-api-")
            || id.len() > 200
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || row["filename"] != filename
            || row["bytes"] != d.size
            || row["purpose"] != purpose
        {
            return Err(Fault::Format);
        }
        Ok(TemporaryFile {
            root,
            handle: id.to_owned(),
        })
    }

    pub async fn release_temporary(&self, file: TemporaryFile, key: &str) -> Result<()> {
        let req = self
            .0
            .delete(format!("{}/files/{}", file.root, file.handle))
            .timeout(Duration::from_secs(12));
        let reply = limited(checked(auth(req, key)).await?, 32 * 1024).await?;
        let row: Value = serde_json::from_slice(&reply).map_err(|_| Fault::Format)?;
        if row["id"] != file.handle || row["deleted"] != true {
            return Err(Fault::Format);
        }
        Ok(())
    }
}
