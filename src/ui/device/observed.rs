//! A manual snapshot of local socket addresses, never a claim about packet egress.
use super::*;
use std::{collections::BTreeMap, net::IpAddr, process::Command};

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

type Counts = BTreeMap<String, [usize; 2]>;
type Links = Vec<(String, Vec<IpAddr>)>;

pub(super) struct Snapshot {
    app: Identity,
    pids: Vec<u32>,
    result: Result<Counts, &'static str>,
    sampled: std::time::Instant,
    interfaces: Vec<(String, Option<u32>)>,
}

fn summarize(lines: &str, pids: &[u32], links: &Links) -> Counts {
    let mut counts = Counts::new();
    for line in lines.lines() {
        let Some(ip) = local(line, pids) else {
            continue;
        };
        let mut candidates = links.iter().filter(|(_, addrs)| addrs.contains(&ip));
        if let Some((name, _)) = candidates.next()
            && candidates.next().is_none()
        {
            let udp = line.split_ascii_whitespace().next() == Some("udp");
            counts.entry(name.clone()).or_default()[usize::from(udp)] += 1;
        }
    }
    counts
}

fn inspect(
    app: Identity,
    pids: Vec<u32>,
    links: Links,
    interfaces: Vec<(String, Option<u32>)>,
) -> Snapshot {
    let result = match Command::new("/usr/bin/ss")
        .env_clear()
        .arg("-HOnutp")
        .output()
    {
        Ok(output) if output.status.success() => Ok(summarize(
            &String::from_utf8_lossy(&output.stdout),
            &pids,
            &links,
        )),
        Ok(_) => Err("Socket check unavailable"),
        Err(_) => Err("Socket check unavailable · Install iproute2"),
    };
    Snapshot {
        app,
        pids,
        result,
        sampled: std::time::Instant::now(),
        interfaces,
    }
}

fn grouping(id: &Identity) -> &'static str {
    match id {
        Identity::Steam(_) => "Steam game · Processes sharing a game ID, including Proton helpers",
        Identity::Wine(_) => "Wine · Processes mapped to the same Windows executable path",
        Identity::Flatpak(_) => "Flatpak · Processes sharing the application ID",
        Identity::Desktop(_) => "Desktop entry · Includes helpers in the launcher's scope",
        Identity::Executable(_) => "Executable · May include helpers in a recognized desktop scope",
    }
}

