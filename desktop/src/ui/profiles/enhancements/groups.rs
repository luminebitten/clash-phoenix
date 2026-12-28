//! The editor for the proxy groups of a profile. Every edit changes the selected group at once.
mod view;

pub(super) use view::{render_group_row, render_groups};

use crate::ui::locale::{t, tr_dynamic, validate_key};
use std::collections::{BTreeMap, HashMap, HashSet};

use gpui::{
    AppContext as _, Context, Entity, ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window,
};
use gpui_component::input::{InputEvent, InputState};
use phoenix_config_render::{FilterError, count_included};
use serde_yaml_ng::{Mapping, Value};

use super::super::format::invalid_number;
use super::rows::{Row, Section};
use super::{
    ActiveView, BUILTIN_POLICIES, ProfilesPage, SequenceEditorState, SequenceKind, SequenceTab, item_name, policy_label,
};
use crate::config::CoreFamily;

const TYPES: [&str; 6] = ["select", "url-test", "fallback", "load-balance", "smart", "relay"];

const EXCLUDE_TYPES: [&str; 28] = [
    "Direct",
    "Reject",
    "RejectDrop",
    "Compatible",
    "Pass",
    "Dns",
    "Shadowsocks",
    "ShadowsocksR",
    "Snell",
    "Socks5",
    "Http",
    "Vmess",
    "Vless",
    "Trojan",
    "Hysteria",
    "Hysteria2",
    "WireGuard",
    "Tuic",
    "Mieru",
    "Masque",
    "AnyTLS",
    "Sudoku",
    "Relay",
    "Selector",
    "Fallback",
    "URLTest",
    "LoadBalance",
    "Ssh",
];

struct FieldSpec {
    yaml: &'static str,
    key: &'static str,
    placeholder: &'static str,
    number: bool,
}

impl FieldSpec {
    const fn text(yaml: &'static str, key: &'static str, placeholder: &'static str) -> Self {
        Self {
            yaml,
            key: validate_key(key),
            placeholder,
            number: false,
        }
    }

    const fn number(yaml: &'static str, key: &'static str, placeholder: &'static str) -> Self {
        Self {
            number: true,
            ..Self::text(yaml, key, placeholder)
        }
    }

    fn label(&self) -> SharedString {
        tr_dynamic(self.key)
    }

    fn value(&self, raw: &str) -> Result<Option<Value>, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            Ok(None)
        } else if self.number {
            raw.parse::<u64>()
                .map(|number| Some(number.into()))
                .map_err(|_| invalid_number(&self.label()))
        } else {
            Ok(Some(raw.into()))
        }
    }
}

const NAME: usize = 0;
const FILTER: usize = 1;
const EXCLUDE_FILTER: usize = 2;
const URL: usize = 3;
const INTERVAL: usize = 4;
const TIMEOUT: usize = 5;
const MAX_FAILED: usize = 6;
const EXPECTED_STATUS: usize = 7;
const ICON: usize = 8;
const INTERFACE: usize = 9;
const ROUTING_MARK: usize = 10;

/// An empty field leaves the choice to the core. The placeholder shows what that is, or an example.
const FIELDS: [FieldSpec; 11] = [
    FieldSpec::text("name", "profiles.modals.groupsEditor.fields.name", ""),
    FieldSpec::text("filter", "profiles.modals.groupsEditor.fields.filter", "(?i)hk|tw"),
    FieldSpec::text(
        "exclude-filter",
        "profiles.modals.groupsEditor.fields.excludeFilter",
        "(?i)expire|traffic",
    ),
    FieldSpec::text(
        "url",
        "profiles.modals.groupsEditor.fields.healthCheckUrl",
        "https://www.gstatic.com/generate_204",
    ),
    FieldSpec::number("interval", "profiles.modals.groupsEditor.fields.interval", "300"),
    FieldSpec::number("timeout", "shared.labels.timeout", "5000"),
    FieldSpec::number(
        "max-failed-times",
        "profiles.modals.groupsEditor.fields.maxFailedTimes",
        "5",
    ),
    FieldSpec::text(
        "expected-status",
        "profiles.modals.groupsEditor.fields.expectedStatus",
        "*",
    ),
    FieldSpec::text("icon", "profiles.modals.groupsEditor.fields.icon", "https://"),
    FieldSpec::text(
        "interface-name",
        "profiles.modals.groupsEditor.fields.interfaceName",
        "",
    ),
    FieldSpec::number(
        "routing-mark",
        "profiles.modals.groupsEditor.fields.routingMark",
        "6666",
    ),
];

