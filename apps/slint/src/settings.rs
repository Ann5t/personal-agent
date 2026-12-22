use crate::platform::{Services,Native};
use crate::{Chat, HOME, Ink, Peer, cached, direct_mode, persist, write};
use serde_json::{Value, json};
use slint::{ComponentHandle, VecModel};
use std::rc::Rc;

pub fn load(ui: &Chat) {
    if !direct_mode() || HOME.get().is_none() {
        return;
    }
    let mode = cached("appearance")
        .and_then(|v| v["mode"].as_i64())
        .unwrap_or(0)
        .clamp(0, 2);
    ui.global::<Ink>().set_mode(mode as i32);
    let saved = cached("connection").unwrap_or_default();
    let address=saved["address"].as_str().unwrap_or("");
    let local=crate::pairing::local_endpoint(address);
    let public=cached("invite-endpoint").unwrap_or_default();
    let suggested=saved["addresses"].as_array().and_then(|items|items.first()).and_then(Value::as_str);
    let endpoint=if let Some(first)=suggested {first}
        else if local {""} else if public["pin"]==saved["pin"] {public["address"].as_str().unwrap_or(address)}
        else {address};
    ui.set_endpoint(endpoint.into());
}

thread_local! { static CURRENT:std::cell::RefCell<String>=const{std::cell::RefCell::new(String::new())}; }
fn clear(ui:&Chat){
    CURRENT.take();
    ui.set_pairing_image(Default::default());
    ui.set_pairing_code("".into());
    ui.set_ticket_addresses(Default::default());
}
fn qr_image(line:&str)->Option<slint::Image>{
    let qr=qrcode::QrCode::new(line.as_bytes()).ok()?;
    let n=qr.width()+8;
    let mut buf=slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(n as u32,n as u32);
    for (i,p) in buf.make_mut_slice().iter_mut().enumerate(){
        let (x,y)=(i%n,i/n);
        let ink=x>=4 && y>=4 && x<n-4 && y<n-4 && qr[(x-4,y-4)]==qrcode::Color::Dark;
        let v=if ink {0} else {255};
        *p=slint::Rgb8Pixel::new(v,v,v);
    }
    Some(slint::Image::from_rgb8(buf))
}
fn device_request(action: &str, code: &str, value: &str) -> Value {
    if action == "allow_auto" {
        json!({"op":"peers","action":action,"peer":code,"stamp":value})
    } else {
        json!({"op":"peers","action":action,"peer":code,"value":value})
    }
}

fn peer(r: &Value) -> Peer {
    let s = |key: &str| r[key].as_str().unwrap_or("").into();
    let stamp = r["stamp"].as_str().unwrap_or_default();
    let automatic = r["automatic"] == true;
    Peer {
        code: s("id"),
        name: s("name"),
        online: r["online"] == true,
        executor: r["executor"] == true,
        automatic,
        can_schedule: r["executor"] == true && (automatic || !stamp.is_empty()),
        stamp: stamp.into(),
        local: r["self"] == true,
        platform: s("platform"),
        blocked: r["disabled"] == true,
        last: s("last"),
    }
}

