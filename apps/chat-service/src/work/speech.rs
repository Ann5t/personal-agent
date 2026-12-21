//! Only unambiguous requests about this visible finding enter the same
//! control path as the buttons. Quotes, opinions and mixed requests stay chat.
use super::*;

pub(super) const CLOSED: &str =
    "跟进范围已关闭，这一步已发出，仍按原交办等待结果。你可以停止这一步。";

fn command(text: &str) -> Option<&'static str> {
    let value = text
        .trim()
        .trim_end_matches(['。', '！', '!', '？', '?', '吧', '啊', '呀', '呢']);
    let value = value.strip_prefix("请").unwrap_or(value).trim();
    match value {
        "进度"
        | "到哪了"
        | "到哪儿了"
        | "做到哪了"
        | "现在到哪了"
        | "进展如何"
        | "进度怎么样"
        | "看一下进度"
        | "看看进度"
        | "汇报进度"
        | "汇报一下进度"
        | "进度怎么样了"
        | "进度如何"
        | "目前进度如何"
        | "现在进度怎么样"
        | "现在进度怎么样了" => Some("status"),
        _ if text.trim().ends_with(['?', '？']) => None,
        "取消跟进" | "取消关注" | "别跟进了" | "不要再跟进了" | "这条不用再跟进了" | "停止跟进" => {
            Some("unwatch")
        }
        "先停一下" | "先停一停" | "先暂停" | "暂停" | "暂停开发" | "停下" | "停止" | "停止任务"
        | "停一下" | "停下这一步" | "别做了" => Some("stop"),
        "交回空闲跟进" | "交回空闲跟进，保留关注" | "改为空闲跟进" => {
            Some("return")
        }
        "替我跟进" | "替我跟进，有结果告诉我" | "有余量再帮我跟进这条" => {
            Some("watch")
        }
        "现在交办" | "就核对这一步" | "只查这一次" | "就按这个核对一次" => {
            Some("assign")
        }
        _ if ["只验证", "只核对", "只检查", "这次只核对", "先只验证"]
            .iter()
            .any(|prefix| {
                value.strip_prefix(prefix).is_some_and(|s| {
                    !s.trim().is_empty()
                        && s.chars().count() <= 80
                        && !s.contains([
                            '。', '？', '?', '，', '、', ',', '\n', '；', '“', '”', '"', '如', '吗',
                        ])
                })
            }) =>
        {
            Some("assign")
        }
        _ => None,
    }
}

pub(crate) fn reply(
    tx: &Connection,
    room: i64,
    device: &str,
    key: &str,
    text: &str,
    message: i64,
) -> Result<bool> {
    let Some(mut action) = command(text) else {
        return Ok(false);
    };
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM reply_files WHERE message=?)",
        [message],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(false);
    }
    let v = status(tx, room)?;
    if v.is_null() {
        return Ok(false);
    }
    if action == "status" && v["step"] == 0 && v["watch"] != true {
        return Ok(false);
    }
    if action == "stop" && v["active"] != true {
        if v["watch"] == true {
            action = "unwatch"
        } else {
            return Ok(false);
        }
    }
    let active = v["active"] == true;
    let scope = if text.contains("只") && text.contains(['核', '查', '验']) {
        text
    } else {
        ""
    };
    let response = if action == "status" {
        format!(
            "{}。{}",
            v["label"].as_str().unwrap_or_default(),
            if active {
                "本次只查看进度，原安排不变。"
            } else if v["state"] == "done" && v["has_result"] == true {
                "上次核对已完成，可以在这条发现下查看结果。"
            } else {
                "没有正在进行的检查。"
            }
        )
    } else if action == "assign" && v["can_assign"] != true {
        "这条发现还有一步在进行。若要更换范围，先停止当前任务，再交办新的一步。".into()
    } else if action == "return"
        && v["normal"] == true
        && v["issued"] == true
        && v["allowed"] != true
    {
        CLOSED.into()
    } else if action == "return" && v["normal"] != true {
        "这条发现目前没有可交回的委托。".into()
    } else {
        let c = Change {
            device,
            request: key,
            room,
            item: v["item"].as_i64().context("item")?,
            expected: v["revision"].as_i64().context("revision")?,
            step: v["step"].as_i64().unwrap_or_default(),
            action,
            scope,
        };
        change(tx, &c)?;
        let latest = status(tx, room)?;
        if action == "unwatch" && latest["normal"] == true {
            "已取消空闲跟进。单独交办的这一步仍会继续。".into()
        } else if action == "unwatch" {
            "已取消这条发现的空闲跟进。".into()
        } else {
            latest["label"].as_str().unwrap_or_default().to_string()
        }
    };
    let turn: i64 = tx.query_row(
        "INSERT INTO turns(seq,room,prompt,reply,state)
        VALUES((SELECT high+1 FROM chat_ids WHERE kind='turn'),?,?,?,'complete') RETURNING seq",
        params![room, text, response],
        |r| r.get(0),
    )?;
    tx.execute("UPDATE rooms SET last_seq=? WHERE id=?", [turn, room])?;
    tx.execute(
        "UPDATE discovery_receipts SET turn=? WHERE message=?",
        [turn, message],
    )?;
    tx.execute("DELETE FROM waiting WHERE id=?", [message])?;
    Ok(true)
}
