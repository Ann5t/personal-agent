slint::include_modules!();
use serde_json::Value;
use slint::{Model, ModelRc, SharedString, VecModel};
use std::rc::Rc;
use std::time::Instant;

fn main() -> Result<(), slint::PlatformError> {
    let started = Instant::now();
    let app = AppWindow::new()?;
    let path = std::env::var("PA_SLINT_SNAPSHOT").unwrap_or_else(|_| {
        format!("{}/sample-overview.json", env!("CARGO_MANIFEST_DIR"))
    });
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read snapshot {path}: {e}"));
    let json: Value = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("parse snapshot: {e}"));
    let spaces = json.get("spaces").and_then(Value::as_array).cloned().unwrap_or_default();
    let all_titles: Vec<SharedString> = spaces.iter().filter_map(|s| s.get("title").and_then(Value::as_str)).map(Into::into).collect();
    let all_summaries: Vec<SharedString> = spaces.iter().map(|s| {
        let id = s.get("id").and_then(Value::as_str).unwrap_or("");
        let kind = s.get("kind").and_then(Value::as_str).unwrap_or("");
        let rev = s.get("revision").and_then(Value::as_i64).unwrap_or(0);
        format!("id {id} · {kind} · revision {rev}").into()
    }).collect();
    let count = all_titles.len();
    let titles_model = Rc::new(VecModel::from(all_titles.clone()));
    let summaries_model = Rc::new(VecModel::from(all_summaries.clone()));
    app.set_project_titles(ModelRc::from(titles_model.clone()));
    app.set_project_summaries(ModelRc::from(summaries_model.clone()));
    let version = json.get("version").and_then(Value::as_str).unwrap_or("未知");
    let platform = json.get("platform").and_then(Value::as_str).unwrap_or("未知");
    app.set_source_label(format!("真实本地Hub {version} · {platform} · {count} 个项目 · overview快照已加载").into());
    let full_titles = all_titles.clone();
    let full_summaries = all_summaries.clone();
    let model_for_filter = titles_model.clone();
    let summaries_for_filter = summaries_model.clone();
    app.on_filter_changed(move |query| {
        let q = query.trim().to_lowercase();
        let mut titles = Vec::new();
        let mut summaries = Vec::new();
        for (i, title) in full_titles.iter().enumerate() {
            if q.is_empty() || title.to_lowercase().contains(&q) {
                titles.push(title.clone());
                summaries.push(full_summaries[i].clone());
            }
        }
        model_for_filter.set_vec(titles);
        summaries_for_filter.set_vec(summaries);
    });
    let weak = app.as_weak();
    app.on_select(move |index| {
        let Some(app) = weak.upgrade() else { return };
        let visible = app.get_project_titles();
        if let Some(title) = visible.row_data(index as usize) {
            app.set_selected_title(title);
            app.set_selected_summary(all_summaries.get(index as usize).cloned().unwrap_or_default());
            app.set_selected_index(index);
        }
    });
    app.set_load_label(format!("数据加载与界面构建：{} ms（含 JSON 解析、{} 项模型填充）", started.elapsed().as_millis(), count).into());
    if std::env::var("PA_SLINT_SELF_TEST").is_ok() {
        app.invoke_filter_changed("300".into());
        let matched = app.get_project_titles().row_count();
        app.invoke_select(0);
        let picked = app.get_selected_title().to_string();
        let summary = app.get_selected_summary().to_string();
        println!("FILTER_SELECT_SELFTEST matched={matched} title={picked} summary={summary}");
        assert_eq!(matched, 1);
        assert!(picked.contains("300"));
        assert!(summary.contains("project"));
        return Ok(());
    }
    app.show()?;
    if let Ok(ready) = std::env::var("PA_SLINT_READY_FILE") {
        let _ = std::fs::write(ready, format!("{} ms\n", started.elapsed().as_millis()));
    }
    app.run()
}
