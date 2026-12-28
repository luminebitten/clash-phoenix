use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Sequence, Value};
use std::collections::{BTreeMap, HashSet};
use tristr::TriStr;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SeqMap {
    pub prepend: Sequence,
    pub append: Sequence,
    pub delete: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub disabled: Vec<String>,
    /// Changes to proxy groups of the profile, by name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub change: BTreeMap<String, GroupChange>,
}

/// What a group is to have instead of what its profile says. Everything else keeps following the profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupChange {
    /// Settings by their key. Null removes one.
    #[serde(skip_serializing_if = "Mapping::is_empty")]
    pub set: Mapping,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub add: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<String>,
}

impl GroupChange {
    pub fn is_empty(&self) -> bool {
        self.set.is_empty() && self.add.is_empty() && self.remove.is_empty()
    }

    pub fn apply(&self, group: &mut Mapping) {
        for (key, value) in &self.set {
            // The name is what a change finds its group by.
            if key == "name" {
                continue;
            }
            if value.is_null() {
                group.remove(key);
            } else {
                group.insert(key.clone(), value.clone());
            }
        }
        if self.add.is_empty() && self.remove.is_empty() {
            return;
        }
        let mut members = match group.remove("proxies") {
            Some(Value::Sequence(members)) => members,
            _ => Sequence::new(),
        };
        members.retain(|member| {
            member
                .as_str()
                .is_none_or(|name| !self.remove.iter().chain(&self.add).any(|changed| changed == name))
        });
        let added = self.add.iter().map(|name| Value::from(name.as_str()));
        // An automatic group can rank its members, so a new one must not outrank those it has.
        if is_selector_group(group) {
            members.splice(..0, added);
        } else {
            members.extend(added);
        }
        group.insert("proxies".into(), members.into());
    }

    /// Takes over an edit, so that applying this to `original` no longer gives `before` but `after`.
    /// What the edit did not touch stays, even where the profile has the same by now.
    pub fn record(&mut self, original: &Mapping, before: &Mapping, after: &Mapping) {
        for key in before.keys().chain(after.keys()) {
            if key == "proxies" || before.get(key) == after.get(key) {
                continue;
            }
            if after.get(key) == original.get(key) {
                self.set.remove(key);
            } else {
                self.set
                    .insert(key.clone(), after.get(key).cloned().unwrap_or_default());
            }
        }
        let base = if self.set.contains_key("proxies") {
            &self.set
        } else {
            original
        };
        let base: HashSet<&str> = members(base).collect();
        let had: HashSet<&str> = members(before).collect();
        let has: HashSet<&str> = members(after).collect();
        let lost = members(before).filter(|name| !has.contains(name) && base.contains(name));
        self.remove
            .retain(|name| had.contains(name.as_str()) == has.contains(name.as_str()));
        self.remove.extend(lost.map(str::to_owned));
        // In the order of the edited group, which can decide which member is used.
        let added: HashSet<&str> = self.add.iter().map(String::as_str).collect();
        self.add = members(after)
            .filter(|name| !base.contains(name) || added.contains(name))
            .map(str::to_owned)
            .collect();
    }
}

