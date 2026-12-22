//! One service may bind several interfaces. The invitation also carries
//! public aliases that route to them without being present on this machine.
use super::*;
use crate::pairing::address;
use std::net::{IpAddr, SocketAddr};

pub(super) fn public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !address::private(ip.into())
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !matches!(a, 0 | 127 | 224..=255)
                && !matches!((a, b, c), (192, 0, 0) | (192, 88, 99) | (198, 18 | 19, _))
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..0x4000).contains(&a)
                && !(a == 0x2001 && (b <= 0x1ff || b == 0xdb8))
                && a != 0x2002
                && !(a == 0x3fff && b <= 0xfff)
        }
    }
}

#[derive(Clone)]
struct Nic {
    ip: IpAddr,
    name: String,
    virtual_link: bool,
}
impl Nic {
    fn label(&self) -> String {
        let kind = if public(self.ip) {
            "公网地址"
        } else if self.virtual_link {
            "虚拟网络"
        } else {
            "内网地址"
        };
        format!("{kind}  {}（{}）", self.ip, self.name)
    }
}

fn interfaces() -> Vec<Nic> {
    let mut nics = Vec::new();
    for i in if_addrs::get_if_addrs().unwrap_or_default() {
        let ip = i.ip().to_canonical();
        if !address::private(ip) && !public(ip) {
            continue;
        }
        let name: String = i
            .name
            .chars()
            .filter(|c| !c.is_control())
            .take(32)
            .collect();
        let lower = name.to_lowercase();
        let virtual_link = i.is_p2p
            || [
                "vethernet",
                "vbox",
                "vmware",
                "docker",
                "br-",
                "virbr",
                "tun",
                "tap",
                "tailscale",
                "wsl",
                "veth",
                "utun",
            ]
            .iter()
            .any(|tag| lower.starts_with(tag));
        nics.push(Nic {
            ip,
            name,
            virtual_link,
        });
    }
    nics.sort_by_key(|n| (n.virtual_link, n.ip.is_ipv6(), n.ip));
    let mut seen = std::collections::HashSet::new();
    nics.retain(|n| seen.insert(n.ip));
    nics
}
struct Found {
    nics: Vec<Nic>,
    provider: Option<cloud::Provider>,
    mapping: Option<(IpAddr, IpAddr)>,
}

impl Found {
    fn detect(ui: &mut Ui) -> Result<Self> {
        ui.note("正在查看本机的网络地址…")?;
        let nics = interfaces();
        let provider = cloud::detect();
        let mut mapping = None;
        if let Some(cloud) = provider
            && nics
                .iter()
                .any(|n| address::private(n.ip) && n.ip.is_ipv4())
        {
            ui.note(&format!(
                "检测到 {}，正在向本机元数据服务查询对应的公网 IP…",
                cloud.name()
            ))?;
            if let Some(m) = cloud.mapping() {
                let inside = IpAddr::V4(m.inside);
                let outside = IpAddr::V4(m.outside);
                if nics.iter().any(|n| n.ip == inside) && !nics.iter().any(|n| n.ip == outside) {
                    mapping = Some((inside, outside));
                }
            }
        }
        Ok(Self {
            nics,
            provider,
            mapping,
        })
    }
    fn all(&self) -> String {
        let mut lines = Vec::new();
        if let Some(provider) = self.provider {
            lines.push(format!("检测到 {}", provider.name()));
        }
        if let Some((inside, outside)) = self.mapping {
            lines.push(format!("公网 IP  {outside}  →  本机 {inside}"));
        }
        lines.extend(self.nics.iter().map(Nic::label));
        if self.nics.is_empty() {
            lines.push("没有找到能用于其他设备的本机地址。".into());
        }
        if !self.nics.is_empty()
            && self.mapping.is_none()
            && !self.nics.iter().any(|n| public(n.ip))
        {
            lines.push("未查到公网地址。若已有端口映射，可手填公网 IP 或域名。".into());
        }
        lines.join("\n")
    }
    fn suggestions(&self, port: u16) -> Result<Vec<(String, Access)>> {
        let bind = |ip| SocketAddr::new(ip, port);
        let inner = self.mapping.map(|v| v.0).or_else(|| {
            self.nics
                .iter()
                .find(|n| address::private(n.ip))
                .map(|n| n.ip)
        });
        let outer = self.nics.iter().find(|n| public(n.ip)).map(|n| n.ip);
        let mut choices = Vec::new();
        if let Some((inside, outside)) = self.mapping {
            choices.push((
                "使用内网和公网地址".into(),
                Access::new(vec![bind(inside)], vec![bind(outside).to_string()])?,
            ));
        } else if let Some(ip) = outer {
            if let Some(net) =
                inner.filter(|v| self.nics.iter().any(|n| n.ip == *v && !n.virtual_link))
            {
                choices.push((
                    "使用内网和公网地址".into(),
                    Access::new(vec![bind(net), bind(ip)], vec![])?,
                ));
            }
            choices.push((format!("使用公网地址  {ip}"), Access::single(bind(ip))?));
        }
        if let Some(ip) = inner {
            let local = (format!("使用内网地址  {ip}"), Access::single(bind(ip))?);
            // A globally addressed IPv6 interface is common on home Wi-Fi.
            // Keep the everyday LAN path first unless we detected a cloud VM.
            if self.provider.is_none() && self.nics.iter().any(|n| n.ip == ip && !n.virtual_link) {
                choices.insert(0, local);
            } else {
                choices.push(local);
            }
        }
        choices.push((
            "仅在这台电脑使用".to_owned(),
            Access::single(bind("127.0.0.1".parse()?))?,
        ));
        Ok(choices)
    }
}

