//! Bounded continuations of a real request. An upload, a notice, or a
//! model answer can supply evidence. Only a live user turn can assign work.
use super::*;
use crate::ingest::fold;
pub(crate) mod dates;
mod inputs;
mod limits;
mod notices;
pub(super) use notices::decorate;
pub(crate) use notices::refresh;
mod reschedule;
pub(crate) use reschedule::{bind_date, date_context, reschedule};
mod runner;
mod schedule;
mod sheet;
mod status;
#[cfg(test)]
mod tests;
pub(crate) use runner::Revision;
pub(super) use status::{describe, owner_action};

fn any(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.contains(w))
}

// A quote from another person can't instruct the foreground model to edit
// the owner's work. A separately registered job may still inspect the quote.
pub(super) fn reference_only(prompt: &str) -> bool {
    let s = prompt.trim();
    if any(
        s,
        &[
            "只讨论",
            "只是讨论",
            "先别动",
            "不要改稿",
            "不用改稿",
            "先别改",
            "还没决定",
            "只想问",
            "只查一下",
            "举个例子",
            "举例来说",
            "假如",
            "以下是原文",
        ],
    ) {
        return true;
    }
    let explicit = any(
        s,
        &[
            "请帮我",
            "帮我改",
            "替我",
            "给我",
            "按这个",
            "请整理",
            "请修改",
            "请更新",
            "接着修改",
            "基于这个改",
            "麻烦你",
            "重新生成",
            "请据此",
        ],
    );
    if !explicit && reschedule::mentions_date(s) && !asks(s, s, "use") {
        return true;
    }
    if s.ends_with(['?', '？'])
        && (!explicit
            || any(
                s,
                &["能不能", "是否", "可不可以", "可以吗", "怎么", "为什么"],
            ))
    {
        return true;
    }
    if limits::pages(s).is_some()
        || limits::authority(s)
        || any(
            s,
            &[
                "同学猜",
                "老师通知",
                "通知原文",
                "收到通知",
                "转发通知",
                "附上通知",
                "班群消息",
            ],
        )
    {
        // Prefer an unquoted, leading personal assignment. Words in the
        // forwarded material are evidence for the isolated reviewer only.
        let limit = ["老师", "通知", "班群", "同学", "原文", "“", "「", "\n"]
            .iter()
            .filter_map(|p| s.find(p))
            .min()
            .unwrap_or(s.len());
        let lead = &s[..limit];
        return !any(
            lead,
            &[
                "请帮我",
                "帮我",
                "替我",
                "给我",
                "请按",
                "请根据",
                "请整理",
                "请修改",
                "请更新",
                "接着修改",
                "麻烦你",
                "重新生成",
                "整理一",
                "制作一",
                "请据此",
            ],
        );
    }
    false
}

pub(crate) fn asks(prompt: &str, request: &str, kind: &str) -> bool {
    if !prompt.contains(request)
        || request.chars().count() < 4
        || prompt.trim_end().ends_with(['?', '？'])
        || any(
            prompt,
            &[
                "只是讨论",
                "还没决定",
                "先不做",
                "不要做",
                "不用继续",
                "只想问",
                "只想知道",
                "举个例子",
                "假如",
                "请解释",
                "不要跟进",
                "不必跟进",
                "别跟进",
                "别自动",
                "不要自动",
                "先别",
                "先暂停",
                "我接手",
                "以下是原文",
            ],
        )
        || kind == "use"
            && any(
                prompt,
                &[
                    "只做一次",
                    "只要一次",
                    "只要这次",
                    "仅此一次",
                    "交付就结束",
                    "不跟进",
                    "不用跟进",
                    "只交一次",
                ],
            )
    {
        return false;
    }
    any(
        request,
        &[
            "帮我",
            "替我",
            "给我",
            "整理",
            "制作",
            "生成",
            "补上",
            "补齐",
            "改稿",
            "接着",
            "继续",
            "再做",
            "更新",
            "跟进",
            "再开始",
            "please ",
            "prepare ",
            "create ",
            "update ",
            "continue ",
            "wait for ",
        ],
    )
}

