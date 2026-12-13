use super::*;
use agent_domain::PreparedFile;
use agent_protocol::{Paragraph, SpaceKind, new_id};
use tempfile::{TempDir, tempdir};

fn chat() -> (TempDir, Store, String, Reading) {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let space = db.create_space(SpaceKind::Chat, "读书时的想法").unwrap();
    let anchor = new_id();
    db.lock().unwrap().execute("INSERT INTO messages(id,space,role,body,phase,created,details) VALUES(?1,?2,'user','一段较长的文字','complete',1,'{}')",params![anchor,space.id]).unwrap();
    let pos = Reading {
        anchor,
        offset: -72,
        paragraph: Some(Paragraph {
            index: 1,
            offset: -2,
            height: 340,
        }),
        ..Reading::default()
    };
    (dir, db, format!("chat:{}", space.id), pos)
}

#[test]
fn reopening_does_not_move_the_conversation_or_emit_a_change() {
    let (dir, db, key, mut pos) = chat();
    let initial = db.revision().unwrap();
    let old = Reading {
        offset: 5,
        ..Reading::default()
    };
    db.bookmark(&key, &old).unwrap();
    assert!(db.cursor(&key).unwrap().position.is_none());
    assert!(db.save_cursor(&key, 0, pos.clone()).unwrap().accepted);
    pos.offset = -10;
    let result = db.save_cursor(&key, 0, pos).unwrap();
    assert!(!result.accepted);
    assert_eq!(result.revision, 1);
    drop(db);
    let reopened = Store::open(dir.path()).unwrap();
    assert_eq!(reopened.revision().unwrap(), initial);
    assert_eq!(reopened.reading(&key).unwrap().unwrap().offset, 5);
    let active = reopened.cursor(&key).unwrap().position.unwrap();
    assert_eq!(active.offset, -72);
    assert_eq!(active.paragraph.unwrap().height, 340);
}

#[test]
fn only_one_of_two_devices_can_commit_the_same_revision() {
    let (_dir, db, key, pos) = chat();
    let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
    let joins = [-7, -10].map(|offset| {
        let (db, key, mut pos, gate) = (db.clone(), key.clone(), pos.clone(), gate.clone());
        std::thread::spawn(move || {
            pos.offset = offset;
            gate.wait();
            db.save_cursor(&key, 0, pos).unwrap().accepted
        })
    });
    assert_eq!(
        joins
            .map(|j| j.join().unwrap())
            .iter()
            .filter(|v| **v)
            .count(),
        1
    );
    assert_eq!(db.cursor(&key).unwrap().revision, 1);
    assert!(db.save_cursor(&key, 1, pos).unwrap().accepted);
}

#[test]
fn no_unrelated_message_or_impossible_offsets() {
    let (_dir, db, key, mut pos) = chat();
    let other = db.create_space(SpaceKind::Project, "第二本书").unwrap();
    for wrong in [
        "revision",
        "chat:",
        &format!("chat:{}", other.id),
        &format!("{key}:suffix"),
        "reading:chat:one",
        "draft:",
    ] {
        assert!(db.save_cursor(wrong, 0, pos.clone()).is_err());
    }
    pos.offset = i32::MIN;
    assert!(db.save_cursor(&key, 0, pos.clone()).is_err());
    pos.offset = 15;
    pos.paragraph.as_mut().unwrap().height = 0;
    assert!(db.save_cursor(&key, 0, pos.clone()).is_err());
    pos.paragraph = None;
    pos.page = 2;
    assert!(db.save_cursor(&key, 0, pos).is_err());
    assert_eq!(db.cursor(&key).unwrap().revision, 0);
}

#[test]
fn pages_belong_to_one_pdf_version() {
    let dir = tempdir().unwrap();
    let db = Store::open(dir.path()).unwrap();
    let space = db.create_space(SpaceKind::Project, "分版阅读").unwrap();
    let book = |data: &[u8]| PreparedFile {
        name: "课本.pdf".into(),
        mime: "application/pdf".into(),
        shared: true,
        text: String::new(),
        data: data.to_vec(),
        digest: agent_domain::digest(data),
    };
    let file = db
        .upload(&space.id, &[book(b"%PDF-1.4")])
        .unwrap()
        .remove(0);
    let spot = |version: &str| format!("pdf:{}:{version}", file.id);
    let page = |num| Reading {
        page: num,
        ..Reading::default()
    };
    assert!(db.save_cursor(&spot("1"), 0, page(8)).unwrap().accepted);
    for invalid in ["01", "1:2", "0", "-1", "2"] {
        assert!(db.save_cursor(&spot(invalid), 0, page(2)).is_err());
    }
    db.revise(&file.id, 1, &book(b"%PDF-1.6"), "增补").unwrap();
    assert!(db.cursor(&spot("2")).unwrap().position.is_none());
    assert!(db.save_cursor(&spot("2"), 0, page(0)).is_err());
    assert!(db.save_cursor(&spot("2"), 0, page(1_000_001)).is_err());
    assert!(db.save_cursor(&spot("2"), 0, page(1)).unwrap().accepted);
    assert_eq!(db.cursor(&spot("1")).unwrap().position.unwrap().page, 8);
}
