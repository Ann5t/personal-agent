//! Scoped input, immutable run evidence, explicit adoption into the project.
use crate::{Store, documents, runs, spaces};
use agent_domain::{
    Invalid, PreparedFile, digest,
    runs::{fingerprint, needs_data, valid_window},
    tables,
};
use agent_protocol::{
    Document, SpaceKind, now_ms,
    runs::{Input, Run, Stage, Table},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

const CHANGED: Invalid = Invalid("这份资料已更新。请重新选择要发送的版本。");
const CONFLICT: Invalid = Invalid("资料已变化，请重新核对后保存。");
const EMPTY: Invalid = Invalid("这次运行还没有可保存的结果。");

fn owner(db: &Connection, id: &str) -> Result<String> {
    Ok(db.query_row("SELECT space FROM runs WHERE id=?1", [id], |r| r.get(0))?)
}
pub(crate) fn bind(db: &Connection, run: &mut Run, input: Option<Input>) -> Result<()> {
    let ticket = &mut run.ticket;
    let required = needs_data(&ticket.proposal);
    let Some(mut selected) = input else {
        ensure!(!required, Invalid("请先选择这次运行要用的文件。"));
        return Ok(());
    };
    ensure!(required, Invalid("这段代码不需要文件。"));
    let file = documents::doc(db, &selected.id, None)?;
    ensure!(
        spaces::in_scope(db, &spaces::get(db, &owner(db, &ticket.id)?)?, &file)?
            && valid_window(&selected)
            && file.version == selected.version
            && file.name == selected.name
            && file.digest == selected.digest
            && file.size == selected.size,
        CHANGED
    );
    ensure!(!spaces::get(db, &file.space)?.archived, CHANGED);
    if let Some(w) = &mut selected.window {
        ensure!(w.digest.is_empty(), CHANGED);
        let bytes = crate::parts::document_part(db, &file.id, file.version, w.offset, w.length)?;
        ensure!(bytes.len() == w.length, CHANGED);
        w.digest = digest(&bytes);
    }
    ticket.input = Some(selected);
    run.fingerprint = fingerprint(ticket)?;
    Ok(())
}

#[derive(Serialize)]
pub struct ResultPreview {
    pub table: Option<Table>,
    pub saved: Option<Document>,
    pub target: Option<Document>,
    pub replacement: Option<String>,
}

fn saved(db: &Connection, id: &str) -> Result<Option<Document>> {
    let key: Option<(String, i64)> = db
        .query_row(
            "SELECT document, version FROM run_results WHERE run=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    key.map(|(id, v)| documents::doc(db, &id, Some(v)))
        .transpose()
}

fn revision_target(db: &Connection, run: &Run, table: bool) -> Result<Option<Document>> {
    let Some(input) = run.ticket.input.as_ref().filter(|i| i.window.is_none()) else {
        return Ok(None);
    };
    let Some(doc) = documents::visible(db, &input.id, None)? else {
        // Removing the input does not remove the result or prevent saving a separate copy.
        return Ok(None);
    };
    let ext = if table { ".csv" } else { ".txt" };
    let valid = doc.shared
        && doc.space == owner(db, &run.ticket.id)?
        && doc.version >= input.version
        && (doc.version > input.version || doc.digest == input.digest)
        && doc.name.to_lowercase().ends_with(ext);
    Ok(valid.then_some(doc))
}

fn result_document(run: &Run, table: Option<&Table>) -> PreparedFile {
    let title = run
        .ticket
        .proposal
        .title
        .chars()
        .filter(|c| c.is_alphanumeric() || " _-（）()".contains(*c))
        .take(52)
        .collect::<String>();
    // Reconstruct from the validated decimal strings instead of exporting
    // unchecked stdout as a spreadsheet. Keep raw stdout with the receipt.
    let (ext, text) = if let Some(table) = table {
        let mut csv = table.headers.join(",");
        for row in &table.rows {
            csv.push('\n');
            csv.push_str(&row.join(","));
        }
        ("csv", csv)
    } else {
        ("txt", run.output.clone())
    };
    let name = format!(
        "{}{}计算结果.{ext}",
        title.trim(),
        if title.trim().is_empty() { "" } else { " · " }
    );
    PreparedFile {
        staged: None,
        name,
        mime: "text/plain".into(),
        data: text.as_bytes().to_vec(),
        shared: true,
        digest: digest(text.as_bytes()),
        text,
    }
}

impl Store {
    pub fn run_target(&self, id: &str) -> Result<agent_protocol::runs::Target> {
        Ok(runs::find(&*self.lock()?, id)?.ticket.proposal.target)
    }
    pub fn preview_result(&self, id: &str) -> Result<ResultPreview> {
        let db = self.lock()?;
        let run = runs::find(&db, id)?;
        ensure!(run.stage == Stage::Completed, EMPTY);
        let table = tables::parse(&run.output);
        let saved = saved(&db, id)?;
        let target = if saved.is_none() {
            revision_target(&db, &run, table.is_some())?
        } else {
            None
        };
        let replacement = target
            .as_ref()
            .map(|_| result_document(&run, table.as_ref()).text);
        Ok(ResultPreview {
            table,
            saved,
            target,
            replacement,
        })
    }

    /// None saves a separate copy. Adopting requires the exact revision the
    /// person saw, including after restoring an older version on another device.
    /// The client cannot supply a destination ID or replacement content.
    pub fn keep_result(&self, id: &str, hash: &str, base: Option<i64>) -> Result<Document> {
        self.write(|db| {
            let run = runs::find(db, id)?;
            ensure!(
                run.fingerprint == hash
                    && run.stage == Stage::Completed
                    && !run.output.trim().is_empty(),
                EMPTY
            );
            if let Some(doc) = saved(db, id)? {
                let used_original = run.ticket.input.as_ref().is_some_and(|f| f.id == doc.id);
                ensure!(
                    used_original == base.is_some() && base.is_none_or(|v| v == doc.version - 1),
                    Invalid("另一台设备已保存了这份结果，请重新查看。")
                );
                return Ok(doc);
            }
            let space = owner(db, id)?;
            let current = spaces::get(db, &space)?;
            ensure!(
                current.kind == SpaceKind::Project && !current.archived,
                Invalid("请在可编辑的项目中保存。")
            );
            let table = tables::parse(&run.output);
            let mut file = result_document(&run, table.as_ref());
            let source = match &run.ticket.input {
                Some(entry) => format!(
                    "来自{} · {} 第 {} 版",
                    run.ticket.proposal.target.name, entry.name, entry.version
                ),
                None => format!(
                    "来自{} · {}",
                    run.ticket.proposal.target.name, run.ticket.proposal.title
                ),
            };
            let doc = if let Some(version) = base {
                let target = revision_target(db, &run, table.is_some())?.ok_or(CONFLICT)?;
                ensure!(target.version == version, CONFLICT);
                ensure!(
                    target.digest != file.digest,
                    Invalid("结果和原件一致，没有新增版本。可以另存一份。")
                );
                documents::append(db, &target.id, version, &file, &source)?
            } else {
                file.name = documents::available_name(db, &space, &file.name)?;
                documents::insert(db, &space, &file, &source)?
            };
            db.execute(
                "INSERT INTO run_results(run,document,version) VALUES(?1,?2,?3)",
                params![id, doc.id, doc.version],
            )?;
            db.execute(
                "UPDATE spaces SET updated=?1 WHERE id=?2",
                params![now_ms(), space],
            )?;
            Ok(doc)
        })
    }
    pub fn result_origin(&self, document: &str, version: i64) -> Result<Option<(String, String)>> {
        let db = self.lock()?;
        Ok(db.query_row("SELECT runs.message,runs.id FROM run_results r JOIN runs ON r.run=runs.id WHERE r.document=?1 AND r.version=?2 ORDER BY r.rowid DESC LIMIT 1",params![document,version],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
    }
}

pub(crate) fn signature(files: &[agent_protocol::runs::Artifact]) -> Result<String> {
    Ok(if files.is_empty() {
        String::new()
    } else {
        digest(&serde_json::to_vec(files)?)
    })
}

/// Attached to one authorized run, recorded atomically with its terminal
/// sequence. A replay can never create extra revisions or replace an input.
pub(crate) fn retain(
    db: &Connection,
    run: &mut Run,
    files: &[agent_protocol::runs::Artifact],
) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let space = owner(db, &run.ticket.id)?;
    ensure!(
        run.stage == Stage::Completed
            && run.ticket.proposal.target.platform != "android"
            && (run.ticket.proposal.tool.is_some()
                || agent_domain::runs::emits_files(&run.ticket.proposal.code)),
        Invalid("本次运行未约定生成文件。")
    );
    let source = format!(
        "来自{} · {}",
        run.ticket.proposal.target.name, run.ticket.proposal.title
    );
    let mut names = std::collections::HashSet::new();
    let mut bytes = 0;
    for item in files {
        ensure!(
            names.insert(item.name.to_lowercase()),
            Invalid("结果文件重名。")
        );
        let body = STANDARD.decode(&item.data)?;
        bytes += body.len();
        ensure!(
            bytes <= agent_protocol::runs::ARTIFACT_BYTES,
            Invalid("运行输出超过单次隔离预算。")
        );
        let name = documents::available_name(db, &space, &item.name)?;
        let f =
            crate::parts::restore_from(db, &name, body.len() as i64, &[], &mut body.as_slice())?;
        let doc = documents::insert(db, &space, &f, &source)?;
        run.files.push(doc.citation());
    }
    run.files_digest = signature(files)?;
    Ok(())
}