pub(super) fn register(db: &Connection, a: &Access, turn: i64, v: &Value) -> Result<Value> {
    let kind = text(v, "action", 16)?;
    let request = text(v, "quote", 360)?;
    let (project,room,prompt,device)=db.query_row(
        "SELECT r.project,t.room,t.prompt,s.device FROM turns t JOIN rooms r ON r.id=t.room
         JOIN turn_senders s ON s.turn=t.seq JOIN devices x ON x.id=s.device AND NOT x.revoked
         WHERE t.seq=? AND r.folder='inbox' AND NOT EXISTS(SELECT 1 FROM local_context WHERE room=r.id)",
        [turn],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)))?;
    ensure!(
        a.edit && asks(&prompt, request, kind),
        "a current assignment is required"
    );
    let needs = &v["needs"];
    let rows = needs
        .as_array()
        .context("one group of terms for each file")?;
    ensure!(
        (1..=8).contains(&rows.len()) && (kind == "wait" || rows.len() == 1),
        "specific needs"
    );
    let mut distinct = HashSet::new();
    for group in rows {
        let words = group.as_array().context("terms")?;
        ensure!((1..=5).contains(&words.len()), "terms");
        let mut keys = vec![];
        for w in words {
            let w = fold(w.as_str().context("term")?);
            ensure!(
                (2..=64).contains(&w.chars().count())
                    && fold(&prompt).contains(&w)
                    && w.chars().any(char::is_alphanumeric)
                    && !matches!(
                        w.as_str(),
                        "资料"
                            | "录音"
                            | "附件"
                            | "文件"
                            | "内容"
                            | "考试"
                            | "通知"
                            | "课程"
                            | "老师"
                            | "教材"
                            | "文稿"
                            | "讲义"
                            | "项目"
                    ),
                "a subject or version from this request"
            );
            keys.push(w);
        }
        keys.sort();
        keys.dedup();
        ensure!(distinct.insert(keys), "duplicate prerequisite");
    }
    let (cue, until, label) = if kind == "wait" {
        ensure!(
            any(
                &prompt,
                &[
                    "等", "发", "传", "补", "收", "资料", "附", "文件", "录音", "提供", "拿到",
                    "材料", "file", "upload", "send"
                ]
            ),
            "wait for what"
        );
        let cue = v["cue"].as_str().unwrap_or("").trim();
        let explicit = any(
            &prompt,
            &[
                "等我说",
                "等我通知",
                "等我确认",
                "等我回复",
                "传完再",
                "发完再",
                "等全部",
                "都传完",
                "分批",
                "等口令",
                "我说好了",
                "我说好",
                "听我",
                "传齐再",
            ],
        );
        let cue = if !cue.is_empty() {
            ensure!(
                cue.chars().count() <= 32 && prompt.contains(cue),
                "exact start phrase"
            );
            cue
        } else if explicit {
            "*"
        } else {
            ""
        };
        (cue, None, String::new())
    } else {
        let (until, label) = dates::end(db, &prompt, v)?;
        ("", Some(until), label)
    };
    db.execute("INSERT INTO document_tasks(doc,origin,device,project,room,kind,request,needs,cue,deadline,occasion,first_file)
       VALUES(?,?,?,?,?,?,?,?,?,?,?,(SELECT through FROM request_files WHERE turn=?2))",params![a.doc,turn,device,project,room,kind,request,needs.to_string(),cue,until,label])?;
    let id = db.last_insert_rowid();
    // A still missing recording cannot revive this assignment after the
    // exam. Registering wait and use in either order has the same bound.
    db.execute(
        "UPDATE document_tasks AS w SET (deadline,schedule_source,occasion)=(SELECT deadline,schedule_source,occasion FROM document_tasks
       WHERE doc=w.doc AND kind='use' AND state IN ('open','running','check'))
       WHERE w.doc=? AND w.kind='wait' AND w.state='open' AND w.deadline IS NULL AND EXISTS(
         SELECT 1 FROM document_tasks WHERE doc=w.doc AND kind='use' AND state IN ('open','running','check'))",
        [a.doc],
    )?;
    link(
        db,
        a.doc,
        a.version,
        turn,
        if kind == "wait" {
            "等资料补齐后继续"
        } else {
            "交付后跟进使用条件"
        },
    )?;
    Ok(
        json!({"doc":a.doc,"version":a.version,"task":id,"recorded":true,"kind":kind,
       "cue":cue,"until":label,"sources":"仅核对可读的聊天消息与项目资料，不访问外部群聊"}),
    )
}
