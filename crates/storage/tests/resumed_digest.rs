use agent_protocol::{FILE_PART_BYTES, SpaceKind, new_id};
use agent_storage::{Store, parts::Transfer};
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;

#[test]
fn resumed_upload_checks_the_unseen_tail_before_sealing() -> Result<()> {
    let home = tempfile::tempdir()?;
    let owner = new_id();
    let open = || Store::open(home.path()).map(|s| s.for_uploader(owner.clone()));
    let bytes = vec![b'a'; FILE_PART_BYTES + 1];
    let size = bytes.len() as i64;
    let expected = agent_domain::digest(&bytes);
    for valid in [true, false] {
        let store = open()?;
        let space = store.create_space(SpaceKind::Project, "校验续传")?.id;
        let id = uuid::Uuid::new_v4().simple().to_string();
        store.transfer(Transfer::BeginImport {
            space: space.clone(),
            id: id.clone(),
            files: serde_json::from_value(json!([
                {"name":"sample.txt","size":size,"sha256":expected}
            ]))?,
        })?;
        let ticket = serde_json::from_value(json!({"id":id,"space":space,"position":0}))?;
        let start = store.transfer(Transfer::Start {
            size,
            ticket: Some(ticket),
        })?;
        let payload = start["id"].as_str().unwrap().to_owned();
        store.transfer(Transfer::Append {
            id: payload.clone(),
            offset: 0,
            data: STANDARD.encode(&bytes[..FILE_PART_BYTES]),
        })?;
        drop(store);
        let store = open()?;
        store.transfer(Transfer::Append {
            id: payload.clone(),
            offset: FILE_PART_BYTES as i64,
            data: STANDARD.encode(if valid { b"a" } else { b"b" }),
        })?;
        let result = store.transfer(Transfer::Finish {
            id: payload.clone(),
        });
        let db = rusqlite::Connection::open(home.path().join("assistant.sqlite3"))?;
        let digest: Option<String> = db.query_row(
            "SELECT digest FROM payloads WHERE id=?1",
            [&payload],
            |row| row.get(0),
        )?;
        if valid {
            assert_eq!(result?["id"], payload);
            assert_eq!(digest.as_ref(), Some(&expected));
        } else {
            assert!(result.is_err(), "changed tail must not seal");
            assert_eq!(digest, None);
        }
    }
    Ok(())
}
