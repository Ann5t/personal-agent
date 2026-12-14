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
    Window {
        input: crate::devices::windows::Request,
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
    Reminders,
    Reminder {
        change: agent_protocol::reminders::Change,
    },
    SetInbox {
        policy: agent_protocol::inbox::Policy,
        generation: i64,
    },
    Skills {
        space: Option<String>,
    },
    Skill {
        id: String,
        revision: i64,
    },
    ParseSkill {
        text: String,
    },
    SaveSkill {
        input: Box<agent_storage::skills::Saved>,
    },
    RemoveSkill {
        id: String,
        revision: i64,
    },
    Memories {
        space: Option<String>,
        source: Option<String>,
        #[serde(default)]
        term: String,
        #[serde(default)]
        offset: u32,
    },
    Remember {
        input: agent_storage::Remember,
    },
    PauseMemory {
        space: String,
        pause: bool,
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
    PublicDns {
        expected: agent_protocol::inbox::PublicDns,
        chosen: agent_protocol::inbox::PublicDns,
    },
    RetryNotice {
        id: String,
    },
    NoticeFile {
        project: Option<String>,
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
        access: Option<agent_protocol::runs::ReturnAccess>,
        input: Option<agent_protocol::runs::Input>,
    },
    PreviewResult {
        id: String,
    },
    KeepResult {
        id: String,
        fingerprint: String,
        base: Option<i64>,
    },
    Cursor {
        key: String,
    },
    SaveCursor {
        key: String,
        base: i64,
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
        #[serde(default)]
        watch: Vec<String>,
        before: Option<String>,
    },
    Search {
        category: Option<String>,
        #[serde(default)]
        offset: u32,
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
    Stage {
        #[serde(default)]
        local: bool,
        input: agent_storage::parts::Transfer,
    },
    Inspect {
        id: String,
        version: i64,
        input: crate::inspect::Request,
    },
    FileInfo {
        id: String,
        version: i64,
    },
    ReadPart {
        id: String,
        version: i64,
        offset: i64,
        length: usize,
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
        ticket: Option<agent_storage::parts::Ticket>,
    },
    WriteNote {
        space: String,
        message: String,
        title: String,
        text: String,
        base: Option<i64>,
    },
    SaveCopy {
        id: String,
        version: i64,
        destination: agent_storage::CopyDestination,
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
        #[serde(default)]
        ordinary: bool,
    },
    AcceptChange {
        message: String,
        candidate: String,
        base: i64,
    },
    Mark {
        id: String,
        known: bool,
    },
}

impl App {
    pub async fn execute(&self, command: Command) -> Result<Value> {
        self.execute_as(command, String::new()).await
    }
    pub(crate) async fn execute_as(&self, command: Command, actor: String) -> Result<Value> {
        use Command::*;
        let db = self.db.for_uploader(actor);
        if let Decide {
            id,
            decision: agent_protocol::runs::Decision::Allow,
            input: Some(_),
            ..
        } = &command
        {
            let target = db.run_target(id)?;
            if !self
                .targets()
                .await
                .iter()
                .any(|live| live.satisfies(&target))
            {
                return Err(
                    Invalid("这台设备暂时不能接收文件。请检查它是否在线并已开启执行。").into(),
                );
            }
        }
        match command {
            CheckUpdate => Ok(json!(crate::releases::latest().await?)),
            #[cfg(windows)]
            InstallUpdate { version } => {
                crate::releases::install(&version).await?;
                Ok(Value::Null)
            }
            Chatgpt { input } => self.plan_action(None, input).await,
            Thumbnail { id, version } => {
                let bytes = crate::thumbnail::read(db, id, version).await?;
                Ok(json!(bytes.map(|preview| STANDARD.encode(preview))))
            }
            Preview { input } => self.preview(None, input).await,
            Window { input } => self.window(None, input).await,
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
                let mut target = self
                    .targets()
                    .await
                    .into_iter()
                    .find(|t| t.id == target)
                    .ok_or(Invalid("这台设备不在线或没有开放执行。请查看“我的设备”。"))?;
                target.tools.clear();
                let run = db.propose_script(
                    &message,
                    &agent_protocol::runs::Proposal {
                        tool: None,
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
            RetryNotice { id } => {
                self.retry_notice_download(&id)?;
                Ok(Value::Null)
            }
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
            if let Some(offer) = crate::mobile_update::offer() {
                view["android_update"] = json!(offer);
            }
            view
        }),
        Window { .. } | Preview { .. } | Thumbnail { .. } => {
            unreachable!("preview is handled outside the store")
        }
        Goal { message } => to_value(db.goal(&message)?),
        AdjustGoal { .. } => unreachable!("control is handled by the scheduler"),
        InboxSignal => Ok(json!({"latest":db.inbox_signal()?})),
        Inbox {
            archived,
            focus,
            before,
        } => to_value(db.inbox_page(archived, focus.as_deref(), before)?),
        Reminders => to_value(db.reminders()?),
        Reminder { change } => to_value(db.reminder(change)?),
        Skills { space } => to_value(db.skills(space.as_deref())?),
        Skill { id, revision } => to_value(db.skill(&id, revision)?),
        ParseSkill { text } => to_value(agent_storage::skills::parse(&text)?),
        SaveSkill { input } => to_value(db.save_skill(*input)?),
        RemoveSkill { id, revision } => to_value(db.remove_skill(&id, revision)?),
        SetInbox { policy, generation } => to_value(db.set_inbox(&policy, generation)?),
        Memories {
            space,
            source,
            term,
            offset,
        } => to_value(db.memories(space.as_deref(), source.as_deref(), &term, offset)?),
        Remember { input } => to_value(db.remember(input)?),
        PauseMemory { space, pause } => to_value(db.pause_memory(&space, pause)?),
        AllowInbox { space, allow } => to_value(db.allow_inbox(&space, allow)?),
        Notice { id, action } => to_value(db.notice_action(&id, action)?),
        ResumeTopic { topic } => to_value(db.resume_topic(&topic)?),
        MuteTopic { topic } => to_value(db.mute_topic(&topic)?),
        PublicDns { expected, chosen } => to_value(db.set_public_dns(expected, chosen)?),
        RetryNotice { .. } | CheckInbox => unreachable!("scheduled outside the store"),
        NoticeFile {
            id,
            notice,
            project,
        } => to_value(db.open_notice_file(&notice, &id, project.as_deref())?),
        Cursor { key } => to_value(db.cursor(&key)?),
        SaveCursor {
            key,
            base,
            position,
        } => to_value(db.save_cursor(&key, base, position)?),
        IndexPdf {
            id,
            version,
            digest,
            pages,
        } => to_value(db.index_pdf(&id, version, &digest, &pages)?),
        Location => to_value(db.location().parent()),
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
        Thread { id, before, watch } => {
            to_value(db.watch_thread(&id, before.as_deref(), &watch)?)
        }
        Search {
            query,
            space,
            category,
            offset,
        } => to_value(db.search_page(&query, space.as_deref(), category.as_deref(), offset)?),
        Files { space } => to_value(db.files(space.as_deref())?),
        Trash { space } => to_value(db.trash(space.as_deref())?),
        DeleteFile { space, id, base } => to_value(db.delete_file(&space, &id, base)?),
        RecoverFile { space, id, removed } => to_value(db.recover_file(&space, &id, removed)?),
        PurgeFile { space, id, removed } => to_value(db.purge_file(&space, &id, removed)?),
        Stage { input, .. } => return db.transfer(input),
        Inspect { id, version, input } => return crate::inspect::read(db, &id, version, input),
        FileInfo { id, version } => to_value(db.download_header(&id, version)?),
        ReadPart {
            id,
            version,
            offset,
            length,
        } => to_value(STANDARD.encode(db.download_part(&id, version, offset, length)?)),
        Content {
            id,
            version,
            download,
        } => {
            let content = db.content(&id, version)?;
            let data = if !content.chunked
                && (download
                    || content.document.mime.starts_with("image/")
                    || content.document.mime == "application/pdf")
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
                json!({"document":content.document,"text":content.text,"data":data,"chunked":content.chunked,"table":table,"origin":origin,"readable":readable}),
            );
        }
        Upload {
            space,
            files,
            ticket,
        } => to_value(db.upload_import(&space, &db.prepare_uploads(&files)?, ticket.as_ref())?),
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
        SaveCopy {
            id,
            version,
            destination,
        } => to_value(db.save_copy(&id, version, destination)?),
        Share { id, shared } => to_value(db.share_file(&id, shared)?),
        Versions { id } => to_value(db.versions(&id)?),
        Revise { id, base, file } => {
            let list = db.prepare_uploads(&[file])?;
            to_value(db.revise(&id, base, &list[0], "手动更新")?)
        }
        Restore { id, base, version } => to_value(db.restore(&id, base, version)?),
        Configure { input } => to_value(db.configure(input)?),
        RemoveService { id } => to_value(db.remove_service(&id)?),
        Defaults { choice } => to_value(db.set_defaults(&choice)?),
        AcceptChange {
            message,
            candidate,
            base,
        } => to_value(db.accept_change(&message, &candidate, base)?),
        Stop { id, ordinary } => to_value(if ordinary {
            db.stop_answer(&id)?
        } else {
            db.stop(&id)?
        }),
        Decide {
            id,
            fingerprint,
            decision,
            recipient,
            access,
            input,
        } => to_value(db.review_execution(
            &id,
            &fingerprint,
            decision,
            recipient.as_deref(),
            input,
            access,
        )?),
        PreviewResult { id } => to_value(db.preview_result(&id)?),
        KeepResult {
            id,
            fingerprint,
            base,
        } => to_value(db.keep_result(&id, &fingerprint, base)?),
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