const INCLUDE_ALL: &str = "include-all";
const INCLUDE_NODES: &str = "include-all-proxies";
const INCLUDE_PROVIDERS: &str = "include-all-providers";
/// The core treats a missing `lazy` as on.
const LAZY: &str = "lazy";
const DISABLE_UDP: &str = "disable-udp";
const HIDDEN: &str = "hidden";

fn supports(family: CoreFamily, kind: &str) -> bool {
    match kind {
        "smart" => family == CoreFamily::ClashRs,
        // Mihomo removed it and refuses the whole profile.
        "relay" => family != CoreFamily::Mihomo,
        _ => true,
    }
}

fn type_name(kind: &str) -> SharedString {
    if TYPES.contains(&kind) {
        tr_dynamic(&format!("profiles.modals.groupsEditor.types.{kind}"))
    } else {
        kind.to_owned().into()
    }
}

fn text<'a>(group: &'a Mapping, key: &str) -> &'a str {
    group.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn names<'a>(group: &'a Mapping, key: &str) -> impl Iterator<Item = &'a str> {
    group
        .get(key)
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn is_on(group: &Mapping, key: &str) -> bool {
    match key {
        // Smart groups know this setting by another name.
        DISABLE_UDP if text(group, "type") == "smart" => group.get("udp") == Some(&Value::Bool(false)),
        _ => group.get(key).and_then(Value::as_bool).unwrap_or(key == LAZY),
    }
}

fn includes_all(group: &Mapping) -> bool {
    [INCLUDE_ALL, INCLUDE_NODES, INCLUDE_PROVIDERS]
        .iter()
        .any(|key| is_on(group, key))
}

fn set(group: &mut Mapping, key: &str, value: Option<Value>) {
    match value {
        Some(value) => {
            group.insert(key.into(), value);
        }
        None => {
            group.remove(key);
        }
    }
}

fn switch(group: &mut Mapping, key: &str, on: bool) {
    match key {
        DISABLE_UDP if text(group, "type") == "smart" => set(group, "udp", on.then_some(false.into())),
        _ => set(group, key, (on != (key == LAZY)).then_some(on.into())),
    }
}

fn set_type(group: &mut Mapping, kind: &str) {
    let no_udp = is_on(group, DISABLE_UDP);
    if no_udp {
        switch(group, DISABLE_UDP, false);
    }
    group.insert("type".into(), kind.into());
    if no_udp {
        switch(group, DISABLE_UDP, true);
    }
}

fn edit_names(group: &mut Mapping, key: &str, edit: impl FnOnce(&mut Vec<String>)) {
    let mut list = names(group, key).map(str::to_owned).collect();
    edit(&mut list);
    set(group, key, (!list.is_empty()).then(|| list.into()));
}

fn toggle_name(list: &mut Vec<String>, name: &str) {
    let count = list.len();
    list.retain(|chosen| chosen != name);
    if list.len() == count {
        list.push(name.to_owned());
    }
}

