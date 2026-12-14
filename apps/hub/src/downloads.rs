//! Authenticated single-range downloads for PDF.js and streaming original files.
use crate::App;
use crate::devices::Download;
use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone)]
struct Session {
    host: HeaderMap,
    file: Arc<Download>,
    expires: Instant,
    active: Arc<AtomicBool>,
}
type Sessions = Arc<tokio::sync::Mutex<HashMap<String, Session>>>;

// A browser player cannot set the application's bearer header. Give it a
// random, read-only URL bound to one version in this particular local server.
// No session token or user-chosen URL is embedded in a media element.
pub(super) fn playback() -> Router<Arc<App>> {
    let sessions: Sessions = Arc::default();
    Router::new()
        .route("/api/play/{id}/{version}", post(open))
        .route("/api/play/{ticket}", delete(release))
        .route("/play/{ticket}", get(play))
        .layer(Extension(sessions))
}
async fn open(
    State(app): State<Arc<App>>,
    Extension(pool): Extension<Sessions>,
    Path((id, version)): Path<(String, i64)>,
    headers: HeaderMap,
) -> Response {
    let Ok(file) = app.download(&headers, id, version).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !is_media(&file.mime) {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let mut pool = pool.lock().await;
    pool.retain(|_, entry| entry.expires > Instant::now());
    if pool.len() >= 32 {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let ticket = agent_protocol::new_id();
    let mut host = HeaderMap::new();
    if let Some(owner) = headers.get("x-workspace") {
        host.insert("x-workspace", owner.clone());
    }
    pool.insert(
        ticket.clone(),
        Session {
            host,
            file: Arc::new(file),
            expires: Instant::now() + Duration::from_secs(8 * 3600),
            active: Arc::new(AtomicBool::new(true)),
        },
    );
    Json(ticket).into_response()
}
fn is_media(mime: &str) -> bool {
    mime.split_once('/').is_some_and(|(kind, sub)| {
        matches!(kind, "video" | "audio")
            && !sub.is_empty()
            && sub
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._+".contains(&b))
    })
}
async fn release(Extension(pool): Extension<Sessions>, Path(ticket): Path<String>) -> StatusCode {
    if let Some(session) = pool.lock().await.remove(&ticket) {
        session.active.store(false, Ordering::Release)
    }
    StatusCode::NO_CONTENT
}
async fn play(
    State(app): State<Arc<App>>,
    Extension(pool): Extension<Sessions>,
    Path(ticket): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(session) = pool.lock().await.get(&ticket).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if session.expires <= Instant::now()
        || app.ensure_workspace(&session.host).await.is_err()
        || headers
            .get("sec-fetch-site")
            .is_some_and(|v| v != "same-origin")
        || headers
            .get("sec-fetch-dest")
            .is_some_and(|v| v != "audio" && v != "video")
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    serve(session.file, headers, Some(session.active))
}

pub(super) async fn download(
    State(app): State<Arc<App>>,
    Path((id, version)): Path<(String, i64)>,
    headers: HeaderMap,
) -> Response {
    let Ok(file) = app.download(&headers, id, version).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    serve(Arc::new(file), headers, None)
}
fn serve(file: Arc<Download>, headers: HeaderMap, play: Option<Arc<AtomicBool>>) -> Response {
    let size = file.size;
    let mime = if play.is_some() {
        match file.mime.as_str() {
            "audio/x-wav" => "audio/wav",
            "video/x-m4v" => "video/mp4",
            "audio/x-m4a" => "audio/mp4",
            other => other,
        }
    } else {
        "application/octet-stream"
    };
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(
            header::CONTENT_DISPOSITION,
            if play.is_some() {
                "inline"
            } else {
                "attachment"
            },
        )
        .header(header::ACCEPT_RANGES, "bytes");
    let (start, end) = if let Some(range) = headers.get(header::RANGE) {
        let Some(span) = range.to_str().ok().and_then(|v| byte_range(v, size)) else {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{size}"))],
            )
                .into_response();
        };
        response = response.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{size}", span.0, span.1 - 1),
        );
        span
    } else {
        (0, size)
    };
    let stream = futures_util::stream::try_unfold(
        (start, file, play),
        move |(pos, file, play)| async move {
            if pos >= end
                || play
                    .as_ref()
                    .is_some_and(|live| !live.load(Ordering::Acquire))
            {
                return Ok::<_, std::io::Error>(None);
            }
            let len = (end - pos).min(agent_protocol::FILE_PART_BYTES as i64) as usize;
            let bytes = file
                .read(pos, len)
                .await
                .map_err(|_| std::io::Error::other("文件传输中断"))?;
            Ok(Some((bytes, (pos + len as i64, file, play))))
        },
    );
    response
        .header(header::CONTENT_LENGTH, end - start)
        .body(Body::from_stream(stream))
        .expect("fixed headers")
}

// Return a half-open interval. Clamp an oversized end, never a start past EOF.
fn byte_range(value: &str, size: i64) -> Option<(i64, i64)> {
    fn number(raw: &str) -> Option<i64> {
        if !raw.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        raw.parse().ok()
    }
    let (from, to) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
    let (start, end) = if from.is_empty() {
        ((size - number(to)?).max(0), size)
    } else {
        (
            number(from)?,
            if to.is_empty() {
                size
            } else {
                number(to)?.saturating_add(1).min(size)
            },
        )
    };
    (end > start).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_are_bounded_by_the_actual_original() {
        assert_eq!(byte_range("bytes=0-0", 13), Some((0, 1)));
        assert_eq!(byte_range("bytes=-4", 13), Some((9, 13)));
        assert_eq!(byte_range("bytes=9-", 13), Some((9, 13)));
        assert_eq!(byte_range("bytes=4-999", 13), Some((4, 13)));
        assert_eq!(byte_range("bytes=0-", 0), None);
        for range in [
            "bytes=-0",
            "bytes=13-",
            "bytes=7-5",
            "bytes=1-2,4-5",
            "items=1-2",
            "bytes=1--1",
            "bytes=-",
        ] {
            assert_eq!(byte_range(range, 13), None);
        }
    }
}
