//! Authorise only named input positions, never a whole search result,
//! project, model-selected filename, or a service chosen after review.
use super::documents;
use agent_domain::{Invalid, originals};
use agent_protocol::{Document, Originals, Send, Service};
use anyhow::{Result, ensure};
use rusqlite::Connection;

pub fn choose(
    db: &Connection,
    service: &Service,
    send: &Send,
    sel: &Originals,
    attached: &[Document],
    project: Option<&str>,
) -> Result<Vec<Document>> {
    const RECHECK: Invalid = Invalid("解析原件的服务、模型或附件改变了，请重新选择。");
    ensure!(
        sel.service == service.id
            && sel.model == send.choice.model
            && sel.endpoint == service.endpoint
            && originals::deepseek_root(service, &sel.model).is_some(),
        RECHECK
    );
    ensure!(
        (1..=20).contains(&(sel.uploads.len() + sel.references.len())),
        Invalid("DeepSeek 每次可解析 1 至 20 份原件。其余可继续按需读取。")
    );
    ensure!(
        sel.uploads.is_empty() || send.uploads.len() == attached.len(),
        RECHECK
    );
    let mut result = vec![];
    for &i in &sel.uploads {
        result.push(attached.get(i).ok_or(RECHECK)?.clone());
    }
    for &i in &sel.references {
        let selected = send.references.get(i).ok_or(RECHECK)?;
        let d = documents::doc(db, &selected.id, Some(selected.version))?;
        ensure!(
            Some(&d.space) == send.space.as_ref() || d.shared && Some(d.space.as_str()) == project,
            RECHECK
        );
        result.push(d);
    }
    let mut seen = std::collections::HashSet::new();
    for d in &result {
        ensure!(seen.insert((&d.id, d.version)), RECHECK);
        originals::purpose(d)?;
    }
    Ok(result)
}