/// Whether the members of `from`, or their members, include `to`.
fn leads_to(groups: &HashMap<&str, Vec<&str>>, from: &str, to: &str) -> bool {
    let mut seen = HashSet::new();
    let mut open: Vec<&str> = groups.get(from).cloned().unwrap_or_default();
    while let Some(name) = open.pop() {
        if name == to {
            return true;
        }
        if seen.insert(name) {
            open.extend(groups.get(name).into_iter().flatten());
        }
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Members,
    UsedIn,
    Options,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChoiceKind {
    Group(Row),
    Provider,
    Builtin,
    Node,
    Missing,
}

struct Choice {
    name: String,
    label: SharedString,
    detail: SharedString,
    kind: ChoiceKind,
    chosen: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Groups,
    Builtin,
    Providers,
    Nodes,
}

enum Line {
    Heading {
        list: List,
        chosen: usize,
        total: usize,
    },
    Choice(Choice),
    /// Groups that cannot be chosen, because two groups would end up inside each other.
    Loops(SharedString),
}

impl Line {
    fn loops(names: &[&str]) -> Option<Self> {
        (!names.is_empty()).then(|| {
            let note = t!("profiles.modals.groupsEditor.notes.loop");
            Self::Loops(format!("{note}: {}", names.join(", ")).into())
        })
    }
}

pub(super) struct GroupForm {
    family: CoreFamily,
    pub(super) selected: Option<Row>,
    /// The selected group with its changes.
    current: Option<Mapping>,
    /// The inputs still show another group. Filling them takes the window.
    stale: bool,
    focus_name: bool,
    tab: Tab,
    /// One input per entry in `FIELDS`.
    inputs: Vec<Entity<InputState>>,
    /// Inputs with text that the group cannot take, and why.
    invalid: BTreeMap<usize, String>,
    search: Entity<InputState>,
    query: String,
    chosen_only: bool,
    folded: Vec<List>,
    /// The nodes of the profile, with their names and types only.
    pub(super) nodes: Vec<Value>,
    pub(super) names_in_rules: HashSet<String>,
    lines: Vec<Line>,
    lines_scroll: UniformListScrollHandle,
    chosen_count: usize,
    used_count: usize,
    /// How many nodes `include-all` brings.
    included: Result<usize, FilterError>,
}

impl GroupForm {
    pub(super) fn new(
        family: CoreFamily,
        window: &mut Window,
        cx: &mut Context<ProfilesPage>,
    ) -> (Self, Vec<Subscription>) {
        let inputs: Vec<_> = FIELDS
            .iter()
            .map(|field| cx.new(|cx| InputState::new(window, cx).placeholder(field.placeholder)))
            .collect();
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("shared.placeholders.filter"))
                .clean_on_escape()
        });
        let mut subscriptions: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(index, input)| {
                cx.subscribe(input, move |this, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value();
                        this.edit_groups(cx, |seq| seq.edit_group_field(index, &text));
                    }
                })
            })
            .collect();
        subscriptions.push(cx.subscribe(&search, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let query = input.read(cx).value().trim().to_lowercase();
                this.edit_groups(cx, |seq| {
                    seq.group.query = query;
                    seq.refresh_groups();
                });
            }
        }));
        let form = Self {
            family,
            selected: None,
            current: None,
            stale: false,
            focus_name: false,
            tab: Tab::Members,
            inputs,
            invalid: BTreeMap::new(),
            search,
            query: String::new(),
            chosen_only: false,
            folded: vec![List::Builtin],
            nodes: Vec::new(),
            names_in_rules: HashSet::new(),
            lines: Vec::new(),
            lines_scroll: UniformListScrollHandle::new(),
            chosen_count: 0,
            used_count: 0,
            included: Ok(0),
        };
        (form, subscriptions)
    }

    /// Shows the group in a row from its start, also when it is new to the selected row.
    pub(super) fn show(&mut self, row: Option<Row>) {
        self.selected = row;
        self.stale = true;
        self.invalid.clear();
        self.query.clear();
        self.chosen_only = false;
        self.lines_scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    /// A search looks into folded lists too.
    fn is_folded(&self, list: List) -> bool {
        self.query.is_empty() && self.folded.contains(&list)
    }

    fn matches(&self, name: &str, label: &str) -> bool {
        self.query.is_empty() || name.to_lowercase().contains(&self.query) || label.to_lowercase().contains(&self.query)
    }
}

