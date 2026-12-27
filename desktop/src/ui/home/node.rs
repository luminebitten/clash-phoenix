//! Current-node card model: rule entry groups and the selector chain below one of them.

use phoenix_mihomo::proxy_view::{ProxyGroupView, ProxyViewV1};

use crate::ui::proxies::model::{self as pm, MemberEntry};

pub(super) struct Entry {
    pub group: String,
    pub rule_count: usize,
    pub is_default: bool,
}

pub(super) struct Level {
    pub group: String,
    pub current: Option<MemberEntry>,
    pub member_count: usize,
    pub selectable: bool,
}

fn visible_entry(group: &ProxyGroupView) -> bool {
    !group.hidden.unwrap_or(false) && (pm::is_selectable_group_type(&group.proxy_type) || group.proxy_type == "Smart")
}

/// Groups that rules route to, or every visible entry when no rule names one.
pub(super) fn entries(view: &ProxyViewV1, rules: &crate::ui::rules::RuleBook) -> Vec<Entry> {
    let counts = &rules.counts;
    let match_target = rules.default.as_deref();
    // The view keeps GLOBAL out of `groups`, yet rules may name it.
    let routed: Vec<Entry> = view
        .groups
        .iter()
        .chain(view.global.iter())
        .filter(|g| visible_entry(g))
        .filter_map(|g| {
            counts.get(g.name.as_str()).map(|&rule_count| Entry {
                group: g.name.to_string(),
                rule_count,
                is_default: Some(g.name.as_str()) == match_target,
            })
        })
        .collect();
    if !routed.is_empty() {
        return routed;
    }
    view.groups
        .iter()
        .filter(|g| visible_entry(g))
        .map(|g| Entry {
            group: g.name.to_string(),
            rule_count: 0,
            is_default: false,
        })
        .collect()
}

/// The saved choice when it is still an entry, else the MATCH target, else the busiest group.
pub(super) fn default_entry<'a>(entries: &'a [Entry], saved: Option<&str>) -> Option<&'a Entry> {
    saved
        .and_then(|name| entries.iter().find(|e| e.group == name))
        .or_else(|| entries.iter().find(|e| e.is_default))
        .or_else(|| {
            entries
                .iter()
                .reduce(|most, e| if most.rule_count >= e.rule_count { most } else { e })
        })
}

/// Follow each group's current member while it is another selectable group.
pub(super) fn chain(view: &ProxyViewV1, entry: &str) -> Vec<Level> {
    let mut levels: Vec<Level> = Vec::new();
    let mut next = pm::find_group(view, entry);
    while let Some(group) = next {
        if levels.iter().any(|level| level.group == group.name.as_str()) {
            break;
        }
        // A rule can target Smart directly. The group itself is the endpoint in that case.
        let current = if group.proxy_type == "Smart" {
            Some(pm::group_entry(group))
        } else {
            pm::current_member(view, group)
        };
        next = current
            .as_ref()
            .filter(|m| m.is_group() && pm::is_selectable_group_type(&m.proxy_type))
            .and_then(|m| pm::find_group(view, &m.name));
        levels.push(Level {
            group: group.name.to_string(),
            current,
            member_count: group.members.len(),
            selectable: pm::is_selectable_group_type(&group.proxy_type),
        });
    }
    levels
}

pub(super) fn direct(view: &ProxyViewV1) -> Vec<Level> {
    let Some(node) = view.direct.as_ref().and_then(|id| view.records.get(id.as_str())) else {
        return Vec::new();
    };
    let entry = pm::node_entry(0, node.name.to_string(), node);
    vec![Level {
        group: "DIRECT".into(),
        current: Some(entry),
        member_count: 0,
        selectable: false,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(group: &str, rule_count: usize, is_default: bool) -> Entry {
        Entry {
            group: group.into(),
            rule_count,
            is_default,
        }
    }

    #[test]
    fn smart_is_a_route_and_a_selector_target_but_has_no_picker() -> anyhow::Result<()> {
        let view = phoenix_mihomo::proxy_view::ProxyViewInput {
            runtime_group_order: vec!["Pick".into(), "Auto".into()],
            group_scopes: Default::default(),
            proxies: serde_json::from_str(
                r#"{"proxies":{
                    "Pick":{"type":"Selector","all":["Auto"],"now":"Auto"},
                    "Auto":{"type":"Smart","all":["A"]},
                    "A":{"type":"Trojan"}
                }}"#,
            )?,
            providers: None,
        }
        .into_view();
        let mut rules = crate::ui::rules::RuleBook::default();
        rules.counts.insert("Auto".into(), 1);
        let routed = entries(&view, &rules);
        assert_eq!(routed.len(), 1);
        assert_eq!(routed[0].group, "Auto");
        for (entry, selectable) in [("Auto", false), ("Pick", true)] {
            let levels = chain(&view, entry);
            assert_eq!(levels.len(), 1);
            let level = &levels[0];
            assert_eq!(level.selectable, selectable);
            assert_eq!(level.current.as_ref().map(|m| m.name.as_str()), Some("Auto"));
        }
        Ok(())
    }

    #[test]
    fn default_entry_prefers_saved_then_match_then_busiest() {
        let list = [entry("A", 3, false), entry("B", 1, true), entry("C", 9, false)];
        assert_eq!(default_entry(&list, Some("C")).map(|e| e.group.as_str()), Some("C"));
        assert_eq!(default_entry(&list, Some("gone")).map(|e| e.group.as_str()), Some("B"));
        let list = [entry("A", 3, false), entry("C", 9, false)];
        assert_eq!(default_entry(&list, None).map(|e| e.group.as_str()), Some("C"));
        assert!(default_entry(&[], None).is_none());
    }
}
