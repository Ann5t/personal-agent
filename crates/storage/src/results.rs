//! Scoped input, immutable run evidence, explicit adoption into the project.
use crate::{Store, documents, runs, spaces};
use agent_domain::{
    Invalid, PreparedFile, digest,
    runs::{eligible, fingerprint, uses_input},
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
const CONFLICT: Invalid = Invalid("运行期间资料已更新，当前版本没有改动。可以另存一份。");
const EMPTY: Invalid = Invalid("这次运行还没有可保存的结果。");

fn owner(db: &Connection, id: &str) -> Result<String> {
    Ok(db.query_row("SELECT space FROM runs WHERE id=?1", [id], |r| r.get(0))?)
}
pub(crate) fn bind(db: &Connection, run: &mut Run, input: Option<Input>) -> Result<()> {
    let ticket = &mut run.ticket;
    let required = uses_input(&ticket.proposal.code);
    let Some(selected) = input else {
        ensure!(
            !required,
            Invalid("请在新版客户端里核对这次计算要用的数据文件。")
        );
        return Ok(());
    };
    ensure!(required, Invalid("这段代码不需要文件。"));
    let file = documents::doc(db, &selected.id, None)?;
    ensure!(
        file.space == owner(db, &ticket.id)?
            && eligible(&file.name, &file.mime, file.size)
            && file.version == selected.version
            && file.name == selected.name
            && file.digest == selected.digest
            && file.size == selected.size,
        CHANGED
    );
    ensure!(!spaces::get(db, &file.space)?.archived, CHANGED);
    ticket.input = Some(selected);
    run.fingerprint = fingerprint(ticket)?;
    Ok(())
}

#[derive(Serialize)]
pub struct ResultPreview {
    pub table: Option<Table>,
    pub saved: Option<Document>,
    pub may_revise: bool,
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

fn may_revise(db: &Connection, run: &Run, table: bool) -> Result<bool> {
    let Some(input) = run.ticket.input.as_ref() else {
        return Ok(false);
    };
    let doc = documents::doc(db, &input.id, None)?;
    let ext = if table { ".csv" } else { ".txt" };
    Ok(doc.shared
        && doc.space == owner(db, &run.ticket.id)?
        && doc.version == input.version
        && doc.digest == input.digest
        && doc.name.to_lowercase().ends_with(ext))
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
        let may_revise = saved.is_none() && may_revise(&db, &run, table.is_some())?;
        Ok(ResultPreview {
            table,
            saved,
            may_revise,
        })
    }

    /// Adoption is atomic with the evidence link. Only the exact input
    /// revision may gain a successor. The client cannot supply content.
    pub fn keep_result(&self, id: &str, hash: &str, revise: bool) -> Result<Document> {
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
                    used_original == revise,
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
            let doc = if revise {
                ensure!(may_revise(db, &run, table.is_some())?, CONFLICT);
                let input = run.ticket.input.as_ref().ok_or(CONFLICT)?;
                ensure!(
                    input.digest != file.digest,
                    Invalid("结果和原件一致，没有新增版本。可以另存一份。")
                );
                documents::append(db, &input.id, input.version, &file, &source)?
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