impl ProfilesPage {
    pub(in crate::ui::profiles) fn sync_group_core(&mut self) {
        if let ActiveView::SequenceEditor(seq) = &mut self.active_view {
            seq.group.family = self.verge.get_valid_clash_core().family();
        }
    }

    fn edit_groups(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut SequenceEditorState)) {
        if let ActiveView::SequenceEditor(seq) = &mut self.active_view {
            edit(seq);
            cx.notify();
        }
    }
}

impl SequenceEditorState {
    /// Whether an entry that ends up in the config already has this name.
    pub(super) fn uses_name(&self, name: &str) -> bool {
        self.prepend
            .iter()
            .chain(&self.append)
            .chain(
                self.original_items
                    .iter()
                    .filter(|item| item_name(item).is_none_or(|name| !self.delete_set.contains(name))),
            )
            .any(|item| item_name(item) == Some(name))
    }

    /// Mihomo keeps nodes and groups under one name each.
    fn group_name_taken(&self, name: &str) -> bool {
        self.uses_name(name)
            || BUILTIN_POLICIES.contains(&name)
            || self.group.nodes.iter().any(|node| item_name(node) == Some(name))
    }

    fn group_name(&self, row: Row) -> &str {
        self.section(row.section)
            .get(row.index)
            .and_then(item_name)
            .unwrap_or_default()
    }

    fn group_deleted(&self, row: Row) -> bool {
        row.section == Section::Original && self.delete_set.contains(self.group_name(row))
    }

    fn group_changed(&self, row: Row) -> bool {
        row.section == Section::Original && self.change.contains_key(self.group_name(row))
    }

    fn group_at(&self, row: Row) -> Option<Mapping> {
        let mut group = self.section(row.section).get(row.index)?.as_mapping()?.clone();
        if row.section == Section::Original
            && let Some(change) = self.change.get(self.group_name(row))
        {
            change.apply(&mut group);
        }
        Some(group)
    }

    /// The groups that will be in the config, in their order.
    fn kept_groups(&self) -> Vec<(Row, Mapping)> {
        [Section::Prepend, Section::Original, Section::Append]
            .into_iter()
            .flat_map(|section| (0..self.section(section).len()).map(move |index| Row { section, index }))
            .filter(|&row| !self.group_deleted(row))
            .filter_map(|row| Some((row, self.group_at(row)?)))
            .collect()
    }

    fn write_group(&mut self, row: Row, edit: impl FnOnce(&mut Mapping)) {
        let Some(before) = self.group_at(row).filter(|_| !self.doc.session.save.busy()) else {
            return;
        };
        let mut after = before.clone();
        edit(&mut after);
        if row.section == Section::Original {
            let name = self.group_name(row).to_owned();
            let Some(original) = self.original_items[row.index].as_mapping() else {
                return;
            };
            let change = self.change.entry(name.clone()).or_default();
            change.record(original, &before, &after);
            if change.is_empty() {
                self.change.remove(&name);
            }
        } else if let Some(list) = self.editable_section(row.section) {
            list[row.index] = after.into();
        }
    }

    fn edit_group(&mut self, row: Row, edit: impl FnOnce(&mut Mapping)) {
        self.write_group(row, edit);
        self.mark_visual_changed();
    }

    fn edit_selected(&mut self, edit: impl FnOnce(&mut Mapping)) {
        if let Some(row) = self.group.selected {
            self.edit_group(row, edit);
        }
    }

    /// Changes a member in every group that has it.
    fn edit_member_everywhere(&mut self, name: &str, edit: impl Fn(&mut Vec<String>)) {
        for (row, group) in self.kept_groups() {
            if names(&group, "proxies").any(|member| member == name) {
                self.write_group(row, |group| edit_names(group, "proxies", &edit));
            }
        }
    }

