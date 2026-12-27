use super::*;
use gpui_component::input::{Input, InputEvent};

impl Dashboard {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, store: crate::storage::Store) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search applications"));
        cx.subscribe(&search, |s, _, event: &InputEvent, cx| {
            match event {
                InputEvent::Change => s.filters_changed(cx),
                InputEvent::PressEnter { .. } => s.selected = s.matches(cx).first().copied(),
                _ => return,
            }
            cx.notify();
        })
        .detach();
        let prefs = store.prefs.clone();
        let demo = Demo::with_rules(prefs.rules, prefs.policies);
        Self {
            demo,
            device: None,
            plans: cx.new(|_| device::Plans::default()),
            store,
            record: prefs.record,
            retention: prefs.retention,
            confirm_clear: false,
            page: 0,
            compact: prefs.compact,
            hide_rates: prefs.hide_rates,
            editing: None,
            selected: None,
            inspector: None,
            profiles: prefs.profiles,
            rename: cx.new(|cx| InputState::new(window, cx).placeholder("Network name")),
            name_error: None,
            usage: Default::default(),
            search,
            filter: Filter::All,
            network: None,
        }
    }

    fn filters_changed(&mut self, cx: &App) {
        self.editing = None;
        if self
            .selected
            .is_some_and(|a| !self.matches(cx).contains(&a))
        {
            self.selected = None;
        }
    }

    pub(super) fn matches(&self, cx: &App) -> Vec<usize> {
        self.filter
            .results(&self.demo, &self.search.read(cx).value(), self.network)
    }

    pub(super) fn toolbar(&self, count: usize, cx: &mut Context<Self>) -> Div {
        let mut filters = div().flex().flex_wrap().gap_1().text_xs();
        for (i, (filter, label)) in Filter::OPTIONS.into_iter().enumerate() {
            filters = filters.child(
                control(("filter", i), label, self.filter == filter).on_click(cx.listener(
                    move |s, _, _, cx| {
                        s.filter = filter;
                        s.filters_changed(cx);
                        cx.notify()
                    },
                )),
            );
        }
        let mut networks = div().flex().flex_wrap().gap_1().text_xs();
        for (i, label) in ["All networks"].into_iter().chain(self.names()).enumerate() {
            let network = i.checked_sub(1);
            networks = networks.child(
                control(("network", i), label.to_string(), self.network == network).on_click(
                    cx.listener(move |s, _, _, cx| {
                        s.network = network;
                        s.filters_changed(cx);
                        cx.notify()
                    }),
                ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .mb_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().child(Input::new(&self.search)))
                    .child(div().text_color(rgb(MUTED)).text_xs().child(format!(
                        "{} of {}",
                        count,
                        APPS.len()
                    )))
                    .child(control("reset", "Clear", false).on_click(cx.listener(
                        |s, _, window, cx| {
                            s.search
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            s.filter = Filter::All;
                            s.network = None;
                            s.editing = None;
                            cx.notify();
                        },
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .justify_between()
                    .child(filters)
                    .child(networks),
            )
    }

    pub(super) fn details(&self, a: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let route = self.demo.route(a);
        let rule = self.demo.rules[a];
        let rate = self.demo.rate(a);
        let mut panel = div()
            .id(("details", a))
            .w(px(294.))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(0x2b3036))
            .p_5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(APPS[a]),
                    )
                    .child(control("close", "Close", false).on_click(cx.listener(
                        |s, _, _, cx| {
                            s.selected = None;
                            cx.notify()
                        },
                    ))),
            )
            .child(
                div()
                    .mt_2()
                    .text_color(rgb(if route.is_some() { ACCENT } else { 0xf87171 }))
                    .child(route.map_or_else(
                        || "Blocked · No available route".into(),
                        |n| format!("Connected via {}", self.profiles[n].name),
                    )),
            )
            .child(heading("Network assignment"));
        for (i, label) in self.names().chain(["System default"]).enumerate() {
            let choice = (i < NETWORKS.len()).then_some(i);
            let offline = choice.is_some_and(|n| !self.demo.online[n]);
            let title = format!(
                "{}{}{}",
                if choice == rule { "✓  " } else { "" },
                label,
                if offline { "   ·   Offline" } else { "" }
            );
            panel = panel.child(
                control(("assign", i), title, choice == rule)
                    .mb_1()
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.demo.assign(a, choice);
                        s.save();
                        s.editing = None;
                        cx.notify()
                    })),
            );
        }
        if let Some(primary) = rule {
            panel = panel.child(self.policy_choices(a, primary, cx));
        } else {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .mt_2()
                    .child("Automatic · Uses the first available network."),
            );
        }
        if !self.hide_rates {
            panel = panel
                .child(heading("Live traffic  ·  60 seconds"))
                .child(graph(&self.demo.apps[a], rate, 92.))
                .child(values(rate, true));
        }
        let mut total = Traffic::default();
        for sample in self.demo.totals[a] {
            total += sample;
        }
        panel = panel
            .child(heading("Session usage"))
            .child(values(total, false));
        for (n, name) in self.names().enumerate() {
            let sample = self.demo.totals[a][n];
            if sample != Traffic::default() {
                panel = panel
                    .child(
                        div()
                            .mt_3()
                            .mb_1()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(name.to_owned()),
                    )
                    .child(values(sample, false));
            }
        }
        panel
    }
}

fn heading(label: &'static str) -> Div {
    div()
        .mt_5()
        .mb_2()
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}
