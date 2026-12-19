//! A project-specific statement stays in the original conversation. The model
//! cannot make it portable by quoting a different sentence from the same turn.
use anyhow::Result;
use rusqlite::Connection;

pub(super) fn restricted(text: &str) -> bool {
    let text = text
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(c, '\'' | '’' | '\u{200b}' | '*' | '_' | '“' | '”' | '-')
        })
        .flat_map(char::to_lowercase)
        .collect::<String>();
    const OPT_OUT: &[&str] = &[
        "别记",
        "不要记",
        "不需要记",
        "不用记",
        "不要保存",
        "别保存",
        "不存入",
        "不入记忆",
        "请勿记",
        "不许记",
        "不要跨",
        "别跨",
        "不跨项目",
        "不要用于其他",
        "仅限本次",
        "仅限当前",
        "仅限这次",
        "只限这次",
        "这次例外",
        "勿沿用",
        "不要沿用",
        "不要带到",
        "不要带去",
        "不适用于其他",
        "不代表我的偏好",
        "不是长期偏好",
        "dontremember",
        "donotremember",
        "dontsave",
        "donotsave",
        "privateonly",
        "donotstore",
        "dontstore",
        "keepthisprivate",
        "notageneralpreference",
        "dontcarry",
        "dontreuse",
        "donotreuse",
        "notinotherprojects",
        "notforotherprojects",
        "onlythistime",
        "thistimeonly",
        "justthistime",
        "onceonly",
        "onlyhere",
    ];
    if OPT_OUT.iter().any(|s| text.contains(s)) {
        return true;
    }
    // Require both a restriction and a scope. Merely mentioning a project or
    // saying "I only drink tea" does not make a statement local.
    text.split(['。', '！', '？', '!', '?', '.', ';', '；'])
        .any(|part| {
            let has = |words: &[&str]| words.iter().any(|word| part.contains(word));
            (has(&[
                "仅",
                "只限",
                "局限",
                "只在",
                "只对",
                "只适用",
                "只用于",
                "只用在",
                "只针对",
                "只放在",
                "只算",
                "只有",
                "专属",
                "特有",
                "特殊要求",
                "only",
                "justfor",
                "specificto",
                "scopedto",
                "limitedto",
            ]) && has(&[
                "项目",
                "工程",
                "任务",
                "课程",
                "门课",
                "作业",
                "课题",
                "报告",
                "客户",
                "对话",
                "聊天",
                "会话",
                "本次",
                "这次",
                "这轮",
                "当前",
                "本轮",
                "这里",
                "这份",
                "这个",
                "project",
                "task",
                "course",
                "assignment",
                "client",
                "report",
                "conversation",
                "thischat",
                "session",
                "thread",
                "thisone",
                "thisturn",
            ])) || (has(&[
                "其他项目",
                "别的项目",
                "其它项目",
                "其他对话",
                "以后",
                "其他地方",
            ]) && has(&[
                "别用",
                "别再用",
                "不要用",
                "不再用",
                "不适用",
                "不要照搬",
                "不沿用",
                "别沿用",
            ]))
        })
}

// Recheck existing extracted statements once on upgrade. Keep the owner's
// history intact. If another valid source exists, detach just the local one.
pub(super) fn upgrade(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS personal_checks(version INTEGER PRIMARY KEY)")?;
    if tx.execute("INSERT OR IGNORE INTO personal_checks VALUES(1)", [])? == 1 {
        let mut blocked = Vec::new();
        {
            let mut q = tx.prepare(
                "SELECT s.entry,s.source,t.prompt FROM personal_sources s
                JOIN turns t ON t.seq=s.source JOIN personal p ON p.id=s.entry WHERE p.retired=0",
            )?;
            let mut rows = q.query([])?;
            while let Some(row) = rows.next()? {
                if restricted(&row.get::<_, String>(2)?) {
                    blocked.push((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?));
                }
            }
        }
        for (entry, source) in blocked {
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM personal_sources WHERE entry=? AND source!=?)",
                [entry, source],
                |row| row.get::<_, bool>(0),
            )? {
                tx.execute(
                    "DELETE FROM personal_sources WHERE entry=? AND source=?",
                    [entry, source],
                )?;
                tx.execute(
                    "INSERT OR IGNORE INTO stale_personal
                   SELECT turn FROM personal_reads WHERE entry=?1 AND NOT EXISTS
                   (SELECT 1 FROM available_statements WHERE id=?1)",
                    [entry],
                )?;
            } else {
                tx.execute("UPDATE personal SET retired=1 WHERE id=?", [entry])?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}