    fn edit_group_field(&mut self, index: usize, text: &str) {
        let Some(row) = self.group.selected else {
            return;
        };
        let result = if index == NAME {
            self.rename_group(row, text.trim())
        } else {
            FIELDS[index]
                .value(text)
                .map(|value| self.edit_group(row, |group| set(group, FIELDS[index].yaml, value)))
        };
        match result {
            Ok(()) => self.group.invalid.remove(&index),
            Err(message) => self.group.invalid.insert(index, message),
        };
    }

    fn rename_group(&mut self, row: Row, name: &str) -> Result<(), String> {
        let old = self.group_name(row).to_owned();
        if row.section == Section::Original || name == old {
            return Ok(());
        }
        // Rules live in another file. A name on its way to a new group was never saved, so none depend on it.
        let saved = self.saved_parts.as_ref().is_some_and(|saved| {
            let mut own = saved.prepend.iter().chain(&saved.append);
            own.any(|item| item_name(item) == Some(&old))
        });
        if saved && self.group.names_in_rules.contains(&old) {
            return Err(t!("profiles.modals.groupsEditor.errors.nameInRules").replace("{{name}}", &old));
        }
        if name.is_empty() {
            return Err(t!("profiles.modals.groupsEditor.errors.nameRequired").to_string());
        }
        if self.group_name_taken(name) {
            return Err(t!("profiles.modals.groupsEditor.errors.nameExists").to_string());
        }
        self.write_group(row, |group| {
            group.insert("name".into(), name.into());
        });
        self.edit_member_everywhere(&old, |members| {
            for member in members.iter_mut().filter(|member| **member == old) {
                name.clone_into(member);
            }
        });
        self.mark_visual_changed();
        Ok(())
    }

    fn add_group(&mut self) {
        if self.doc.session.save.busy() {
            return;
        }
        let base = t!("profiles.modals.groupsEditor.actions.new");
        let name = (1..)
            .map(|number| {
                if number == 1 {
                    base.to_string()
                } else {
                    format!("{base} {number}")
                }
            })
            .find(|name| !self.group_name_taken(name))
            .unwrap_or_default();
        let group = Mapping::from_iter([("name".into(), name.into()), ("type".into(), TYPES[0].into())]);
        self.prepend.insert(0, group.into());
        self.group.show(Some(Row {
            section: Section::Prepend,
            index: 0,
        }));
        self.group.focus_name = true;
        self.group.tab = Tab::Members;
        self.compact_tab = SequenceTab::Builder;
        self.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.mark_visual_changed();
    }

    /// A group that is gone cannot stay a member, unless it stood in for one of the profile.
    pub(super) fn forget_group(&mut self, name: &str) {
        if !self.original_items.iter().any(|item| item_name(item) == Some(name)) {
            self.edit_member_everywhere(name, |members| members.retain(|member| member != name));
        }
        self.group.show(self.group.selected);
    }

    pub(super) fn select_group(&mut self, row: Row) {
        if self.target.kind == SequenceKind::Groups && self.group.selected != Some(row) {
            self.group.show(Some(row));
            self.refresh_groups();
        }
    }

    pub(super) fn open_group(&mut self, row: Row) {
        self.compact_tab = SequenceTab::Builder;
        self.select_group(row);
    }

    fn toggle_choice(&mut self, index: usize) {
        let Some(Line::Choice(choice)) = self.group.lines.get(index) else {
            return;
        };
        let Some(row) = self.group.selected else {
            return;
        };
        let (name, kind) = (choice.name.clone(), choice.kind);
        match kind {
            ChoiceKind::Group(parent) if self.group.tab == Tab::UsedIn => {
                let name = self.group_name(row).to_owned();
                self.edit_group(parent, |group| {
                    edit_names(group, "proxies", |members| toggle_name(members, &name));
                });
            }
            ChoiceKind::Provider => {
                self.edit_group(row, |group| edit_names(group, "use", |list| toggle_name(list, &name)));
            }
            _ => self.edit_group(row, |group| {
                edit_names(group, "proxies", |members| toggle_name(members, &name));
            }),
        }
    }

    fn toggle_fold(&mut self, list: List) {
        let folded = &mut self.group.folded;
        let count = folded.len();
        folded.retain(|entry| *entry != list);
        if folded.len() == count {
            folded.push(list);
        }
        self.refresh_groups();
    }

