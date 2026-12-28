//! A manual snapshot of local socket addresses, never a claim about packet egress.
use super::*;
use std::{collections::BTreeSet, net::IpAddr, process::Command};

fn local(line: &str, pids: &[u32]) -> Option<IpAddr> {
    let mut fields = line.split_ascii_whitespace();
    if !matches!(fields.next()?, "tcp" | "udp") || fields.next()? != "ESTAB" {
        return None;
    }
    let address = fields.nth(2)?.rsplit_once(':')?.0;
    let (_, owner) = line.rsplit_once("users:")?;
    if owner.matches(",pid=").count() != 1 {
        return None;
    }
    let pid = owner
        .rsplit_once(",pid=")?
        .1
        .split_once(',')?
        .0
        .parse()
        .ok()?;
    if !pids.contains(&pid) {
        return None;
    }
    let addr = address
        .trim_matches(['[', ']'])
        .split('%')
        .next()?
        .parse::<IpAddr>()
        .ok()?
        .to_canonical();
    (!addr.is_loopback() && !addr.is_unspecified()).then_some(addr)
}

fn inspect(pids: &[u32], links: Vec<(String, Vec<IpAddr>)>) -> String {
    let Ok(output) = Command::new("/usr/bin/ss")
        .env_clear()
        .arg("-HOnutp")
        .output()
    else {
        return "Socket check unavailable · Install iproute2".into();
    };
    if !output.status.success() {
        return "Socket check unavailable".into();
    }
    let names: BTreeSet<_> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| local(line, pids))
        .filter_map(|ip| {
            let mut candidates = links.iter().filter(|(_, addrs)| addrs.contains(&ip));
            let name = &candidates.next()?.0;
            candidates.next().is_none().then_some(name.as_str())
        })
        .collect();
    if names.is_empty() {
        return "No matching connected sockets visible".into();
    }
    format!(
        "Socket sources · {}",
        names.into_iter().collect::<Vec<_>>().join(", ")
    )
}

impl Device {
    pub(super) fn socket_check(&self, id: &Identity, pids: &[u32], cx: &Context<Self>) -> Div {
        let key = id.clone();
        let processes = pids.to_vec();
        let label = self
            .observed
            .as_ref()
            .filter(|(k, _)| k == id)
            .map(|(_, text)| text.clone());
        div().p_3().mb_2().bg(rgb(PANEL)).rounded_md().text_xs()
            .child(div().flex().items_center().gap_3()
                .child(control("inspect-source","Check connections",false).on_click(cx.listener(move |s,_,_,cx|{
                    if s.scanning {return;}
                    s.scanning=true;
                    s.observed=Some((key.clone(),"Checking…".into()));
                    cx.notify();
                    let links=s.links.iter().map(|l|(l.info.name.clone(),l.info.addresses.clone())).collect();
                    let pids=processes.clone();
                    let target=key.clone();
                    cx.spawn(async move |weak,cx|{
                        let result=cx.background_executor().spawn(async move {inspect(&pids,links)}).await;
                        let _=weak.update(cx,|s,cx|{
                            s.scanning=false;
                            s.observed=(s.expanded.as_ref()==Some(&target)).then_some((target,result));
                            cx.notify();
                        });
                    }).detach();
                })))
                .when_some(label, |d,text|d.child(div().text_color(rgb(ACCENT)).child(text))))
            .child(div().mt_2().text_color(rgb(MUTED)).child("Snapshot of connected TCP and UDP sources. VPNs and forwarding can change the outgoing link."))
    }
}

#[cfg(test)]
mod tests {
    use super::local;
    #[test]
    fn only_selected_unambiguous_sources() {
        let row = "tcp ESTAB 0 0 192.0.2.1:80 203.0.113.1:92 users:((browser,pid=123,fd=4))";
        assert_eq!(local(row, &[123]).unwrap().to_string(), "192.0.2.1");
        assert_eq!(local(row, &[12]), None);
        assert_eq!(local(&format!("{row},(copy,pid=12,fd=4)"), &[123]), None);
        assert_eq!(local(&row.replace("192.0.2.1", "127.0.0.1"), &[123]), None);
        assert_eq!(
            local(
                &row.replace("tcp", "udp")
                    .replace("192.0.2.1", "[2001:db8::5]"),
                &[123]
            )
            .unwrap()
            .to_string(),
            "2001:db8::5"
        );
    }
}
