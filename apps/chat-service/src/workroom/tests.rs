use super::*;

#[test]
fn every_transfer_invalidates_both_input_and_evidence() {
    let mut state = State {
        id: token(),
        stamp: token(),
        project: 7,
        kind: "pad".into(),
        control: Control::Person(2),
        seen: false,
    };
    let old = json!({"session":state.id,"frame":state.stamp});
    assert!(state.matches(&old) && state.can_drive(2) && !state.can_drive(3));
    state.switch(Control::Assistant(2, None));
    assert!(!state.can_drive(2) && !state.can_assist(7) && !state.matches(&old));
    state.switch(Control::Assistant(2, Some(7)));
    assert!(state.can_assist(7) && !state.can_assist(8) && !state.seen);
    state.seen = true;
    let observed = json!({"session":state.id,"frame":state.stamp});
    state.switch(Control::Person(3));
    assert!(!state.seen && !state.can_assist(7) && !state.matches(&observed));
    state.switch(Control::Assistant(3, Some(7)));
    assert!(!state.matches(&observed) && !state.seen);
    state.switch(Control::Paused);
    assert!(!state.can_drive(3) && !state.can_assist(7));
}

#[test]
fn screen_actions_never_select_a_program_or_destination() -> Result<()> {
    let frame = json!({"width":360,"height":560});
    let press =
        json!({"action":"tap","x":359,"y":559,"url":"file:///tmp","image":"fake","binary":"bad"});
    assert_eq!(
        input(&press, "web", &frame)?,
        json!({"action":"tap","x":359,"y":559})
    );
    for x in [json!(360), json!(-1), json!("0"), json!(0.1)] {
        assert!(input(&json!({"action":"tap","x":x,"y":1}), "html", &frame).is_err());
    }
    assert!(
        input(
            &json!({"action":"scroll","x":1,"y":1,"dy":701}),
            "web",
            &frame
        )
        .is_err()
    );
    assert!(input(&json!({"action":"key","key":"ctrl+v"}), "pad", &frame).is_err());
    assert!(input(&json!({"action":"text","value":"hello\n"}), "pad", &frame).is_err());
    assert!(input(&json!({"action":"text","value":"hi"}), "web", &frame).is_err());
    assert!(input(&json!({"action":"text","value":"2+3="}), "calc", &frame).is_ok());
    assert!(input(&json!({"action":"text","value":"no"}), "calc", &frame).is_err());
    assert!(input(&json!({"action":"size","wide":true}), "pad", &frame).is_err());
    assert!(input(&json!({"action":"extract"}), "pad", &frame).is_err());
    Ok(())
}

#[test]
fn approved_source_is_exact_and_has_no_host_options() -> Result<()> {
    assert_eq!(
        first(&json!({"kind":"pad","exe":"x","args":["abc"],"display":1}))?,
        json!({"action":"start","kind":"pad","wide":true})
    );
    assert!(first(&json!({"kind":"shell"})).is_err());
    assert!(first(&json!({"kind":"web","url":"http://example.org"})).is_err());
    assert!(first(&json!({"kind":"web","url":"https://me:pwd@example.org"})).is_err());
    assert!(first(&json!({"kind":"html","body":"x".repeat(1_048_577)})).is_err());
    let v = first(
        &json!({"kind":"html","body":"<b>试验</b>","url":"https://test.invalid/","wide":false}),
    )?;
    assert_eq!(
        v,
        json!({"action":"start","kind":"html","body":"<b>试验</b>","wide":false})
    );
    Ok(())
}

#[test]
fn malformed_or_mislabeled_images_are_not_confirmations() {
    let mut v = json!({"width":1,"height":1,"image":STANDARD.encode(b"nothing")});
    assert!(!valid_frame(&v));
    let mut bytes = std::io::Cursor::new(vec![]);
    image::RgbImage::new(1, 1)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    v["image"] = json!(STANDARD.encode(bytes.into_inner()));
    assert!(valid_frame(&v));
    v["width"] = json!(1100);
    assert!(!valid_frame(&v));
}

#[test]
fn notification_permission_never_changes_control() {
    for enabled in [true, false] {
        let mut p = crate::attention::Presence::default();
        p.update(&json!({"background":enabled,"foreground":true}));
        assert!(visible(&p));
        p.mobile = true;
        assert!(visible(&p));
        p.update(&json!({"background":enabled,"foreground":false}));
        assert!(!visible(&p));
    }
}

#[test]
fn a_handoff_rejects_links_with_login_secrets_and_cannot_grant_a_file_upload() {
    for link in [
        "https://docs.example/?access_token=example",
        "https://docs.example/?pass%77ord=example",
        "https://docs.example/#id_token=example",
    ] {
        assert!(first(&json!({"kind":"web","url":link})).is_err());
    }
    assert!(first(&json!({"kind":"web","url":"https://docs.example/?page=4#notes"})).is_ok());
    for op in ["upload", "download", "pay", "send", "open", "login", "run"] {
        assert!(
            input(
                &json!({"action":op,"path":"private","frame":"stale"}),
                "web",
                &json!({"width":360,"height":560})
            )
            .is_err()
        );
    }
}