    fn listed_nodes(&self) -> impl Iterator<Item = &Choice> {
        self.group.lines.iter().filter_map(|line| match line {
            Line::Choice(choice) if choice.kind == ChoiceKind::Node => Some(choice),
            _ => None,
        })
    }

    fn choose_listed_nodes(&mut self, choose: bool) {
        let listed: Vec<String> = self.listed_nodes().map(|choice| choice.name.clone()).collect();
        self.edit_selected(|group| {
            edit_names(group, "proxies", |members| {
                if choose {
                    let had: HashSet<String> = members.iter().cloned().collect();
                    members.extend(listed.into_iter().filter(|name| !had.contains(name)));
                } else {
                    let listed: HashSet<String> = listed.into_iter().collect();
                    members.retain(|name| !listed.contains(name));
                }
            });
        });
    }

    fn move_member(&mut self, name: &str, down: bool) {
        self.edit_selected(|group| {
            edit_names(group, "proxies", |members| {
                if let Some(from) = members.iter().position(|member| member == name)
                    && let Some(to) = if down { Some(from + 1) } else { from.checked_sub(1) }
                    && to < members.len()
                {
                    members.swap(from, to);
                }
            });
        });
    }

    /// Finds what a core would refuse, and shows the group it is in.
    pub(in crate::ui::profiles) fn check_groups(&mut self) -> Result<(), String> {
        if self.target.kind != SequenceKind::Groups || !self.visual_mode {
            return Ok(());
        }
        if let Some((&index, message)) = self.group.invalid.first_key_value() {
            let message = message.clone();
            self.compact_tab = SequenceTab::Builder;
            if index > EXCLUDE_FILTER {
                self.group.tab = Tab::Options;
            }
            return Err(message);
        }
        let groups = self.kept_groups();

        let empty = groups.iter().find(|(row, group)| {
            (row.section != Section::Original || self.group_changed(*row))
                && !includes_all(group)
                && names(group, "use").next().is_none()
                // An extension can still add a member that the profile does not know.
                && names(group, "proxies").next().is_none()
        });
        let Some((row, group)) = empty else {
            return Ok(());
        };
        let message = format!(
            "{}: {}",
            text(group, "name"),
            t!("profiles.modals.groupsEditor.errors.membersRequired")
        );
        self.open_group(*row);
        self.group.tab = Tab::Members;
        self.refresh_groups();
        Err(message)
    }

    pub(in crate::ui::profiles) fn sync_group_inputs(&mut self, window: &mut Window, cx: &mut Context<ProfilesPage>) {
        let form = &mut self.group;
        if form.query.is_empty() && !form.search.read(cx).value().is_empty() {
            form.search.update(cx, |input, cx| input.set_value("", window, cx));
        }
        if !std::mem::take(&mut form.stale) {
            return;
        }
        for (field, input) in FIELDS.iter().zip(&form.inputs) {
            let text = match form.current.as_ref().and_then(|group| group.get(field.yaml)) {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Number(number)) => number.to_string(),
                _ => String::new(),
            };
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        if std::mem::take(&mut form.focus_name) {
            form.inputs[NAME].update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        }
    }

    /// Brings everything that is drawn from the groups up to date.
    pub(super) fn refresh_groups(&mut self) {
        if self.target.kind != SequenceKind::Groups {
            return;
        }
        if !self
            .group
            .selected
            .is_some_and(|row| row.index < self.section(row.section).len())
        {
            let nearest = self.visible_rows.get(self.cursor.unwrap_or_default()).copied();
            self.group.show(nearest);
        }
        self.cursor = self
            .group
            .selected
            .and_then(|selected| self.visible_rows.iter().position(|row| *row == selected));

        let current = self.group.selected.and_then(|row| self.group_at(row));
        let groups = self.kept_groups();
        let own = current.as_ref().map_or_default(|group| text(group, "name"));
        self.group.chosen_count = current
            .as_ref()
            .map_or(0, |group| names(group, "proxies").count() + names(group, "use").count());
        self.group.used_count = groups
            .iter()
            .filter(|(_, group)| names(group, "proxies").any(|member| member == own))
            .count();
        self.group.included = current
            .as_ref()
            .map_or(Ok(0), |group| count_included(group, &self.group.nodes));
        self.group.lines = match (&current, self.group.tab) {
            (Some(group), Tab::Members) => self.member_lines(group, &groups),
            (Some(_), Tab::UsedIn) => self.parent_lines(own, &groups),
            _ => Vec::new(),
        };
        self.group.current = current;
    }

