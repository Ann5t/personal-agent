//! A listener belongs to this machine. An extra advertised endpoint can
//! be a cloud mapping or DNS name and must never be bound as a local IP.
use super::*;
use crate::pairing::address;
use std::net::{SocketAddr, TcpListener};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Access {
    pub(super) listen: Vec<SocketAddr>,
    pub(super) external: Vec<String>,
}
impl Access {
    pub fn new(listen: Vec<SocketAddr>, external: Vec<String>) -> Result<Self> {
        ensure!(
            !listen.is_empty() && listen.len() + external.len() <= address::LIMIT,
            "请检查入口数量。最多可同时使用 {} 个入口。",
            address::LIMIT
        );
        let primary = listen[0];
        for (i, addr) in listen.iter().enumerate() {
            let ip = addr.ip().to_canonical();
            ensure!(
                !ip.is_unspecified()
                    && !ip.is_multicast()
                    && addr.port() != 0
                    && addr.port() == primary.port()
                    && !listen[..i].contains(addr),
                "请选择不同的本机地址，并使用同一个监听端口。"
            );
            if ip.is_loopback() {
                ensure!(
                    listen.len() == 1 && external.is_empty(),
                    "仅本机使用时不能同时发布其他地址。"
                );
            }
        }
        let result = Self { listen, external };
        let listed = result.invites();
        if !listed.is_empty() {
            let canonical = address::list(&listed.join(",")).map_err(anyhow::Error::msg)?;
            ensure!(
                canonical == listed && listed.iter().all(|s| !address::local_endpoint(s)),
                "请检查公开给其他设备的地址。"
            );
        }
        Ok(result)
    }
    pub fn single(addr: SocketAddr) -> Result<Self> {
        Self::new(vec![addr], vec![])
    }
    pub fn primary(&self) -> SocketAddr {
        self.listen[0]
    }
    pub fn encode(&self) -> Value {
        json!({"listen":self.listen, "external":self.external})
    }
    pub fn parse(v: &Value) -> Result<Self> {
        let listen = v["listen"]
            .as_array()
            .context("请检查监听地址。")?
            .iter()
            .map(|s| Ok(s.as_str().context("缺少本机地址。")?.parse()?))
            .collect::<Result<_>>()?;
        let external = v["external"]
            .as_array()
            .context("请检查对外地址。")?
            .iter()
            .map(|s| s.as_str().map(str::to_owned).context("无效的对外地址。"))
            .collect::<Result<_>>()?;
        Self::new(listen, external)
    }
    pub fn invites(&self) -> Vec<String> {
        self.external
            .iter()
            .cloned()
            .chain(
                self.listen
                    .iter()
                    .filter(|a| !a.ip().is_loopback())
                    .map(ToString::to_string),
            )
            .collect()
    }
    pub fn addresses(&self) -> String {
        let list = self.invites();
        if list.is_empty() {
            self.primary().to_string()
        } else {
            list.join(",")
        }
    }
    fn sockets(&self) -> Vec<SocketAddr> {
        let mut all = self.listen.clone();
        if !self.primary().ip().is_loopback() {
            all.push(SocketAddr::from(([127, 0, 0, 1], self.primary().port())));
        }
        all
    }
    // Acquire every socket before publishing the owner. A missing interface
    // on reboot must not take a reachable interface or the local UI down.
    pub fn bind(&self) -> Result<Bound> {
        let mut sockets = Vec::new();
        let mut missing = Vec::new();
        for addr in self.sockets() {
            match TcpListener::bind(addr) {
                Ok(s) => sockets.push(s),
                Err(e)
                    if e.kind() == io::ErrorKind::AddrNotAvailable && !addr.ip().is_loopback() =>
                {
                    missing.push(addr)
                }
                Err(e) => {
                    return Err(e).with_context(|| {
                        format!("无法监听 {addr}。请检查端口或选择其他本机地址。")
                    });
                }
            }
        }
        let mut addresses = Vec::new();
        if !missing.contains(&self.primary()) {
            addresses.clone_from(&self.external);
        }
        addresses.extend(
            self.listen
                .iter()
                .filter(|a| !a.ip().is_loopback() && !missing.contains(a))
                .map(ToString::to_string),
        );
        Ok(Bound {
            sockets,
            addresses,
            missing,
        })
    }
}
pub(crate) struct Bound {
    pub sockets: Vec<TcpListener>,
    pub addresses: Vec<String>,
    pub missing: Vec<SocketAddr>,
}

// The transport already canonicalizes the data path. On Windows this
// adds the verbatim path prefix even to an ordinary absolute drive path.
fn check_directory(dir: &Path, expected: &Path) -> Result<()> {
    ensure!(
        !expected.is_symlink() && expected.canonicalize()? == dir,
        "主服务目录与入口设置不匹配。"
    );
    Ok(())
}

pub(crate) fn configured(dir: &Path) -> Result<Bound> {
    let home = Home::open()?;
    check_directory(dir, &home.data())?;
    home.read()?.context("请先配置主服务。")?.access.bind()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transport_and_installer_must_point_to_the_same_directory() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("主服务 data");
        let other = tmp.path().join("other");
        fs::create_dir(&source)?;
        fs::create_dir(&other)?;
        let actual = source.canonicalize()?;
        check_directory(&actual, &source)?;
        check_directory(&actual, &other.join("..").join("主服务 data"))?;
        assert!(check_directory(&actual, &other).is_err());
        #[cfg(unix)]
        {
            let link = tmp.path().join("link");
            std::os::unix::fs::symlink(&source, &link)?;
            assert!(check_directory(&actual, &link).is_err());
        }
        Ok(())
    }

    #[test]
    fn forwarding_changes_dial_only_and_preserves_local_desktop() -> Result<()> {
        let first = "172.16.20.8:38126".parse()?;
        let second = "[fd01::12]:38126".parse()?;
        let local = "127.0.0.1:38126".parse()?;
        let access = Access::new(vec![first, second], vec!["host.example:42855".into()])?;
        assert_eq!(access.sockets(), [first, second, local]);
        assert_eq!(
            access.addresses(),
            "host.example:42855,172.16.20.8:38126,[fd01::12]:38126"
        );
        assert_eq!(Access::parse(&access.encode())?, access);
        assert!(Access::single(local)?.invites().is_empty());
        assert!(Access::single("0.0.0.0:8888".parse()?).is_err());
        assert!(Access::new(vec![first, first], vec![]).is_err());
        assert!(Access::new(vec![first], vec![first.to_string()]).is_err());
        assert!(Access::new(vec![first], vec!["localhost:9".into()]).is_err());
        assert!(Access::new(vec![local], vec!["host.example:8".into()]).is_err());
        assert!(Access::new(vec![first], vec!["host:42,other:343".into()]).is_err());
        Ok(())
    }
}
