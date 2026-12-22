//! Management for the owner's authenticated direct clients. The loopback CLI
//! keeps its own protocol. Neither path uses an enrollment secret as an identifier.
use super::*;
use rusqlite::Connection;

pub fn schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE enrolled(
      id TEXT PRIMARY KEY, label TEXT NOT NULL DEFAULT '', platform TEXT NOT NULL DEFAULT '')",
    )?;
    Ok(())
}

impl Session {
    pub(super) fn peer_list(&self, client: usize) -> Result<Value> {
        let current = &self.views[&client].device;
        let mut q = self.db.db.prepare(
            "SELECT d.id,e.label,e.platform,d.kind,d.revoked,
            strftime('%m-%d %H:%M',d.last_attach,'unixepoch','localtime'),
            EXISTS(SELECT 1 FROM automatic_workers w WHERE w.device=d.id),b.stamp
            FROM devices d JOIN enrolled e ON e.id=d.id
            LEFT JOIN executor_bindings b ON b.device=d.id
            ORDER BY (d.id=?1) DESC,d.revoked,d.last_attach DESC,d.id",
        )?;
        let items=q.query_map([current],|row|{
            let id:String=row.get(0)?;
            let executor=row.get_ref(3)?.as_str()?=="executor";
            let online=if executor {self.runs.workers.state(&id).0}
                else {self.views.values().any(|v|v.device==id && v.out.is_some())};
            let kind:String=row.get(2)?;
            let label:String=row.get(1)?;
            let short=id.chars().take(5).collect::<String>();
            // Older clients show an action for either boolean. Keep revocation
            // available, but only clients that read the stamp can offer a grant.
            let automatic:bool=row.get(6)?;
            Ok(json!({"id":id,"self":id==*current,"executor":executor,
                "automatic":(!executor || automatic).then_some(automatic),"stamp":row.get::<_,Option<String>>(7)?,
                "online":online,"disabled":row.get::<_,bool>(4)?,
                "name":if label.is_empty(){format!("{kind} · {short}")}else{label},
                "platform":kind,"last":row.get::<_,String>(5)?}))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"event":"peers","items":items,"version":env!("CARGO_PKG_VERSION")}))
    }

    pub(super) fn refresh_peers(&mut self) -> Result<()> {
        let ids = self
            .views
            .iter()
            .filter(|(_, v)| v.watch && v.paired)
            .map(|(i, _)| *i)
            .collect::<Vec<_>>();
        for id in ids {
            self.emit(id, self.peer_list(id)?);
        }
        Ok(())
    }

    pub(super) fn enroll(&mut self, platform: &str) -> Result<()> {
        let name = match platform {
            "windows" => "Windows",
            "android" => "Android",
            "harmonyos" => "HarmonyOS",
            "linux" => "Linux",
            _ => "电脑",
        };
        let id = &self.db.device;
        ensure!(
            id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid profile"
        );
        self.db.db.execute(
            "INSERT INTO enrolled(id,platform) VALUES(?,?)
              ON CONFLICT(id) DO UPDATE SET platform=excluded.platform",
            params![id, name],
        )?;
        self.views.get_mut(&self.current).unwrap().paired = true;
        self.refresh_peers()
    }
    pub(super) fn peer_change(&mut self, v: &Value) -> Result<()> {
        let client = self.current;
        let what = v["action"].as_str().context("peer action")?;
        ensure!(self.views[&client].paired, "requires pairing");
        if matches!(what, "watch" | "close") {
            let show = what == "watch";
            self.views.get_mut(&client).unwrap().watch = show;
            if show {
                self.notify(self.peer_list(client)?)?;
            }
            return Ok(());
        }
        ensure!(self.views[&client].watch, "open device settings first");
        let text = v["value"].as_str().unwrap_or("").trim();
        if matches!(what, "invite" | "invite_executor") {
            let dir = self
                .db
                .db
                .path()
                .and_then(|path| Path::new(path).parent())
                .context("no storage")?;
            let address = crate::pairing::address::endpoint(text).map_err(anyhow::Error::msg)?;
            let choices = direct::invitation_addresses(&address, &self.endpoints);
            let ticket = direct::issue_role(dir, &choices.join(","), what == "invite_executor")?;
            let code = direct::offer(&ticket)?;
            return self.notify(json!({"event":"ticket","value":ticket,"short":code,"executor":what=="invite_executor"}));
        }
        let target = v["peer"].as_str().context("device")?;
        let revoked: bool = self.db.db.query_row(
            "SELECT revoked FROM devices JOIN enrolled USING(id) WHERE id=?",
            [target],
            |r| r.get(0),
        )?;
        match what {
            "name" => {
                ensure!(
                    !text.is_empty() && !text.chars().any(char::is_control),
                    "invalid name"
                );
                self.db
                    .db
                    .execute("UPDATE enrolled SET label=? WHERE id=?", [text, target])?;
            }
            "allow_auto" | "stop_auto" => {
                if what == "stop_auto" {
                    execution::remote::routing::stop_automatic(&self.db.db, target)?;
                } else if !execution::remote::routing::allow_automatic(
                    &self.db.db,
                    target,
                    v["stamp"].as_str().unwrap_or_default(),
                )? {
                    self.notify(self.peer_list(client)?)?;
                    return self.notify(json!({"event":"peer_error","reason":"executor_changed"}));
                }
                self.runs.workers.refresh();
            }
            "disable" | "enable" => {
                let disable = what == "disable";
                ensure!(
                    self.db.device != target && revoked != disable,
                    "stale request or self"
                );
                self.toggle_peer(target, disable)?;
            }
            _ => anyhow::bail!("unknown operation"),
        }
        self.updated.push(0);
        self.refresh_peers()
    }

    pub(super) fn toggle_peer(&mut self, target: &str, blocked: bool) -> Result<()> {
        ensure!(
            self.db.db.execute(
                "UPDATE devices SET revoked=?1 WHERE id=?2",
                params![blocked, target]
            )? == 1,
            "unknown device"
        );
        if blocked {
            self.runs.workers.remove(target);
            self.views.retain(|_, view| {
                if view.device != target {
                    return true;
                }
                view.search.cancel();
                view.deliver(json!({"event":"revoked"}).to_string());
                false
            });
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_owner_can_manage_other_enrolled_profiles() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (tx, rx) = mpsc::channel();
        let mut s = Session::new(Store::open(tmp.path())?, rx);
        let a = "1".repeat(32);
        let b = "2".repeat(32);
        let mut records = vec![];
        for (client, id) in [(1, &a), (2, &b), (3, &b)] {
            let (out, lines) = mpsc::sync_channel(80);
            records.push(lines);
            tx.send(Event::Join(client, out))?;
            tx.send(Event::Ui(
                client,
                json!({"op":"attach","device":id,"paired":client!=3,"platform":"android"}),
            ))?;
        }
        for (id, op, peer) in [
            (3, "watch", &a),
            (3, "disable", &a),
            (1, "watch", &a),
            (1, "disable", &a),
            (1, "name", &b),
            (1, "disable", &b),
            (1, "enable", &b),
        ] {
            tx.send(Event::Ui(
                id,
                json!({"op":"peers","action":op,"peer":peer,"value":"我的平板"}),
            ))?;
        }
        drop(tx);
        s.serve(tmp.path())?;
        let log: Vec<Vec<Value>> = records
            .into_iter()
            .map(|rx| {
                rx.try_iter()
                    .map(|v| serde_json::from_str(&v).unwrap())
                    .collect()
            })
            .collect();
        assert!(!log[2].iter().any(|v| v["event"] == "peers"));
        assert_eq!(log[1].last().unwrap()["event"], "revoked");
        let lists: Vec<_> = log[0].iter().filter(|v| v["event"] == "peers").collect();
        assert_eq!(lists.len(), 4);
        assert!(
            lists
                .iter()
                .all(|v| v["items"][0]["self"] == true && v["items"][0]["disabled"] == false)
        );
        assert_eq!(lists[2]["items"][1]["name"], "我的平板");
        assert!(
            lists[2]["items"][1]["disabled"] == true && lists[3]["items"][1]["disabled"] == false
        );
        Ok(())
    }
}