    fn member_lines(&self, group: &Mapping, groups: &[(Row, Mapping)]) -> Vec<Line> {
        let own = text(group, "name");
        let links = group_links(groups);
        let members: HashSet<&str> = names(group, "proxies").collect();
        let used: HashSet<&str> = names(group, "use").collect();
        let choice = |name: &str, detail: SharedString, kind, chosen| Choice {
            name: name.to_owned(),
            label: policy_label(name).into(),
            detail,
            kind,
            chosen,
        };
        let (looping, possible): (Vec<_>, Vec<_>) = groups
            .iter()
            .filter(|(_, member)| text(member, "name") != own)
            .partition(|(_, member)| {
                let name = text(member, "name");
                !members.contains(name) && leads_to(&links, name, own)
            });
        let choices_of_groups = possible.into_iter().map(|(row, member)| {
            let name = text(member, "name");
            let kind = type_name(text(member, "type"));
            choice(name, kind, ChoiceKind::Group(*row), members.contains(name))
        });
        let choices_of_providers = self.provider_options.iter().map(|name| {
            choice(
                name,
                SharedString::default(),
                ChoiceKind::Provider,
                used.contains(name.as_str()),
            )
        });
        let choices_of_nodes = self.group.nodes.iter().filter_map(|node| {
            let name = item_name(node)?;
            let kind = node.get("type").and_then(Value::as_str).unwrap_or_default();
            Some(choice(
                name,
                kind.to_owned().into(),
                ChoiceKind::Node,
                members.contains(name),
            ))
        });
        let builtins = BUILTIN_POLICIES.into_iter().map(|name| {
            choice(
                name,
                SharedString::default(),
                ChoiceKind::Builtin,
                members.contains(name),
            )
        });

        if self.group.chosen_only {
            let mut known: HashMap<String, Choice> = choices_of_groups
                .chain(builtins)
                .chain(choices_of_nodes)
                .filter(|choice| choice.chosen)
                .map(|choice| (choice.name.clone(), choice))
                .collect();
            return names(group, "proxies")
                .map(|name| {
                    known.remove(name).unwrap_or_else(|| {
                        let missing = t!("profiles.modals.groupsEditor.members.missing");
                        choice(name, missing, ChoiceKind::Missing, true)
                    })
                })
                .chain(choices_of_providers.filter(|choice| choice.chosen))
                .filter(|choice| self.group.matches(&choice.name, &choice.label))
                .map(Line::Choice)
                .collect();
        }

        let mut lines = Vec::new();
        let mut section = |list: List, choices: &mut dyn Iterator<Item = Choice>, looping: &[&str]| {
            let choices: Vec<_> = choices
                .filter(|choice| self.group.matches(&choice.name, &choice.label))
                .collect();
            if choices.is_empty() && looping.is_empty() {
                return;
            }
            lines.push(Line::Heading {
                list,
                chosen: choices.iter().filter(|choice| choice.chosen).count(),
                total: choices.len(),
            });
            if !self.group.is_folded(list) {
                lines.extend(choices.into_iter().map(Line::Choice));
                lines.extend(Line::loops(looping));
            }
        };
        let looping: Vec<&str> = looping
            .iter()
            .map(|(_, group)| text(group, "name"))
            .filter(|name| self.group.matches(name, ""))
            .collect();
        section(List::Groups, &mut { choices_of_groups }, &looping);
        section(List::Builtin, &mut { builtins }, &[]);
        section(List::Providers, &mut { choices_of_providers }, &[]);
        if !is_on(group, INCLUDE_ALL) && !is_on(group, INCLUDE_NODES) {
            section(List::Nodes, &mut { choices_of_nodes }, &[]);
        }
        lines
    }

