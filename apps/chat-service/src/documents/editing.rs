use super::*;

fn suggest(
    db: &Connection,
    doc: i64,
    part: &Part,
    base: i64,
    proposal: &str,
    reason: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO document_reviews(doc,part,version,based,proposed,reason,seen,proposed_at)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?4)",
        params![
            doc,
            part.id,
            part.version,
            base,
            proposal,
            reason,
            part.version
        ],
    )?;
    Ok(())
}
fn body(op: &Value, kind: &str) -> Result<String> {
    if op["delete"] == true {
        ensure!(kind != "title", "a document needs a title");
        return Ok(String::new());
    }
    let value = text(
        op,
        "text",
        match kind {
            "title" => 52,
            "heading" => 64,
            _ => 4096,
        },
    )?;
    if matches!(kind, "title" | "heading") {
        ensure!(!value.contains(['\n', '\r', '\t']), "single line");
    }
    Ok(value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    "))
}

pub(super) fn observed(
    db: &Connection,
    turn: i64,
    doc: i64,
    version: i64,
    part: i64,
) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM document_reads
       WHERE turn=? AND doc=? AND version=? AND part=?)",
        [turn, doc, version, part],
        |r| r.get(0),
    )?)
}

fn remember_manual_conflict(
    db: &Connection,
    doc: i64,
    old: &Part,
    proposed: &Part,
) -> Result<bool> {
    let note: Option<String> = db
        .query_row(
            "SELECT detail FROM document_versions WHERE doc=? AND version=? AND author>0",
            [doc, old.version],
            |r| r.get(0),
        )
        .optional()?;
    let Some(note) = note else { return Ok(false) };
    // The assistant's edit arrived first. A later owner save keeps a way
    // to recover that independent suggestion without replacing the owner.
    suggest(db, doc, proposed, old.version, &old.body, &note)?;
    Ok(true)
}

pub(super) fn apply(
    db: &Connection,
    a: &Access,
    turn: i64,
    v: &Value,
    detail: &str,
) -> Result<Value> {
    from_read(db, a, turn, turn, v, detail)
}