fn manual_alias(raw: &str, port: u16) -> Result<String> {
    let raw = raw
        .trim()
        .chars()
        .map(address::normalize)
        .collect::<String>();
    let input = if let Ok(ip) = raw.parse::<IpAddr>() {
        SocketAddr::new(ip, port).to_string()
    } else if !raw.contains(':') {
        format!("{raw}:{port}")
    } else {
        raw
    };
    let addr = address::endpoint(&input).map_err(anyhow::Error::msg)?;
    ensure!(
        !address::local_endpoint(&addr),
        "其他设备不能通过这个地址连接。"
    );
    Ok(addr)
}
fn summary(access: &Access) -> String {
    let bound = access
        .listen
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("、");
    let external = access.external.join("、");
    let mut lines = vec![format!("本机监听  {bound}")];
    if !external.is_empty() {
        lines.push(format!("另附连接地址  {external}"));
        lines.push("请确认这些地址和端口已转到上面的主服务。".into());
    }
    lines.join("\n")
}
fn prompt_port(ui: &mut Ui, hint: &str) -> Result<Option<u16>> {
    loop {
        let raw = ui.input("更改本机端口", hint)?;
        if raw.is_empty() || raw == "0" {
            return Ok(None);
        }
        if let Some(p) = raw.parse::<u16>().ok().filter(|&p| p > 0) {
            return Ok(Some(p));
        }
        if ui.choose("请检查端口", "端口范围为 1 到 65535。", &["重新填写"])? == 0 {
            return Ok(None);
        }
    }
}