    fn parent_lines(&self, own: &str, groups: &[(Row, Mapping)]) -> Vec<Line> {
        let links = group_links(groups);
        let has_own = |group: &Mapping| names(group, "proxies").any(|member| member == own);
        let (looping, mut parents): (Vec<_>, Vec<_>) = groups
            .iter()
            .filter(|(_, group)| text(group, "name") != own)
            .filter(|(_, group)| self.group.matches(text(group, "name"), ""))
            .partition(|(_, group)| !has_own(group) && leads_to(&links, own, text(group, "name")));
        let looping: Vec<&str> = looping.iter().map(|(_, group)| text(group, "name")).collect();
        // Offering a group as a choice is what this is mostly for.
        parents.sort_by_key(|(_, group)| text(group, "type") != "select");
        parents
            .into_iter()
            .map(|(row, group)| {
                let name = text(group, "name");
                Line::Choice(Choice {
                    name: name.to_owned(),
                    label: name.to_owned().into(),
                    detail: type_name(text(group, "type")),
                    kind: ChoiceKind::Group(*row),
                    chosen: has_own(group),
                })
            })
            .chain(Line::loops(&looping))
            .collect()
    }
}

/// The groups that each group has as members.
fn group_links(groups: &[(Row, Mapping)]) -> HashMap<&str, Vec<&str>> {
    let all: HashSet<&str> = groups.iter().map(|(_, group)| text(group, "name")).collect();
    groups
        .iter()
        .map(|(_, group)| {
            let members = names(group, "proxies").filter(|name| all.contains(name));
            (text(group, "name"), members.collect())
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "tests assert by panicking")]
mod tests {
    use super::*;
    use crate::config::ClashCore;

    fn group(yaml: &str) -> Mapping {
        serde_yaml_ng::from_str(yaml).expect("test YAML")
    }

    #[test]
    fn a_core_is_offered_only_the_types_it_runs() {
        for core in ClashCore::ALL {
            let mihomo = core.family() == CoreFamily::Mihomo;
            let clash_rust = core.family() == CoreFamily::ClashRs;
            assert_eq!(supports(core.family(), "smart"), clash_rust, "{core:?}");
            assert_eq!(supports(core.family(), "relay"), !mihomo, "{core:?}");
            assert!(supports(core.family(), "select"));
        }
    }

    #[test]
    fn settings_at_their_default_are_not_written() {
        let mut edited = group("{type: url-test}");
        for key in [LAZY, HIDDEN, DISABLE_UDP] {
            let before = is_on(&edited, key);
            switch(&mut edited, key, !before);
            assert_eq!(is_on(&edited, key), !before, "{key}");
        }
        assert_eq!(
            edited,
            group("{type: url-test, lazy: false, hidden: true, disable-udp: true}")
        );
        set_type(&mut edited, "smart");
        assert_eq!(edited, group("{type: smart, lazy: false, hidden: true, udp: false}"));
        assert!(is_on(&edited, DISABLE_UDP));
        set_type(&mut edited, "url-test");
        for key in [LAZY, HIDDEN, DISABLE_UDP] {
            let on = is_on(&edited, key);
            switch(&mut edited, key, !on);
        }
        assert_eq!(edited, group("{type: url-test}"));
    }

    #[test]
    fn groups_inside_each_other_are_found_through_other_groups() {
        let links = HashMap::from([("A", vec!["B"]), ("B", vec!["C", "B"]), ("C", vec![])]);
        assert!(leads_to(&links, "A", "C"));
        assert!(!leads_to(&links, "C", "A"));
        assert!(!leads_to(&links, "A", "A"));
    }
}