pub(super) fn from_read(
    db: &Connection,
    a: &Access,
    turn: i64,
    reader: i64,
    v: &Value,
    detail: &str,
) -> Result<Value> {
    ensure!(a.edit, "read-only scope");
    let doc = a.doc;
    let first = a.version == 0;
    let owner = turn == 0;
    let base = if first { 0 } else { positive(v, "base")? };
    let limit = if first {
        0
    } else {
        current(db, doc, a.version)?.1
    };
    let old_limit = if first { 0 } else { current(db, doc, base)?.1 };
    ensure!(
        owner || first || observed(db, reader, doc, base, 0)?,
        "open the draft first"
    );
    let pages = max_pages(v, limit)?;
    if !first && pages != limit {
        ensure!(!db.query_row("SELECT EXISTS(SELECT 1 FROM document_runs WHERE companion=?1 AND (?2=0 OR page_limit<?2))",[doc,pages],|r|r.get::<_,bool>(0))?,"exceeds print restriction");
    }
    ensure!(
        pages == limit || old_limit == limit,
        "page constraint changed"
    );
    let parts = parts(db, doc, a.version)?;
    let mut after = parts
        .iter()
        .rev()
        .find(|p| !p.body.is_empty())
        .map_or(0, |p| p.id);
    let mut next = parts.iter().map(|p| p.id).max().unwrap_or_default();
    let old: HashMap<_, _> = parts.iter().map(|p| (p.id, p)).collect();
    let revision: i64 = db.query_row("SELECT high+1 FROM documents WHERE id=?", [doc], |r| {
        r.get(0)
    })?;
    let mut changed = Vec::new();
    if first {
        let title = Part {
            id: 1,
            version: revision,
            anchor: 0,
            kind: "title".into(),
            body: body(&json!({"text":v["title"]}), "title")?,
            kept: false,
            owner,
        };
        title.write(db, doc)?;
        next = 1;
        after = 1;
        changed.push(1);
    }
    let mut deferred = Vec::new();
    let mut touched = HashSet::new();
    let ops = v["edits"]
        .as_array()
        .filter(|a| a.len() <= 80)
        .context("edits")?;
    let mut bytes: usize = parts.iter().map(|p| p.body.len()).sum();
    for op in ops {
        if op.get("part").is_none() {
            let kind = text(op, "kind", 10)?;
            ensure!(matches!(kind, "heading" | "text" | "formula"), "part kind");
            if op.get("after").is_some() {
                after = positive(op, "after")?;
                let p = old.get(&after).context("insertion point")?;
                ensure!(
                    !p.body.is_empty() && (owner || observed(db, reader, doc, base, p.id)?),
                    "recheck placement"
                );
            }
            next += 1;
            let part = Part {
                id: next,
                anchor: after,
                version: revision,
                kind: kind.to_owned(),
                body: body(op, kind)?,
                kept: owner && op["keep"] == true,
                owner,
            };
            ensure!(!part.body.is_empty(), "empty new part");
            bytes += part.body.len();
            part.write(db, doc)?;
            changed.push(next);
            after = next;
            continue;
        }
        let id = positive(op, "part")?;
        ensure!(touched.insert(id), "duplicate edit");
        let p = *old.get(&id).context("missing part")?;
        ensure!(
            owner || observed(db, reader, doc, base, id)?,
            "read this part before editing"
        );
        let before = db.query_row(
            "SELECT max(version) FROM document_edits WHERE doc=? AND part=? AND version<=?",
            [doc, id, base],
            |r| r.get::<_, i64>(0),
        )?;
        let proposal = if owner
            && op.get("keep").is_some()
            && op.get("text").is_none()
            && op["delete"] != true
        {
            p.body.clone()
        } else {
            body(op, &p.kind)?
        };
        let kept = if owner {
            op["keep"].as_bool().unwrap_or(p.kept)
        } else {
            p.kept
        };
        if proposal == p.body && p.kept == kept {
            continue;
        }
        let mut new = p.clone();
        new.version = revision;
        if !owner && (p.kept || p.version != before || p.body.is_empty()) {
            let reason = op["reason"]
                .as_str()
                .filter(|_| text(op, "reason", 280).is_ok())
                .unwrap_or(detail);
            // Reference the edit the user should compare with, not the
            // overall document number (other parts may have advanced).
            let review = db.execute(
                "INSERT INTO document_reviews(doc,part,version,based,proposed,reason,seen,proposed_at)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?3)",
                params![doc, id, revision, base, proposal, reason, p.version],
            )?;
            ensure!(review == 1, "cannot save suggestion");
            deferred.push(id);
            continue;
        }
        new.owner = owner;
        new.kept = kept;
        bytes = bytes - p.body.len() + proposal.len();
        new.body = proposal;
        if owner && p.version != before {
            ensure!(!p.owner, "owner changed the same part");
            if remember_manual_conflict(db, doc, p, &new)? {
                deferred.push(id);
            }
        }
        new.write(db, doc)?;
        changed.push(id);
        after = id;
    }
    ensure!(
        bytes <= 4 * 1024 * 1024 && next <= 20000,
        "split into volumes"
    );
    let modified = !(changed.is_empty() && deferred.is_empty() && pages == limit);
    let version = if modified {
        db.execute(
            "INSERT INTO document_versions(doc,version,author,detail,pages) VALUES(?,?,?,?,?)",
            params![doc, revision, turn, detail, pages],
        )?;
        ensure!(
            db.execute(
                "UPDATE documents SET version=?1,high=?1 WHERE id=?2 AND version=?3",
                [revision, doc, a.version]
            )? == 1,
            "revision"
        );
        revision
    } else {
        a.version
    };
    if !owner {
        link(db, doc, version, turn, detail)?;
    }
    Ok(
        json!({"doc":doc,"version":version,"changed":changed,"suggested":deferred,
       "max_pages":pages,"rebased":base!=a.version,"recorded":true}),
    )
}

pub(super) fn review(db: &Connection, a: &Access, v: &Value) -> Result<i64> {
    let doc = a.doc;
    let id = positive(v, "suggestion")?;
    let (part,proposed,seen,now)=db.query_row(
        "SELECT part,proposed,seen,(SELECT max(version) FROM document_edits
        WHERE doc=d.doc AND part=d.part) FROM document_visible_reviews d WHERE d.id=? AND d.doc=? AND decision IS NULL",
        [id,doc],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?)))?;
    let use_it = v["action"] == "accept";
    ensure!(
        a.edit && positive(v, "seen")? == now,
        "check the new wording"
    );
    let version = if use_it {
        ensure!(
            seen == now || v["rechecked"] == true,
            "review the changed passage"
        );
        let op = if proposed.is_empty() {
            json!({"part":part,"delete":true})
        } else {
            json!({"part":part,"text":proposed})
        };
        let ans = apply(
            db,
            a,
            0,
            &json!({"edits":[op],"base":a.version}),
            "采纳建议",
        )?;
        positive(&ans, "version")?
    } else {
        a.version
    };
    db.execute(
        "UPDATE document_reviews SET decision=? WHERE id=?",
        [version, id],
    )?;
    Ok(version)
}