impl Device {
    pub(super) fn socket_check(&self, id: &Identity, pids: &[u32], cx: &Context<Self>) -> Div {
        let key = id.clone();
        let processes = pids.to_vec();
        let snapshot = self.observed.as_ref().filter(|s| &s.app == id);
        let primary = self.plans.read(cx).primary(id);
        let index = self.plans.read(cx).primary_index(id);
        let label = if self.scanning {
            "Checking…"
        } else if snapshot.is_some() {
            "Refresh connections"
        } else {
            "Check connections"
        };
        let button =
            control("inspect-source", label, false).on_click(cx.listener(move |s, _, _, cx| {
                if s.scanning {
                    return;
                }
                s.scanning = true;
                s.observed = None;
                cx.notify();
                let links = s
                    .links
                    .iter()
                    .map(|l| (l.info.name.clone(), l.info.addresses.clone()))
                    .collect();
                let interfaces = s
                    .links
                    .iter()
                    .map(|l| (l.info.name.clone(), l.info.index))
                    .collect();
                let pids = processes.clone();
                let target = key.clone();
                cx.spawn(async move |weak, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { inspect(target, pids, links, interfaces) })
                        .await;
                    let _ = weak.update(cx, |s, cx| {
                        s.scanning = false;
                        s.observed = (s.expanded.as_ref() == Some(&result.app)).then_some(result);
                        cx.notify();
                    });
                })
                .detach();
            }));
        let mut panel =
            div()
                .p_3()
                .mb_2()
                .bg(rgb(PANEL))
                .rounded_md()
                .text_xs()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .child(button)
                        .child(
                            control(
                                "source-pids",
                                if self.show_pids {
                                    "Hide PIDs"
                                } else {
                                    "Show PIDs"
                                },
                                self.show_pids,
                            )
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.show_pids = !s.show_pids;
                                cx.notify();
                            })),
                        )
                        .when_some(snapshot, |d, s| {
                            d.child(div().text_color(rgb(MUTED)).child(format!(
                                "Snapshot · {}s ago",
                                s.sampled.elapsed().as_secs()
                            )))
                        }),
                );
        panel = panel.child(div().mt_2().text_color(rgb(MUTED)).child(grouping(id)));
        if self.show_pids {
            let mut chips = div().flex().flex_wrap().mt_2().gap_1();
            for pid in pids {
                chips = chips.child(
                    div()
                        .rounded_md()
                        .bg(rgb(0x253033))
                        .px_2()
                        .py_1()
                        .child(pid.to_string()),
                );
            }
            panel = panel.child(chips);
        }
        if let Some(sample) = snapshot {
            let counts = match &sample.result {
                _ if sample.pids != pids => {
                    return panel.child(
                        div()
                            .mt_2()
                            .child("Processes changed · Refresh to check again"),
                    );
                }
                Err(message) => return panel.child(div().mt_2().child(*message)),
                Ok(rows) if rows.is_empty() => {
                    return panel
                        .child(div().mt_2().child("No matching connected sockets visible"));
                }
                Ok(rows) => rows,
            };
            for (name, [tcp, udp]) in counts {
                let different = primary.is_some_and(|p| p != name);
                let known = index.is_some()
                    && sample
                        .interfaces
                        .iter()
                        .any(|(n, i)| n == name && *i == index);
                panel = panel.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_3()
                        .mt_2()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(name.clone()))
                        .child(format!("{tcp} TCP   ·   {udp} UDP"))
                        .when_some(primary, |d, p| {
                            d.child(
                                div()
                                    .text_color(rgb(if different {
                                        0xfbbf24
                                    } else if known {
                                        ACCENT
                                    } else {
                                        MUTED
                                    }))
                                    .child(if different {
                                        format!("Different from primary · {p}")
                                    } else if !known {
                                        "Primary identity unverified".into()
                                    } else {
                                        "Matches primary".into()
                                    }),
                            )
                        }),
                );
            }
        }
        panel.child(div().mt_2().text_color(rgb(MUTED)).child(
            "Connected socket sources only. VPNs and forwarding can change the outgoing link.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Identity, grouping, local, summarize};
    #[test]
    fn distinguishes_steam_groups_from_wine_images() {
        assert!(grouping(&Identity::Steam(238960)).contains("game ID"));
        assert!(grouping(&Identity::Wine("/games/Client.exe".into())).contains("executable path"));
    }
    #[test]
    fn separates_protocols_and_excludes_ambiguous_sources() {
        let row = "tcp ESTAB 0 0 192.0.2.1:80 203.0.113.1:92 users:((browser,pid=123,fd=4))";
        let udp = row.replace("tcp", "udp");
        let wifi = udp.replace("192.0.2.1", "192.0.2.2");
        let lines = format!("{row}\n{udp}\n{wifi}\n{}", row.replace("123", "321"));
        let mut links = vec![
            ("wired".into(), vec!["192.0.2.1".parse().unwrap()]),
            ("wifi".into(), vec!["192.0.2.2".parse().unwrap()]),
        ];
        let counts = summarize(&lines, &[123], &links);
        assert_eq!(counts["wired"], [1, 1]);
        assert_eq!(counts["wifi"], [0, 1]);
        links.push(("bridge".into(), links[0].1.clone()));
        let counts = summarize(&lines, &[123], &links);
        assert_eq!(counts.len(), 1);
        assert_eq!(counts["wifi"], [0, 1]);
    }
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