fn choose_custom(
    ui: &mut Ui,
    found: &Found,
    current: Option<&Access>,
    mut port: u16,
) -> Result<Option<Access>> {
    if found.nics.is_empty() {
        return prompt_port(ui, &format!("仅本机可连接。当前端口为 {port}。"))?
            .map(|p| Access::single(SocketAddr::from(([127, 0, 0, 1], p))))
            .transpose();
    }
    let mut local = Vec::new();
    let mut extra = Vec::new();
    if let Some(current) = current {
        local.extend(
            current
                .listen
                .iter()
                .map(|a| a.ip())
                .filter(|ip| !ip.is_loopback() && found.nics.iter().any(|n| n.ip == *ip)),
        );
        extra = current.external.clone();
    }
    if local.is_empty()
        && let Some(ip) = found.mapping.map(|p| p.0).or_else(|| {
            found
                .nics
                .iter()
                .find(|n| !n.virtual_link && address::private(n.ip))
                .map(|n| n.ip)
        })
    {
        local.push(ip);
    }
    loop {
        let mut items: Vec<_> = found
            .nics
            .iter()
            .map(|n| {
                let mark = if local.contains(&n.ip) { "✓" } else { "○" };
                format!("{mark}  {}", n.label())
            })
            .collect();
        for a in &extra {
            items.push(format!("移除  {a}"));
        }
        let end = items.len();
        items.extend([
            "添加公网 IP 或域名".into(),
            format!("更改本机端口  {port}"),
            "检查并使用这些地址".into(),
            format!("仅本机使用端口  {port}"),
        ]);
        let options = items.iter().map(String::as_str).collect::<Vec<_>>();
        let n = ui.choose(
            "自选连接地址",
            "点选网卡可选中或取消。可选多项。公网映射只加入邀请，不当作本机网卡。",
            &options,
        )?;
        if n == 0 {
            return Ok(None);
        }
        if n <= found.nics.len() {
            let ip = found.nics[n - 1].ip;
            if local.contains(&ip) {
                local.retain(|v| *v != ip);
            } else {
                local.push(ip);
            }
        } else if n <= end {
            extra.remove(n - 1 - found.nics.len());
        } else if n == end + 1 {
            let raw = ui.input(
                "添加连接地址",
                &format!(
                    "填写公网 IP 或域名。默认端口为 {port}。指定其他端口时可填写 host.example:443。"
                ),
            )?;
            if raw.is_empty() || raw == "0" {
                continue;
            }
            match manual_alias(&raw, port) {
                Ok(addr)
                    if !extra.contains(&addr)
                        && !local
                            .iter()
                            .any(|ip| SocketAddr::new(*ip, port).to_string() == addr) =>
                {
                    extra.push(addr);
                }
                Ok(_) => {
                    ui.choose("已在列表中", "这个地址只需要添加一次。", &["返回选择"])?;
                }
                Err(_) => {
                    ui.choose(
                        "请检查地址",
                        "可以填写域名、IP 或地址和端口。不要包含网址前缀或路径。",
                        &["返回选择"],
                    )?;
                }
            }
        } else if n == end + 2 {
            if let Some(p) = prompt_port(ui, "所选网卡共用这个端口。手填的外部端口保持不变。")?
            {
                port = p;
            }
        } else if n == end + 4 {
            return Ok(Some(Access::single(SocketAddr::from((
                [127, 0, 0, 1],
                port,
            )))?));
        } else {
            if local.is_empty() {
                ui.choose(
                    "请先选择一个本机地址",
                    "如果使用公网映射，请选择映射指向的本机网卡。",
                    &["返回选择"],
                )?;
                continue;
            }
            match Access::new(
                local.iter().map(|ip| SocketAddr::new(*ip, port)).collect(),
                extra.clone(),
            ) {
                Ok(access) => return Ok(Some(access)),
                Err(e) => {
                    ui.choose("请检查所选地址", &e.to_string(), &["返回选择"])?;
                }
            }
        }
    }
}
pub(super) fn choose(ui: &mut Ui, current: Option<&Access>, port: u16) -> Result<Option<Access>> {
    let found = Found::detect(ui)?;
    let mut choices = found.suggestions(port)?;
    if let Some(previous) = current
        && !previous.primary().ip().is_loopback()
        && previous
            .listen
            .iter()
            .all(|a| found.nics.iter().any(|n| n.ip == a.ip()))
    {
        choices.retain(|(_, a)| a != previous);
        choices.insert(0, ("沿用当前地址并连接设备".into(), previous.clone()));
    }
    let mut names = choices
        .iter()
        .map(|(label, _)| label.as_str())
        .collect::<Vec<_>>();
    names.push(if found.nics.is_empty() {
        "更改本机端口"
    } else {
        "自选多个地址、填写域名或更改端口"
    });
    let mut message = found.all();
    if let Some(previous) = current {
        message += &format!("\n\n当前设置\n{}", summary(previous));
    }
    message += "\n\n本机可以一直使用。多个地址连接到同一个工作区，新设备只需配对一次。";
    loop {
        let n = ui.choose("其他设备从哪里连接？", &message, &names)?;
        if n == 0 {
            return Ok(None);
        }
        let selected = if let Some((_, a)) = choices.get(n - 1) {
            a.clone()
        } else {
            let Some(custom) = choose_custom(ui, &found, current, port)? else {
                continue;
            };
            custom
        };
        if current == Some(&selected) {
            return Ok(Some(selected));
        }
        if !selected.primary().ip().is_loopback() {
            let external =
                !selected.external.is_empty() || selected.listen.iter().any(|a| public(a.ip()));
            let mut body = summary(&selected);
            body += "\n\n新设备需要配对。不会修改防火墙、路由器或云安全组。";
            let title = if external {
                body += "\n允许公网访问后，外部设备可以尝试连接。请限制来源，并用另一网络实测。";
                "确认使用公网地址？"
            } else {
                body += "\n如果公网入口已映射到这张网卡，外网也可能连到它。请在防火墙或云安全组限制来源。";
                "允许其他设备连接？"
            };
            if ui.choose(title, &body, &["确认使用"])? != 1 {
                continue;
            }
        }
        // Check a stopped host now. A running one holds its own port until
        // the owner agrees to restart, then apply() can roll it back.
        if current.is_none()
            && let Err(problem) = selected.bind()
        {
            ui.choose("无法使用这个地址", &problem.to_string(), &["重新选择"])?;
            continue;
        }
        return Ok(Some(selected));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn does_not_offer_reserved_or_virtual_ips_as_public() {
        for raw in [
            "0.0.0.0",
            "127.0.0.1",
            "169.254.169.254",
            "100.100.100.200",
            "::ffff:10.0.0.1",
            "192.0.2.4",
            "198.18.1.1",
            "192.168.0.1",
            "172.16.20.8",
            "224.0.0.1",
            "fc00::6",
            "2001:db8::3",
            "fe80::1",
            "::1",
            "255.255.255.255",
        ] {
            assert!(!public(raw.parse().unwrap()), "{raw}");
        }
        for raw in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public(raw.parse().unwrap()));
        }
    }
    #[test]
    fn cloud_mapping_and_a_direct_address_both_keep_the_private_path() -> Result<()> {
        let inner = "172.16.20.8".parse()?;
        let outside = "8.8.8.8".parse()?;
        let mut cloud = Found {
            nics: vec![Nic {
                ip: inner,
                name: "eth0".into(),
                virtual_link: false,
            }],
            provider: Some(cloud::Provider::Ecs),
            mapping: Some((inner, outside)),
        };
        let offers = cloud.suggestions(38126)?;
        assert_eq!(offers[0].1.addresses(), "8.8.8.8:38126,172.16.20.8:38126");
        assert_eq!(offers[0].1.listen.len(), 1);
        assert_eq!(offers[1].1.addresses(), "172.16.20.8:38126");
        assert!(offers[2].1.invites().is_empty());
        cloud.mapping = None;
        cloud.nics.push(Nic {
            ip: outside,
            name: "eth1".into(),
            virtual_link: false,
        });
        let offers = cloud.suggestions(38126)?;
        assert_eq!(offers[0].1.listen.len(), 2);
        assert!(offers[0].1.external.is_empty());
        cloud.provider = None;
        let home = cloud.suggestions(38126)?;
        assert_eq!(home[0].1.addresses(), "172.16.20.8:38126");
        assert_eq!(home[1].1.listen.len(), 2);
        cloud.nics.clear();
        assert!(cloud.suggestions(38126)?[0].1.invites().is_empty());
        assert!(!cloud.all().contains("手填"));
        assert_eq!(
            manual_alias("my-server.example", 38126)?,
            "my-server.example:38126"
        );
        assert_eq!(
            manual_alias("[2001:db8::2]:8443", 38126)?,
            "[2001:db8::2]:8443"
        );
        assert!(manual_alias("http://test.example", 38126).is_err());
        assert!(manual_alias("0.0.0.0", 38126).is_err());
        Ok(())
    }
}
