use crate::App;
use agent_domain::{self as rules, Invalid};
use agent_protocol::{Choice, Draft, Send as UserSend, ServiceInput, SpaceKind, Upload};
use agent_storage::{Dispatch, EditSpace, Store};
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json, to_value};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Overview,
    Chatgpt {
        input: crate::chatgpt::Action,
    },
    Preview {
        input: crate::devices::preview::Request,
    },
    Goal {
        message: String,
    },
    AdjustGoal {
        message: String,
        revision: i64,
        change: agent_protocol::goals::Change,
    },
    Inbox {
        #[serde(default)]
        archived: bool,
        focus: Option<String>,
        before: Option<(i64, String)>,
    },
    SetInbox {
        policy: agent_protocol::inbox::Policy,
        generation: i64,
    },
    AllowInbox {
        space: String,
        allow: bool,
    },
    Notice {
        id: String,
        action: agent_protocol::inbox::NoticeAction,
    },
    ResumeTopic {
        topic: String,
    },
    MuteTopic {
        topic: String,
    },
    CheckInbox,
    NoticePdf {
        id: String,
        notice: String,
    },
    InboxSignal,
    Targets,
    RetrySearch {
        message: String,
        source: String,
        attempt: u32,
    },
    ProposeRun {
        message: String,
        target: String,
        code: String,
        request: String,
    },
    Decide {
        id: String,
        fingerprint: String,
        decision: agent_protocol::runs::Decision,
        recipient: Option<String>,
        input: Option<agent_protocol::runs::Input>,
    },
    PreviewResult {
        id: String,
    },
    KeepResult {
        id: String,
        fingerprint: String,
        revise: bool,
    },
    Reading {
        key: String,
    },
    Cursor {
        key: String,
    },
    SaveCursor {
        key: String,
        base: i64,
        position: agent_protocol::Reading,
    },
    Bookmark {
        key: String,
        position: agent_protocol::Reading,
    },
    IndexPdf {
        id: String,
        version: i64,
        digest: String,
        pages: Vec<String>,
    },
    Draft {
        space: Option<String>,
    },
    SaveDraft {
        space: Option<String>,
        draft: Box<Draft>,
        uploads: Option<Vec<Upload>>,
    },
    Location,
    #[cfg(not(target_os = "android"))]
    CheckUpdate,
    #[cfg(windows)]
    InstallUpdate {
        version: String,
    },
    Create {
        kind: SpaceKind,
        title: String,
    },
    Edit {
        id: String,
        revision: i64,
        edit: EditSpace,
    },
    Thread {
        id: String,
        before: Option<String>,
    },
    Search {
        query: String,
        space: Option<String>,
    },
    Files {
        space: Option<String>,
    },
    Trash {
        space: Option<String>,
    },
    DeleteFile {
        space: String,
        id: String,
        base: i64,
    },
    RecoverFile {
        space: String,
        id: String,
        removed: i64,
    },
    PurgeFile {
        space: String,
        id: String,
        removed: i64,
    },
    Thumbnail {
        id: String,
        version: i64,
    },
    Content {
        id: String,
        version: Option<i64>,
        #[serde(default)]
        download: bool,
    },
    Upload {
        space: String,
        files: Vec<Upload>,
    },
    WriteNote {
        space: String,
        message: String,
        title: String,
        text: String,
        base: Option<i64>,
    },
    Share {
        id: String,
        shared: bool,
    },
    Versions {
        id: String,
    },
    Revise {
        id: String,
        base: i64,
        file: Upload,
    },
    Restore {
        id: String,
        base: i64,
        version: i64,
    },
    Configure {
        input: ServiceInput,
    },
    Discover {
        input: ServiceInput,
    },
    RemoveService {
        id: String,
    },
    Defaults {
        choice: Choice,
    },
    Send {
        input: Box<UserSend>,
    },
    Stop {
        id: String,
    },
    Mark {
        id: String,
        known: bool,
    },
}