pub fn install(ui: &Chat) {
    let weak = ui.as_weak();
    ui.on_theme(move |mode| {
        if let Some(ui) = weak.upgrade()
            && direct_mode()
            && HOME.get().is_some()
            && persist("appearance", &json!({"mode":mode})).is_err()
        {
            ui.set_peer_feedback("无法保存当前外观".into());
        }
    });
    let weak = ui.as_weak();
    ui.on_device_action(move |action,code,text|{
        let Some(ui)=weak.upgrade() else{return};
        if action=="export" {CURRENT.with_borrow(|v|if !v.is_empty(){Native::export(&ui,v)});return;}
        if matches!(action.as_str(),"close"|"discard"|"invite"|"invite_executor") {clear(&ui);}
        if action=="discard" {return;}
        if action=="close"{ui.set_server_version("".into());ui.set_peers(Default::default());}
        if !direct_mode() {
            ui.set_peer_feedback("连接独立服务端后可管理设备".into());
            return;
        }
        let text = if matches!(action.as_str(), "invite" | "invite_executor") {
            match crate::pairing::invite_endpoint(text.as_str()) {
                Ok(address) => address.into(),
                Err(hint) => {
                    ui.set_peer_feedback(hint.into());
                    return;
                }
            }
        } else { text };
        if !write(device_request(&action, &code, &text)) && action!="close"{
            ui.set_peer_feedback("正在重新连接…".into());
        }
    });
}
pub fn receive(ui: &Chat, v: &Value) {
    if !ui.get_prefs_open() {
        return;
    }
    if v["event"] == "peers" {
        let version = v["version"].as_str().filter(|s| {
            s.len() <= 48 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.'|b'-'|b'+'))
        }).unwrap_or_default();
        ui.set_server_version(version.into());
        let rows = v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(peer)
            .collect::<Vec<_>>();
        ui.set_peers(Rc::new(VecModel::from(rows)).into());
    } else if v["event"] == "peer_error" && v["reason"] == "executor_changed" {
        ui.set_peer_feedback("计算环境或授权已变，请核对设备列表后重新选择。".into());
    } else if v["event"] == "ticket" {
        let worker=v["executor"]==true;
        if ui.get_ticket_kind() != if worker {2} else {1} {return;}
        if let Some(line)=v["value"].as_str()
            && crate::pairing::valid_issued(line,worker)
            && let Some(code)=v["short"].as_str().filter(|s|s.len()==11 && s.bytes().all(|c|c.is_ascii_digit())) {
            let addresses=line.split_whitespace().nth(1).unwrap_or("");
            let addr=addresses.split(',').next().unwrap_or_default();
            ui.set_ticket_addresses(Rc::new(VecModel::from(addresses.split(',').map(slint::SharedString::from).collect::<Vec<_>>())).into());
            if let Some(saved)=cached("connection"){
                let _=persist("invite-endpoint",&json!({"pin":saved["pin"],"address":addr}));
                ui.set_endpoint(addr.into());
            }
            if !worker {
                CURRENT.set(line.to_owned());
                ui.set_pairing_image(qr_image(line).unwrap_or_default());
            }
            ui.set_pairing_code(format!("{}  {}  {}",&code[..3],&code[3..7],&code[7..]).into());
            ui.set_peer_feedback("".into());
            let weak=ui.as_weak();
            let current=code.to_owned();
            slint::Timer::single_shot(std::time::Duration::from_secs(600),move||{
                if let Some(ui)=weak.upgrade() && ui.get_pairing_code().replace(' ',"")==current {
                    clear(&ui);ui.set_peer_feedback("连接码已过期，请重新生成".into());
                }
            });
        }else{ui.set_peer_feedback("邀请不完整，请重新生成连接码。".into());}
    } else {
        ui.set_peer_feedback("操作未完成，请检查设备状态或服务端地址".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_work_requires_the_reviewed_stamp_but_revocation_always_works() {
        let mut row = json!({"id":"desk","executor":true,"automatic":false});
        assert!(!peer(&row).can_schedule);
        row["automatic"] = json!(true);
        assert!(peer(&row).can_schedule && peer(&row).automatic);
        row["automatic"] = Value::Null;
        row["stamp"] = json!("a".repeat(32));
        let reviewed = peer(&row);
        assert!(reviewed.can_schedule && !reviewed.automatic);
        row["stamp"] = json!("b".repeat(32));
        let request = device_request("allow_auto", &reviewed.code, &reviewed.stamp);
        assert_eq!(request["peer"], "desk");
        assert_eq!(request["stamp"], "a".repeat(32));
        assert_ne!(request["stamp"], row["stamp"]);
    }
}