fn members(group: &Mapping) -> impl Iterator<Item = &str> {
    group
        .get("proxies")
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

impl SeqMap {
    /// Removes disabled rules after all sources have contributed to the runtime list.
    pub(super) fn remove_disabled_rules(&self, config: &mut Mapping) {
        if self.disabled.is_empty() {
            return;
        }
        let disabled: HashSet<&str> = self.disabled.iter().map(|rule| rule.trim()).collect();
        if let Some(Value::Sequence(rules)) = config.get_mut("rules") {
            rules.retain(|rule| rule.as_str().is_none_or(|text| !disabled.contains(text.trim())));
        }
    }
}

pub(super) fn proxy_name(proxy: &Value) -> Option<&str> {
    match proxy {
        Value::Mapping(proxy) => proxy.get("name").and_then(Value::as_str),
        Value::String(name) => Some(name),
        _ => None,
    }
}

pub(super) fn is_selector_group(group_map: &Mapping) -> bool {
    group_map.get("type").and_then(Value::as_str).is_some_and(|value| {
        let value = value.to_ascii_lowercase();
        value == "select" || value == "selector"
    })
}

/// Applies a companion file to the list `field` of a profile. New nodes also enter a group, and
/// deleted ones leave all of them.
pub fn use_seq(seq: SeqMap, mut config: Mapping, field: &str) -> Mapping {
    let SeqMap {
        prepend,
        append,
        delete,
        change,
        ..
    } = seq;

    let added_proxy_names = if field == "proxies" {
        prepend
            .iter()
            .chain(&append)
            .filter_map(proxy_name)
            .map(TriStr::from)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };

    let deleted: HashSet<&str> = delete.iter().map(String::as_str).collect();

    let mut updated_items = match config.remove(field) {
        Some(Value::Sequence(items)) => items,
        _ => Sequence::new(),
    };
    if !deleted.is_empty() {
        updated_items.retain(|item| {
            let name = match item {
                Value::String(name) => Some(name),
                Value::Mapping(mapping) => match mapping.get("name") {
                    Some(Value::String(name)) => Some(name),
                    _ => None,
                },
                _ => None,
            };
            name.is_none_or(|name| !deleted.contains(name.as_str()))
        });
    }
    if field == "proxy-groups" && !change.is_empty() {
        for group in updated_items.iter_mut().filter_map(Value::as_mapping_mut) {
            if let Some(change) = group
                .get("name")
                .and_then(Value::as_str)
                .and_then(|name| change.get(name))
            {
                change.apply(group);
            }
        }
    }
    updated_items.splice(..0, prepend);
    updated_items.extend(append);
    config.insert(Value::String(field.into()), Value::Sequence(updated_items));

    if field != "proxies" || (added_proxy_names.is_empty() && deleted.is_empty()) {
        return config;
    }

    let Some(proxy_groups_value) = config.remove("proxy-groups") else {
        return config;
    };

    let Value::Sequence(mut proxy_groups) = proxy_groups_value else {
        config.insert(Value::String("proxy-groups".into()), proxy_groups_value);
        return config;
    };

    let destination = proxy_groups
        .iter()
        .position(|group| group.as_mapping().is_some_and(is_selector_group))
        .or_else(|| {
            proxy_groups.iter().position(|group| {
                matches!(
                    group.get("type").and_then(Value::as_str),
                    Some("url-test" | "fallback" | "load-balance" | "smart")
                )
            })
        });
    for (index, group) in proxy_groups.iter_mut().enumerate() {
        let Value::Mapping(group_map) = group else {
            continue;
        };
        let mut group_proxies = match group_map.remove("proxies") {
            Some(Value::Sequence(mut proxies)) => {
                if !deleted.is_empty() {
                    proxies.retain(|member| !matches!(member, Value::String(name) if deleted.contains(name.as_str())));
                }
                Some(proxies)
            }
            Some(value) => {
                group_map.insert(Value::String("proxies".into()), value);
                None
            }
            None => None,
        };

        // Mihomo expands these flags after reading explicit members, without deduplicating.
        // A filter can leave the new nodes out, so they still need an explicit entry then.
        let includes_nodes = !group_map.contains_key("filter")
            && ["include-all", "include-all-proxies"]
                .iter()
                .any(|key| group_map.get(*key).and_then(Value::as_bool) == Some(true));
        if Some(index) == destination && !added_proxy_names.is_empty() && !includes_nodes {
            let added = added_proxy_names
                .iter()
                .map(|name| Value::String(name.as_str().to_owned()));
            let base = group_proxies.unwrap_or_else(Sequence::new);
            // An automatic group can rank its members, so a new node must not outrank the ones it has.
            let mut merged_proxies: Sequence = if is_selector_group(group_map) {
                added.chain(base).collect()
            } else {
                base.into_iter().chain(added).collect()
            };
            let mut seen = HashSet::new();
            merged_proxies.retain(|value| value.as_str().is_none_or(|name| seen.insert(name.to_owned())));
            group_proxies = Some(merged_proxies);
        }

        if let Some(group_proxies) = group_proxies {
            group_map.insert(Value::String("proxies".into()), Value::Sequence(group_proxies));
        }
    }
    config.insert(Value::String("proxy-groups".into()), Value::Sequence(proxy_groups));

    config
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use serde_yaml_ng::Value;

    #[test]
    #[allow(clippy::expect_used)]
    fn disabled_rules_are_removed_by_trimmed_text() {
        let seq: SeqMap = serde_yaml_ng::from_str(
            "prepend: ['DOMAIN, first.invalid, DIRECT']\nappend: ['DOMAIN,second.invalid,DIRECT']\ndelete: []\ndisabled: [' DOMAIN, first.invalid, DIRECT ']\nnotes: {'DOMAIN,second.invalid,DIRECT': keep me}\n",
        )
        .expect("companion data should parse");
        let mut config = Mapping::new();
        config.insert(
            Value::from("rules"),
            Value::Sequence(vec![
                Value::from(" DOMAIN, first.invalid, DIRECT "),
                Value::from("DOMAIN,second.invalid,DIRECT"),
                Value::from("DOMAIN,third.invalid,DIRECT"),
            ]),
        );
        seq.remove_disabled_rules(&mut config);
        assert_eq!(
            config.get("rules").and_then(Value::as_sequence),
            Some(&vec![
                Value::from("DOMAIN,second.invalid,DIRECT"),
                Value::from("DOMAIN,third.invalid,DIRECT")
            ])
        );
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn old_sequence_files_default_disabled() {
        let seq: SeqMap = serde_yaml_ng::from_str("prepend: ['MATCH,DIRECT']\nappend: []\ndelete: []\n")
            .expect("legacy YAML should parse");
        assert!(seq.disabled.is_empty());
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn a_changed_group_keeps_its_place_and_follows_the_profile_elsewhere() {
        let read = |yaml: &str| serde_yaml_ng::from_str::<Mapping>(yaml).expect("test YAML");
        let edits: SeqMap = serde_yaml_ng::from_str(
            "
prepend: [{name: Mine, type: smart, proxies: [new]}]
change:
  Proxy: {set: {name: Other}, add: [Mine], remove: [old]}
  Auto: {set: {type: fallback, interval: null, hidden: true}, add: [Mine]}
  Gone: {add: [Mine]}
",
        )
        .expect("test edits");
        let profile = "
proxy-groups:
- {name: Proxy, type: select, proxies: [Auto, old, new]}
- {name: Auto, type: url-test, interval: 300, url: u, proxies: [old, new]}
";
        assert_eq!(
            use_seq(edits, read(profile), "proxy-groups"),
            read(
                "
proxy-groups:
- {name: Mine, type: smart, proxies: [new]}
- {name: Proxy, type: select, proxies: [Mine, Auto, new]}
- {name: Auto, type: fallback, url: u, hidden: true, proxies: [old, new, Mine]}
"
            )
        );
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn a_recorded_edit_gives_the_edited_group_and_stays_small() {
        let read = |yaml: &str| serde_yaml_ng::from_str::<Mapping>(yaml).expect("test YAML");
        let original = read("{type: url-test, interval: 300, proxies: [a, b]}");
        let mut change = GroupChange::default();
        let mut group = original.clone();
        for (edited, recorded) in [
            (
                "{type: fallback, proxies: [b, Mine]}",
                "{set: {type: fallback, interval: null}, add: [Mine], remove: [a]}",
            ),
            (
                "{type: fallback, proxies: [b, a, Mine, Other]}",
                "{set: {type: fallback, interval: null}, add: [Mine, Other]}",
            ),
            (
                "{type: fallback, proxies: [a, b, Renamed, Other]}",
                "{set: {type: fallback, interval: null}, add: [Renamed, Other]}",
            ),
            ("{type: url-test, interval: 300, proxies: [a, b]}", "{}"),
        ] {
            let edited = read(edited);
            change.record(&original, &group, &edited);
            assert_eq!(
                serde_yaml_ng::to_value(&change).expect("change"),
                Value::from(read(recorded))
            );
            group = original.clone();
            change.apply(&mut group);
            let sorted = |group: &Mapping| {
                let mut names: Vec<_> = members(group).map(str::to_owned).collect();
                names.sort();
                names
            };
            assert_eq!(sorted(&group), sorted(&edited));
        }

        // By now the profile has the added member itself, and no longer the removed one.
        let mut change: GroupChange = serde_yaml_ng::from_str("{add: [b], remove: [gone]}").expect("change");
        change.record(
            &original,
            &original,
            &read("{type: url-test, interval: 300, proxies: [a]}"),
        );
        assert_eq!((change.add.len(), change.remove), (0, vec!["gone".into(), "b".into()]));
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn test_delete_proxy_and_references() {
        let config_str = r#"
proxies:
- name: "proxy1"
  type: "ss"
- name: "proxy2"
  type: "vmess"
proxy-groups:
- name: "group1"
  type: "select"
  proxies:
    - "proxy1"
    - "proxy2"
- name: "group2"
  type: "select"
  proxies:
    - "proxy1"
"#;
        let mut config: Mapping = serde_yaml_ng::from_str(config_str).expect("Failed to parse test config YAML");

        let seq = SeqMap {
            prepend: Sequence::new(),
            append: Sequence::new(),
            delete: vec!["proxy1".to_string()],
            ..SeqMap::default()
        };

        config = use_seq(seq, config, "proxies");

        // Check if proxy1 is removed from proxies
        let proxies = config
            .get("proxies")
            .expect("proxies field should exist")
            .as_sequence()
            .expect("proxies should be a sequence");
        assert_eq!(proxies.len(), 1);
        assert_eq!(
            proxies[0]
                .as_mapping()
                .expect("proxy should be a mapping")
                .get("name")
                .expect("proxy should have name")
                .as_str()
                .expect("name should be string"),
            "proxy2"
        );

        // Check if proxy1 is removed from all groups
        let groups = config
            .get("proxy-groups")
            .expect("proxy-groups field should exist")
            .as_sequence()
            .expect("proxy-groups should be a sequence");
        let group1_proxies = groups[0]
            .as_mapping()
            .expect("group should be a mapping")
            .get("proxies")
            .expect("group should have proxies")
            .as_sequence()
            .expect("group proxies should be a sequence");
        let group2_proxies = groups[1]
            .as_mapping()
            .expect("group should be a mapping")
            .get("proxies")
            .expect("group should have proxies")
            .as_sequence()
            .expect("group proxies should be a sequence");

        assert_eq!(group1_proxies.len(), 1);
        assert_eq!(
            group1_proxies[0].as_str().expect("proxy name should be string"),
            "proxy2"
        );
        assert_eq!(group2_proxies.len(), 0);
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn test_add_new_proxies_to_first_selector_group() {
        let config_str = r#"
proxies:
- name: "proxy1"
  type: "ss"
proxy-groups:
- name: "group1"
  type: "select"
  proxies:
    - "proxy1"
- name: "group2"
  type: "select"
  proxies:
    - "proxy1"
"#;
        let mut config: Mapping = serde_yaml_ng::from_str(config_str).expect("Failed to parse test config YAML");

        let prepend: Sequence = serde_yaml_ng::from_str(
            r#"
- name: "proxy3"
  type: "ss"
"#,
        )
        .expect("Failed to parse prepend proxies");

        let append: Sequence = serde_yaml_ng::from_str(
            r#"
- name: "proxy4"
  type: "vmess"
"#,
        )
        .expect("Failed to parse append proxies");

        let seq = SeqMap {
            prepend,
            append,
            delete: vec![],
            ..SeqMap::default()
        };

        config = use_seq(seq, config, "proxies");

        let groups = config
            .get("proxy-groups")
            .expect("proxy-groups field should exist")
            .as_sequence()
            .expect("proxy-groups should be a sequence");
        let group1_proxies = groups[0]
            .as_mapping()
            .expect("group should be a mapping")
            .get("proxies")
            .expect("group should have proxies")
            .as_sequence()
            .expect("group proxies should be a sequence");
        let names: Vec<&str> = group1_proxies.iter().filter_map(Value::as_str).collect();
        assert_eq!(names, vec!["proxy3", "proxy4", "proxy1"]);

        let group2_proxies = groups[1]
            .as_mapping()
            .expect("group should be a mapping")
            .get("proxies")
            .expect("group should have proxies")
            .as_sequence()
            .expect("group proxies should be a sequence");
        let names: Vec<&str> = group2_proxies.iter().filter_map(Value::as_str).collect();
        assert_eq!(names, vec!["proxy1"]);
    }

    #[test]
    #[allow(clippy::expect_used)]
    fn test_preserve_non_sequence_proxy_groups() {
        let config_str = r#"
proxies:
- name: "proxy1"
  type: "ss"
proxy-groups: "invalid"
"#;
        let mut config: Mapping = serde_yaml_ng::from_str(config_str).expect("Failed to parse test config YAML");

        let seq = SeqMap {
            prepend: Sequence::new(),
            append: Sequence::new(),
            delete: vec!["proxy1".to_string()],
            ..SeqMap::default()
        };

        config = use_seq(seq, config, "proxies");

        assert_eq!(config.get("proxy-groups").and_then(Value::as_str), Some("invalid"));
    }
}
