//! Only the server advertises budget availability and accepted settings.
use super::*;
use slint::Model;

fn describe(w: &Value) -> String {
    let percent = |key: &str| {
        w[key]
            .as_f64()
            .map(|v| if v.fract()==0. {format!("{v:.0}%")} else {format!("{v:.1}%")})
            .unwrap_or_else(|| "待确认".into())
    };
    let samples=w["samples"].as_i64().unwrap_or_default();
    let read = |key: &str| w[key].as_str().unwrap_or("待确认");
    let minutes = w["minutes"].as_i64().unwrap_or(0);
    let span = if minutes % 1440 == 0 {
        format!("{} 天", minutes / 1440)
    } else if minutes % 60 == 0 {
        format!("{} 小时", minutes / 60)
    } else {
        format!("{minutes} 分钟")
    };
    let mut line = format!(
        "{} · {span}窗口\n已用 {}　预留 {}　待核账 {}　误差留量 {}\n",
        read("limit"),
        percent("used"),
        percent("reserve"),
        percent("held"),
        percent("guard")
    );
    match w["reserved_for"].as_str(){
        Some("peak")=>line.push_str("按近 30 天同类窗口的日常用量峰值预留，含并行任务。\n"),
        Some("queue")=>line.push_str("预留量已提高，供排队中的任务使用。\n"),
        _=>{}
    }
    if let Some(expected) = w["expected"].as_f64() {
        line.push_str(&format!(
            "可用 {}　预计单次 {expected:.0}%（{samples} 次记录）",
            percent("free")
        ));
    } else {
        line.push_str(&format!(
            "可单独核算的记录有 {samples} 次，至少需要 3 次。"
        ));
    }
    line.push_str(&format!(
        "\n读取 {}　重置 {}",
        read("read_time"),
        read("reset_time")
    ));
    line
}

pub fn update(ui: &Chat, v: &Value) {
    let floor = v["floor"].as_i64().unwrap_or(50) as i32;
    ui.set_quota_floor(floor);
    ui.set_quota_revision(v["revision"].as_i64().unwrap_or_default() as i32);
    ui.set_quota_scope(v["scope"].as_str().unwrap_or_default().into());
    let reason = v["reason"].as_str().unwrap_or("余量待确认");
    let bytes = v["check_bytes"].as_i64().unwrap_or_default();
    let target = if bytes > 0 {
        format!("排队中最长的核对输入为 {bytes} 字节。")
    } else {
        "按小型请求估算。".into()
    };
    ui.set_quota_label(if v["ready"] == true {
        "每次跟进前重新核对可用余量".into()
    } else {
        format!("{reason}，暂缓额外探索").into()
    });
    let rows = v["windows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(describe)
        .collect::<Vec<_>>();
    ui.set_quota_detail(format!("{target}\n{}", rows.join("\n\n")).into());
    let mut scopes = ui.get_scopes().iter().collect::<Vec<_>>();
    for row in &mut scopes {
        if !ui.get_configured() {
            row.needle = "未启用后台探索".into();
        } else if !row.followed {
            row.needle = "未授权".into();
        } else if let Some(msg) = v["projects"][row.id.to_string()].as_str() {
            row.needle = msg.into();
        } else {
            row.needle = "正在核对跟进状态".into();
        }
    }
    let watching=scopes.iter().filter(|r|r.followed).collect::<Vec<_>>();
    ui.set_review_status(match watching.as_slice() {
        []=>Default::default(),
        [only]=>format!("{} · {}",only.title,only.needle).into(),
        [first,..] if watching.iter().all(|r|r.needle==first.needle) =>
            format!("正在留意 {} 处内容，{}",watching.len(),first.needle).into(),
        _=>format!("正在留意 {} 处内容，点「跟进范围」查看各自的进度。",watching.len()).into()
    });
    ui.set_scopes(Rc::new(VecModel::from(scopes)).into());
}
pub fn install(ui: &Chat) {
    let weak = ui.as_weak();
    ui.on_quota_change(move|value|{
        let Some(ui)=weak.upgrade() else{return};
        let v=if value<0{json!({"op":"quota_refresh"})}else{
            json!({"op":"quota_policy","scope":ui.get_quota_scope().as_str(),"revision":ui.get_quota_revision(),"floor":value})
        };
        if !write(v){ui.set_feedback_notice("无法连接主服务，保留原设置。".into());}
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peak_explains_why_more_than_the_selected_minimum_is_reserved() {
        let text=describe(&json!({"minutes":120,"limit":"普通额度","samples":3,"used":38.5,
            "reserve":69,"reserved_for":"peak","expected":5,"free":0}));
        assert!(text.contains("预留 69%") && text.contains("已用 38.5%") && text.contains("含并行任务"));
        assert!(!text.contains("待确认%"));
    }
    #[test]
    fn a_window_of_three_hours_is_not_a_weekly_allowance() {
        let msg = describe(
            &json!({"minutes":180,"limit":"common","read_time":"12:05","reset_time":"14:36","samples":1,"held":4.0}),
        );
        assert!(
            msg.contains("3 小时")
                && msg.contains("12:05")
                && msg.contains("14:36")
                && msg.contains("待核账 4%")
        );
        assert!(!msg.contains("扣除各项后剩"));
    }
}