impl App {
    pub async fn execute(&self, command: Command) -> Result<Value> {
        use Command::*;
        let db = self.db.clone();
        if let Decide {
            id,
            decision: agent_protocol::runs::Decision::Allow,
            input: Some(_),
            ..
        } = &command
            && !self.supports_files(&db.run_target(id)?).await
        {
            return Err(Invalid("这台电脑暂时不能接收文件。请检查连接并更新执行端。").into());
        }
        match command {
            #[cfg(not(target_os = "android"))]
            CheckUpdate => Ok(json!(
                tokio::task::spawn_blocking(crate::desktop::releases::latest).await??
            )),
            #[cfg(windows)]
            InstallUpdate { version } => {
                tokio::task::spawn_blocking(move || crate::desktop::releases::install(&version))
                    .await??;
                Ok(Value::Null)
            }
            Chatgpt { input } => self.plan_action(None, input).await,
            Thumbnail { id, version } => {
                let bytes = crate::thumbnail::read(db, id, version).await?;
                Ok(json!(bytes.map(|preview| STANDARD.encode(preview))))
            }
            Preview { input } => self.preview(None, input).await,
            AdjustGoal {
                message,
                revision,
                change,
            } => {
                let next = self.db.adjust_goal(&message, revision, change)?;
                self.changed();
                if let Some(rev) = next {
                    let app = self.clone();
                    tokio::spawn(async move {
                        app.advance_goal(message, rev, None).await;
                    });
                }
                Ok(json!({"running":next.is_some()}))
            }
            Targets => Ok(to_value(self.targets().await)?),
            ProposeRun {
                message,
                target,
                code,
                request,
            } => {
                let target = self
                    .targets()
                    .await
                    .into_iter()
                    .find(|t| t.id == target)
                    .ok_or(Invalid("这台设备不在线或没有开放执行。请查看“我的设备”。"))?;
                let run = db.propose_script(
                    &message,
                    &agent_protocol::runs::Proposal {
                        target,
                        title: "运行回答里的 Python 代码".into(),
                        code,
                    },
                    &request,
                )?;
                self.changed();
                Ok(to_value(run)?)
            }
            Discover { mut input } => {
                input.service.endpoint = rules::endpoint(&input.service.endpoint)?;
                if input.service.api == agent_protocol::Api::Chatgpt
                    || rules::openai_endpoint(&input.service.endpoint)
                {
                    return Err(rules::USE_CHATGPT.into());
                }
                let key = match input.key {
                    Some(s) => zeroize::Zeroizing::new(s),
                    None if input.service.id.is_empty() => zeroize::Zeroizing::new(String::new()),
                    None => {
                        // An edited form may never redirect an existing secret.
                        let existing = db
                            .overview()?
                            .services
                            .into_iter()
                            .find(|s| {
                                s.id == input.service.id
                                    && rules::same_credentials(s, &input.service)
                            })
                            .ok_or(Invalid("接口地址已改变，请添加新服务。"))?;
                        db.credential(&existing)?
                    }
                };
                Ok(to_value(self.http.discover(&input.service, &key).await?)?)
            }
            CheckInbox => Ok(to_value(self.check_inbox(true).await?)?),
            RetrySearch {
                message,
                source,
                attempt,
            } => {
                let (service, query, claim) = db.start_retry(&message, &source, attempt)?;
                self.changed();
                let result = self.lookup_web(&service, &query).await;
                db.complete_retry(&message, &service, claim, result)?;
                self.changed();
                Ok(Value::Null)
            }
            Send { input } => {
                let dispatch = tokio::task::spawn_blocking(move || db.begin(&input)).await??;
                match dispatch {
                    Dispatch::Existing(sent) => Ok(to_value(sent)?),
                    Dispatch::Start(turn) => {
                        let result = to_value(&turn.sent)?;
                        self.changed();
                        let app = self.clone();
                        tokio::spawn(async move {
                            app.run_turn(*turn).await;
                        });
                        Ok(result)
                    }
                }
            }
            other => {
                let app = self.clone();
                tokio::task::spawn_blocking(move || {
                    let before = db.revision()?;
                    let result = local(&db, other);
                    if db.revision()? != before {
                        app.changed();
                    }
                    result
                })
                .await?
            }
        }
    }
}
fn local(db: &Store, command: Command) -> Result<Value> {
    use Command::*;
    let result = match command {
        Overview => to_value(db.overview()?).map(|mut view| {
            view["worker_models"] = json!(true);
            view["thumbnails"] = json!(true);
            if let Some(offer) = crate::mobile_update::offer() {
                view["android_update"] = json!(offer);
            }
            view
        }),
        Preview { .. } | Thumbnail { .. } => unreachable!("preview is handled outside the store"),
        Goal { message } => to_value(db.goal(&message)?),
        AdjustGoal { .. } => unreachable!("control is handled by the scheduler"),
        InboxSignal => Ok(json!({"latest":db.inbox_signal()?})),
        Inbox {
            archived,
            focus,
            before,
        } => to_value(db.inbox_page(archived, focus.as_deref(), before)?),
        SetInbox { policy, generation } => to_value(db.set_inbox(&policy, generation)?),
        AllowInbox { space, allow } => to_value(db.allow_inbox(&space, allow)?),
        Notice { id, action } => to_value(db.notice_action(&id, action)?),
        ResumeTopic { topic } => to_value(db.resume_topic(&topic)?),
        MuteTopic { topic } => to_value(db.mute_topic(&topic)?),
        CheckInbox => unreachable!("scheduled outside the store"),
        NoticePdf { id, notice } => {
            use base64::Engine;
            let data = db.notice_pdf(&notice, &id)?;
            to_value(base64::engine::general_purpose::STANDARD.encode(data))
        }
        Reading { key } => to_value(db.reading(&key)?),
        Cursor { key } => to_value(db.cursor(&key)?),
        SaveCursor {
            key,
            base,
            position,
        } => to_value(db.save_cursor(&key, base, position)?),
        Bookmark { key, position } => to_value(db.bookmark(&key, &position)?),
        IndexPdf {
            id,
            version,
            digest,
            pages,
        } => to_value(db.index_pdf(&id, version, &digest, &pages)?),
        Location => to_value(db.location().parent()),
        #[cfg(not(target_os = "android"))]
        CheckUpdate => unreachable!("updates do not use the store"),
        #[cfg(windows)]
        InstallUpdate { .. } => unreachable!("updates do not use the store"),
        Draft { space } => {
            let mut value = to_value(db.draft(space.as_deref())?)?;
            value["uploads"] = to_value(db.draft_files(space.as_deref())?)?;
            Ok(value)
        }
        SaveDraft {
            space,
            draft,
            uploads,
        } => to_value(db.save_draft(space.as_deref(), &draft, uploads.as_deref())?),
        Create { kind, title } => to_value(db.create_space(kind, &title)?),
        Edit { id, revision, edit } => to_value(db.edit_space(&id, revision, edit)?),
        Thread { id, before } => to_value(db.thread(&id, before.as_deref())?),
        Search { query, space } => to_value(db.search(&query, space.as_deref())?),
        Files { space } => to_value(db.files(space.as_deref())?),
        Trash { space } => to_value(db.trash(space.as_deref())?),
        DeleteFile { space, id, base } => to_value(db.delete_file(&space, &id, base)?),
        RecoverFile { space, id, removed } => to_value(db.recover_file(&space, &id, removed)?),
        PurgeFile { space, id, removed } => to_value(db.purge_file(&space, &id, removed)?),
        Content {
            id,
            version,
            download,
        } => {
            let content = db.content(&id, version)?;
            let data = if download
                || content.document.mime.starts_with("image/")
                || content.document.mime == "application/pdf"
            {
                Some(STANDARD.encode(&content.data))
            } else {
                None
            };
            let table = if !download && content.document.name.to_ascii_lowercase().ends_with(".csv")
            {
                rules::tables::parse(&content.text)
            } else {
                None
            };
            let origin = db.result_origin(&id, content.document.version)?;
            let readable = if download {
                None
            } else {
                rules::pages::readable(&content.document.name, &content.text)
            };
            return Ok(
                json!({"document":content.document,"text":content.text,"data":data,"table":table,"origin":origin,"readable":readable}),
            );
        }
        Upload { space, files } => to_value(db.upload(&space, &rules::prepare(&files)?)?),
        WriteNote {
            space,
            message,
            title,
            text,
            base,
        } => match db.write_note(&space, &message, &title, &text, base) {
            Ok(document) => to_value(json!({"saved":document})),
            Err(error) => {
                let conflict = error.downcast::<agent_storage::NewerNote>()?;
                let other = db.content(&conflict.id, Some(conflict.version))?;
                to_value(json!({"newer":{"document":other.document,"text":other.text}}))
            }
        },
        Share { id, shared } => to_value(db.share_file(&id, shared)?),
        Versions { id } => to_value(db.versions(&id)?),
        Revise { id, base, file } => {
            let list = rules::prepare(&[file])?;
            to_value(db.revise(&id, base, &list[0], "手动更新")?)
        }
        Restore { id, base, version } => to_value(db.restore(&id, base, version)?),
        Configure { input } => to_value(db.configure(input)?),
        RemoveService { id } => to_value(db.remove_service(&id)?),
        Defaults { choice } => to_value(db.set_defaults(&choice)?),
        Stop { id } => to_value(db.stop(&id)?),
        Decide {
            id,
            fingerprint,
            decision,
            recipient,
            input,
        } => to_value(db.review_execution(
            &id,
            &fingerprint,
            decision,
            recipient.as_deref(),
            input,
        )?),
        PreviewResult { id } => to_value(db.preview_result(&id)?),
        KeepResult {
            id,
            fingerprint,
            revise,
        } => to_value(db.keep_result(&id, &fingerprint, revise)?),
        Mark { id, known } => to_value(db.mark(&id, known)?),
        Chatgpt { .. }
        | Discover { .. }
        | Send { .. }
        | RetrySearch { .. }
        | Targets
        | ProposeRun { .. } => {
            unreachable!("network commands are handled separately")
        }
    };
    Ok(result?)
}
