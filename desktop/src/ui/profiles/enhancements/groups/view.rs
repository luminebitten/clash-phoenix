//! Draws the group editor: the groups on one side, the selected one on the other.
use std::ops::Range;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, AppContext as _, Context, CursorStyle, Div, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
    uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::Input;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, tooltip::Tooltip};
use phoenix_config_render::FilterError;
use serde_yaml_ng::{Mapping, Value};

use super::super::rows::{Row, Section, render_sequence_list_panel};
use super::super::{ActiveView, ProfilesPage, SequenceEditorState, SequenceTab, item_name, labeled_block};
use super::{
    Choice, ChoiceKind, DISABLE_UDP, EXCLUDE_FILTER, EXCLUDE_TYPES, EXPECTED_STATUS, FIELDS, FILTER, HIDDEN, ICON,
    INCLUDE_ALL, INCLUDE_NODES, INCLUDE_PROVIDERS, INTERFACE, INTERVAL, LAZY, Line, List, MAX_FAILED, NAME,
    ROUTING_MARK, TIMEOUT, TYPES, Tab, URL, includes_all, is_on, names, set, set_type, supports, switch, text,
    type_name,
};
use crate::ui::locale::{t, tr_dynamic};
use crate::ui::profiles::{cards::DragPreview, dialogs};
use crate::ui::{kit, style};

const LINE: f32 = 32.;
const LIST_WIDTH: f32 = 290.;

pub(in crate::ui::profiles::enhancements) fn render_groups(
    seq: &SequenceEditorState,
    narrow: bool,
    cx: &Context<ProfilesPage>,
) -> Div {
    let theme = cx.theme();
    let list = kit::column()
        .size_full()
        .gap(px(8.))
        .child(
            kit::button("group-new", t!("profiles.modals.groupsEditor.actions.new"))
                .outline()
                .icon(IconName::Plus)
                .w_full()
                .disabled(seq.doc.session.save.busy())
                .on_click(cx.listener(|this, _, _, cx| this.edit_groups(cx, SequenceEditorState::add_group))),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(render_sequence_list_panel(seq, cx)),
        );
    let frame = div().flex().flex_1().min_h_0().w_full();
    if !narrow {
        return frame
            .child(
                div()
                    .w(px(LIST_WIDTH))
                    .flex_shrink_0()
                    .min_h_0()
                    .pr(px(12.))
                    .border_r_1()
                    .border_color(theme.border)
                    .child(list),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .pl(px(16.))
                    .child(selected(seq, false, cx)),
            );
    }
    if seq.compact_tab == SequenceTab::List {
        return frame.child(list);
    }
    let back = dialogs::focus_ring(kit::row().id("group-back"), cx)
        .flex_shrink_0()
        .self_start()
        .gap(px(4.))
        .h(px(26.))
        .pr(px(8.))
        .rounded(px(style::RADIUS_SM))
        .cursor_pointer()
        .text_size(px(style::TEXT_MD))
        .text_color(theme.muted_foreground)
        .child(kit::material("ArrowBack", 16., theme.muted_foreground))
        .child(t!("profiles.modals.groupsEditor.actions.back"))
        .on_click(cx.listener(|this, _, _, cx| this.edit_groups(cx, |seq| seq.compact_tab = SequenceTab::List)));
    frame.child(
        kit::column()
            .size_full()
            .gap(px(8.))
            .child(back)
            .child(div().flex_1().min_h_0().w_full().child(selected(seq, true, cx))),
    )
}

pub(in crate::ui::profiles::enhancements) fn render_group_row(
    seq: &SequenceEditorState,
    row: Row,
    item: &Value,
    focused: bool,
    cx: &Context<ProfilesPage>,
) -> Div {
    let theme = cx.theme();
    let name = item_name(item).unwrap_or_default().to_owned();
    let own = row.section != Section::Original;
    let deleted = seq.group_deleted(row);
    let selected = seq.group.selected == Some(row);
    let kind = seq
        .change
        .get(&name)
        .filter(|_| !own)
        .and_then(|change| change.set.get("type"))
        .or_else(|| item.get("type"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let badge = if deleted {
        Some((t!("profiles.modals.sequenceEditor.badges.deleted"), theme.danger))
    } else if own {
        Some((t!("profiles.modals.groupsEditor.badges.added"), theme.success))
    } else if seq.change.contains_key(&name) {
        Some((t!("profiles.modals.groupsEditor.badges.edited"), theme.warning))
    } else {
        None
    };
    let id = SharedString::from(format!("group-{}-{}", row.section as usize, row.index));
    let hover = theme.muted.opacity(0.6);
    let label = name.clone();
    let mut card = kit::row()
        .id(id)
        .h(px(46.))
        .px(px(10.))
        .gap(px(8.))
        .rounded(px(style::RADIUS_MD))
        .border_1()
        .border_color(if focused { theme.ring } else { theme.transparent })
        .cursor_pointer()
        .map(|card| {
            if selected {
                card.bg(theme.primary.opacity(if theme.is_dark() { 0.20 } else { 0.10 }))
            } else {
                card.hover(move |style| style.bg(hover))
            }
        })
        .child(
            kit::column()
                .gap(px(1.))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(style::TEXT_MD))
                        .line_height(px(19.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(deleted, |name| name.line_through().text_color(theme.muted_foreground))
                        .truncate()
                        .child(kit::name(name.clone())),
                )
                .child(kit::muted(type_name(kind), cx).line_height(px(16.)).truncate()),
        )
        .children(badge.map(|(text, color)| {
            div()
                .flex_shrink_0()
                .px(px(6.))
                .rounded(px(4.))
                .bg(color.opacity(0.16))
                .text_color(color)
                .text_size(px(style::TEXT_XS))
                .line_height(px(17.))
                .child(text)
        }))
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .on_click(cx.listener(move |this, _, _, cx| this.edit_groups(cx, |seq| seq.open_group(row))));
    if own {
        card = card
            .child(kit::material("DragIndicatorRounded", 16., theme.muted_foreground).cursor(CursorStyle::OpenHand))
            .on_drag(row, move |_, _, _, cx| cx.new(|_| DragPreview(name.clone())))
            .drag_over::<Row>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, source: &Row, _, cx| {
                this.edit_groups(cx, |seq| seq.move_row(*source, row));
            }));
    }
    div().w_full().h(px(48.)).pb(px(2.)).child(card)
}

fn selected(seq: &SequenceEditorState, narrow: bool, cx: &Context<ProfilesPage>) -> Div {
    let form = &seq.group;
    let theme = cx.theme();
    let Some((row, group)) = form.selected.zip(form.current.as_ref()) else {
        return div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(kit::muted(t!("profiles.modals.groupsEditor.notes.empty"), cx));
    };
    let deleted = seq.group_deleted(row);
    let pane = kit::column()
        .size_full()
        .gap(px(12.))
        .child(identity(seq, row, group, narrow, cx));
    if deleted {
        let restore = kit::button("group-restore", t!("shared.actions.undo"))
            .outline()
            .on_click(cx.listener(move |this, _, _, cx| this.edit_groups(cx, |seq| seq.remove_or_restore(row))));
        return pane.child(kit::banner(
            kit::Tone::Warning,
            None,
            t!("profiles.modals.groupsEditor.notes.deleted"),
            Some(restore.into_any_element()),
            cx,
        ));
    }

    let included = match form.included {
        Ok(count) if is_on(group, INCLUDE_ALL) || is_on(group, INCLUDE_NODES) => count,
        _ => 0,
    };
    let mut tabs = dialogs::segments(cx).flex_shrink_0();
    for (tab, id, label) in [
        (
            Tab::Members,
            "group-tab-members",
            format!(
                "{} {}",
                t!("profiles.modals.groupsEditor.tabs.members"),
                form.chosen_count + included
            ),
        ),
        (
            Tab::UsedIn,
            "group-tab-used",
            format!("{} {}", t!("profiles.modals.groupsEditor.tabs.usedIn"), form.used_count),
        ),
        (
            Tab::Options,
            "group-tab-options",
            t!("profiles.modals.groupsEditor.tabs.options").to_string(),
        ),
    ] {
        tabs = tabs.child(
            dialogs::segment(id, form.tab == tab, cx)
                .cursor_pointer()
                .child(div().truncate().child(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_groups(cx, |seq| {
                        seq.group.tab = tab;
                        seq.group.query.clear();
                        seq.refresh_groups();
                    });
                })),
        );
    }
    pane.text_color(theme.foreground).child(tabs).child(match form.tab {
        Tab::Members => members(seq, row, group, narrow, cx),
        Tab::UsedIn => used_in(seq, cx),
        Tab::Options => options(seq, row, group, cx),
    })
}

fn identity(seq: &SequenceEditorState, row: Row, group: &Mapping, narrow: bool, cx: &Context<ProfilesPage>) -> Div {
    let form = &seq.group;
    let own = row.section != Section::Original;
    let busy = seq.doc.session.save.busy();
    let deleted = seq.group_deleted(row);
    let kind = text(group, "type").to_owned();
    let label = |kind: &str| -> SharedString {
        let name = type_name(kind);
        if name.eq_ignore_ascii_case(kind) {
            name
        } else {
            format!("{name} ({kind})").into()
        }
    };

    let (view, family, chosen) = (cx.entity().downgrade(), form.family, kind.clone());
    let picker = Button::new("group-type")
        .small()
        .outline()
        .w_full()
        .dropdown_caret(true)
        .disabled(busy || deleted)
        .label(type_name(&kind))
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
            TYPES.into_iter().fold(menu.min_w(px(300.)), |menu, kind| {
                let available = supports(family, kind);
                let view = view.clone();
                let title = label(kind);
                let note = if available {
                    tr_dynamic(&format!("proxies.components.enums.strategies.{kind}"))
                } else {
                    t!("profiles.modals.groupsEditor.notes.unavailable")
                };
                menu.item(
                    PopupMenuItem::element(move |_, cx| {
                        kit::column()
                            .gap(px(1.))
                            .py(px(4.))
                            .child(div().text_size(px(style::TEXT_MD)).child(title.clone()))
                            .child(kit::muted(note.clone(), cx))
                    })
                    .disabled(!available)
                    .checked(kind == chosen)
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.edit_groups(cx, |seq| seq.edit_selected(|group| set_type(group, kind)));
                        });
                    }),
                )
            })
        });

    let muted = cx.theme().muted_foreground;
    let action = |id: &'static str, icon: &'static str, color, hint: SharedString| {
        kit::icon_button(id, kit::ButtonIcon::Regular(icon, color), hint, cx).disabled(busy)
    };
    let actions = kit::row()
        .gap(px(2.))
        .h(px(24.))
        .flex_shrink_0()
        .when(seq.group_changed(row) && !deleted, |actions| {
            actions.child(
                action(
                    "group-reset",
                    "RestartAltRounded",
                    muted,
                    t!("profiles.modals.groupsEditor.actions.reset"),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_groups(cx, |seq| {
                        let name = seq.group_name(row).to_owned();
                        seq.change.remove(&name);
                        seq.group.show(Some(row));
                        seq.mark_visual_changed();
                    });
                })),
            )
        })
        .when(!deleted, |actions| {
            actions.child(
                action(
                    "group-delete",
                    "DeleteOutlineRounded",
                    cx.theme().danger,
                    t!("shared.actions.delete"),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.edit_groups(cx, |seq| seq.remove_or_restore(row)))),
            )
        });

    let supported = supports(form.family, &kind);
    let note = if supported {
        // The menu explains the types too, where there is room.
        (!narrow && TYPES.contains(&kind.as_str()))
            .then(|| tr_dynamic(&format!("proxies.components.enums.strategies.{kind}")))
    } else if kind == "smart" {
        Some(t!("profiles.modals.groupsEditor.notes.smartFallback"))
    } else {
        Some(t!("profiles.modals.groupsEditor.notes.unavailable"))
    };
    kit::column()
        .flex_shrink_0()
        .gap(px(6.))
        .child(
            kit::row()
                .items_end()
                .gap(px(10.))
                .child(
                    div()
                        .id("group-name")
                        .flex_1()
                        .min_w_0()
                        .child(labeled_block(
                            FIELDS[NAME].label(),
                            Input::new(&form.inputs[NAME])
                                .small()
                                .aria_label(FIELDS[NAME].label())
                                .disabled(!own || busy),
                            cx,
                        ))
                        .when(!own, |name| {
                            name.tooltip(|window, cx| {
                                Tooltip::new(t!("profiles.modals.groupsEditor.notes.nameLocked")).build(window, cx)
                            })
                        }),
                )
                .child(
                    labeled_block(t!("profiles.modals.groupsEditor.fields.type"), picker, cx)
                        .flex_1()
                        .min_w_0(),
                )
                .child(actions),
        )
        .children(problem(seq, NAME, cx))
        .children(note.map(|note| kit::muted(note, cx).when(!supported, |note| note.text_color(cx.theme().warning))))
}

fn problem(seq: &SequenceEditorState, index: usize, cx: &Context<ProfilesPage>) -> Option<Div> {
    let message = seq.group.invalid.get(&index)?;
    Some(kit::muted(message.clone(), cx).text_color(cx.theme().danger))
}

fn field(seq: &SequenceEditorState, index: usize, unit: Option<SharedString>, cx: &Context<ProfilesPage>) -> Div {
    let label = FIELDS[index].label();
    labeled_block(
        label.clone(),
        Input::new(&seq.group.inputs[index])
            .small()
            .aria_label(label)
            .disabled(seq.doc.session.save.busy())
            .when_some(unit, |input, unit| input.suffix(kit::muted(unit, cx))),
        cx,
    )
    .min_w_0()
    .children(problem(seq, index, cx))
}

fn toggle(
    seq: &SequenceEditorState,
    group: &Mapping,
    key: &'static str,
    label: SharedString,
    hint: Option<SharedString>,
    cx: &Context<ProfilesPage>,
) -> Div {
    let on = if key == INCLUDE_ALL {
        includes_all(group)
    } else {
        is_on(group, key)
    };
    kit::row()
        .flex_shrink_0()
        .justify_between()
        .gap(px(12.))
        .child(
            kit::column()
                .gap(px(1.))
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(style::TEXT_MD)).child(label.clone()))
                .children(hint.map(|hint| kit::muted(hint, cx))),
        )
        .child(
            Switch::new(key)
                .small()
                .checked(on)
                .disabled(seq.doc.session.save.busy())
                .accessibility_label(label)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    let checked = *checked;
                    this.edit_groups(cx, |seq| {
                        seq.edit_selected(|group| {
                            if key == INCLUDE_ALL {
                                for part in [INCLUDE_NODES, INCLUDE_PROVIDERS] {
                                    switch(group, part, false);
                                }
                            }
                            switch(group, key, checked);
                        });
                    });
                })),
        )
}

fn members(
    seq: &SequenceEditorState,
    row: Row,
    group: &Mapping,
    narrow: bool,
    cx: &Context<ProfilesPage>,
) -> AnyElement {
    let form = &seq.group;
    let all_nodes = is_on(group, INCLUDE_ALL) || is_on(group, INCLUDE_NODES);
    // Filters choose among nodes that come on their own, not among those ticked below.
    let filters = includes_all(group)
        || names(group, "use").next().is_some()
        || !text(group, "filter").is_empty()
        || !text(group, "exclude-filter").is_empty();
    let count = all_nodes.then(|| match &form.included {
        Ok(count) => kit::muted(
            t!("profiles.modals.groupsEditor.notes.matches")
                .replace("{{count}}", &count.to_string())
                .replace("{{total}}", &form.nodes.len().to_string()),
            cx,
        ),
        Err(FilterError::Invalid { .. }) => {
            kit::muted(t!("shared.validation.invalidRegex"), cx).text_color(cx.theme().warning)
        }
        // The time for a preview is short. Saving allows more, and names the group if that is not enough.
        Err(FilterError::TooSlow { .. }) => div(),
    });
    let movable = form.chosen_only && row.section != Section::Original;
    column_with_list(
        seq,
        kit::column()
            .flex_shrink_0()
            .gap(px(10.))
            .child(toggle(
                seq,
                group,
                INCLUDE_ALL,
                t!("profiles.modals.groupsEditor.fields.includeAll"),
                (!narrow).then(|| t!("profiles.modals.groupsEditor.notes.includeAll")),
                cx,
            ))
            .when(filters, |column| {
                column
                    .child(
                        div()
                            .grid()
                            .grid_cols(2)
                            .gap(px(10.))
                            .child(field(seq, FILTER, None, cx))
                            .child(field(seq, EXCLUDE_FILTER, None, cx)),
                    )
                    .children(count)
            }),
        Some(
            Button::new("group-chosen-only")
                .small()
                .outline()
                .selected(form.chosen_only)
                .label(
                    t!("profiles.modals.groupsEditor.members.chosen")
                        .replace("{{count}}", &form.chosen_count.to_string()),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.edit_groups(cx, |seq| {
                        seq.group.chosen_only = !seq.group.chosen_only;
                        seq.refresh_groups();
                    });
                })),
        ),
        movable,
        cx,
    )
}

fn used_in(seq: &SequenceEditorState, cx: &Context<ProfilesPage>) -> AnyElement {
    let name = text_of_selected(seq);
    column_with_list(
        seq,
        kit::muted(
            t!("profiles.modals.groupsEditor.notes.usedIn").replace("{{name}}", &name),
            cx,
        ),
        None,
        false,
        cx,
    )
}

fn text_of_selected(seq: &SequenceEditorState) -> String {
    seq.group.selected.map_or_default(|row| seq.group_name(row).to_owned())
}

fn column_with_list(
    seq: &SequenceEditorState,
    top: Div,
    extra: Option<Button>,
    movable: bool,
    cx: &Context<ProfilesPage>,
) -> AnyElement {
    let form = &seq.group;
    let theme = cx.theme();
    let count = form.lines.len();
    let list = uniform_list(
        "group-choices",
        count,
        cx.processor(move |this, range: Range<usize>, _, cx| {
            let ActiveView::SequenceEditor(seq) = &this.active_view else {
                return Vec::new();
            };
            range
                .filter_map(|index| Some(line(seq, index, seq.group.lines.get(index)?, movable, cx)))
                .collect()
        }),
    )
    .track_scroll(&form.lines_scroll)
    .size_full();
    let empty = if form.chosen_only && form.query.is_empty() {
        t!("profiles.modals.groupsEditor.notes.noMembers")
    } else {
        t!("shared.statuses.empty")
    };
    // On a low window the list keeps a useful height and the whole tab scrolls instead.
    div()
        .id("group-tab")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .w_full()
        .gap(px(10.))
        .overflow_y_scroll()
        .child(top)
        .child(
            kit::row()
                .flex_shrink_0()
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&form.search)
                            .small()
                            .cleanable(true)
                            .prefix(kit::material("SearchRounded", 16., theme.muted_foreground))
                            .aria_label(t!("shared.placeholders.filter")),
                    ),
                )
                .children(extra),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h(px(LINE * 4.))
                .w_full()
                .rounded(px(style::RADIUS_MD))
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .child(if count == 0 {
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(px(12.))
                        .child(kit::muted(empty, cx))
                        .into_any_element()
                } else {
                    list.into_any_element()
                })
                .vertical_scrollbar(&form.lines_scroll),
        )
        .into_any_element()
}

fn line(seq: &SequenceEditorState, index: usize, line: &Line, movable: bool, cx: &Context<ProfilesPage>) -> Div {
    let theme = cx.theme();
    let frame = kit::row().w_full().h(px(LINE)).pl(px(10.)).pr(px(14.)).gap(px(8.));
    match line {
        Line::Heading { list, chosen, total } => {
            let list = *list;
            let choose = (list == List::Nodes && !seq.group.is_folded(list)).then(|| {
                let all = seq.listed_nodes().all(|choice| choice.chosen);
                let label = if all {
                    t!("shared.actions.clear")
                } else {
                    t!("profiles.modals.groupsEditor.members.selectAll")
                };
                Button::new("group-choose-nodes")
                    .link()
                    .xsmall()
                    .label(label)
                    .disabled(seq.doc.session.save.busy())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_groups(cx, |seq| seq.choose_listed_nodes(!all));
                    }))
            });
            let label = match list {
                List::Groups => t!("profiles.modals.groupsEditor.members.groups"),
                List::Builtin => t!("profiles.modals.groupsEditor.members.builtin"),
                List::Providers => t!("profiles.modals.groupsEditor.fields.provider"),
                List::Nodes => t!("profiles.modals.groupsEditor.members.nodes"),
            };
            let icon = if seq.group.is_folded(list) {
                "ChevronRightRounded"
            } else {
                "ExpandMoreRounded"
            };
            frame
                .pl(px(7.))
                .bg(theme.muted.opacity(0.5))
                .child(
                    dialogs::focus_ring(kit::row().id(("group-fold", index)), cx)
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .gap(px(6.))
                        .cursor_pointer()
                        .text_size(px(style::TEXT_SM))
                        .text_color(theme.muted_foreground)
                        .child(kit::material(icon, 18., theme.muted_foreground))
                        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(label))
                        .child(format!("{chosen} / {total}"))
                        .on_click(cx.listener(move |this, _, _, cx| this.edit_groups(cx, |seq| seq.toggle_fold(list)))),
                )
                .children(choose)
        }
        Line::Loops(note) => frame.child(kit::muted(note.clone(), cx).flex_1().min_w_0().truncate()),
        Line::Choice(choice) => frame
            .child(
                Checkbox::new(("group-choice", index))
                    .small()
                    .flex_1()
                    .min_w_0()
                    .checked(choice.chosen)
                    .disabled(seq.doc.session.save.busy())
                    .accessibility_label(choice.label.clone())
                    .child(div().truncate().child(kit::name(choice.label.clone())))
                    .on_click(cx.listener(move |this, _: &bool, _, cx| {
                        this.edit_groups(cx, |seq| seq.toggle_choice(index));
                    })),
            )
            .child(
                kit::muted(choice.detail.clone(), cx)
                    .flex_shrink_0()
                    .max_w(px(220.))
                    .truncate()
                    .when(choice.kind == ChoiceKind::Missing, |note| {
                        note.text_color(theme.warning)
                    }),
            )
            .when(movable && choice.kind != ChoiceKind::Provider, |frame| {
                frame.children([false, true].map(|down| move_button(seq, index, choice, down, cx)))
            }),
    }
}

fn move_button(
    seq: &SequenceEditorState,
    index: usize,
    choice: &Choice,
    down: bool,
    cx: &Context<ProfilesPage>,
) -> Button {
    let (id, icon, hint) = if down {
        (
            "group-member-down",
            "ArrowDownwardRounded",
            t!("profiles.modals.groupsEditor.actions.moveDown"),
        )
    } else {
        (
            "group-member-up",
            "ArrowUpwardRounded",
            t!("profiles.modals.groupsEditor.actions.moveUp"),
        )
    };
    let name = choice.name.clone();
    let mut members = seq.group.current.iter().flat_map(|group| names(group, "proxies"));
    let end = if down { members.last() } else { members.next() };
    kit::icon_button(
        (id, index),
        kit::ButtonIcon::Compact(icon, cx.theme().muted_foreground),
        hint,
        cx,
    )
    .disabled(end == Some(choice.name.as_str()) || seq.doc.session.save.busy())
    .on_click(cx.listener(move |this, _, _, cx| {
        this.edit_groups(cx, |seq| seq.move_member(&name, down));
    }))
}

fn heading(label: SharedString) -> Div {
    div()
        .text_size(px(style::TEXT_MD))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

fn options(seq: &SequenceEditorState, row: Row, group: &Mapping, cx: &Context<ProfilesPage>) -> AnyElement {
    let pair = || div().grid().grid_cols(2).gap(px(10.));
    let tests = [URL, INTERVAL, TIMEOUT, MAX_FAILED, EXPECTED_STATUS]
        .iter()
        .any(|&index| group.contains_key(FIELDS[index].yaml))
        || group.contains_key(LAZY)
        || !matches!(text(group, "type"), "select" | "relay");
    let test = tests.then(|| {
        kit::column()
            .gap(px(10.))
            .child(heading(t!("profiles.modals.groupsEditor.sections.test")))
            .child(field(seq, URL, None, cx))
            .child(
                pair()
                    .child(field(seq, INTERVAL, Some(t!("shared.units.seconds")), cx))
                    .child(field(seq, TIMEOUT, Some(t!("shared.units.milliseconds")), cx))
                    .child(field(seq, MAX_FAILED, None, cx))
                    .child(field(seq, EXPECTED_STATUS, None, cx)),
            )
            .child(toggle(
                seq,
                group,
                LAZY,
                t!("profiles.modals.groupsEditor.toggles.lazy"),
                None,
                cx,
            ))
    });
    let other = kit::column()
        .gap(px(10.))
        .child(heading(t!("profiles.modals.groupsEditor.sections.other")))
        .when(row.section != Section::Original, |column| {
            column.child(position(row, cx))
        })
        .child(toggle(
            seq,
            group,
            HIDDEN,
            t!("profiles.modals.groupsEditor.toggles.hidden"),
            None,
            cx,
        ))
        .child(toggle(
            seq,
            group,
            DISABLE_UDP,
            t!("profiles.modals.groupsEditor.toggles.disableUdp"),
            None,
            cx,
        ))
        // Without providers, both mean the same as including all nodes.
        .when(!seq.provider_options.is_empty(), |column| {
            column
                .child(toggle(
                    seq,
                    group,
                    INCLUDE_NODES,
                    t!("profiles.modals.groupsEditor.fields.includeAllProxies"),
                    None,
                    cx,
                ))
                .child(toggle(
                    seq,
                    group,
                    INCLUDE_PROVIDERS,
                    t!("profiles.modals.groupsEditor.fields.includeAllProviders"),
                    None,
                    cx,
                ))
        })
        .child(excluded_types(seq, group, cx))
        .child(field(seq, ICON, None, cx))
        .child(
            pair()
                .child(interface(seq, cx))
                .child(field(seq, ROUTING_MARK, None, cx)),
        );
    div()
        .id("group-options")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .child(
            kit::column()
                .gap(px(20.))
                .pr(px(12.))
                .pb(px(4.))
                .children(test)
                .child(other),
        )
        .into_any_element()
}

/// Groups of one's own go before or after those of the profile.
fn position(row: Row, cx: &Context<ProfilesPage>) -> Div {
    let segments = [
        (
            Section::Prepend,
            "group-first",
            t!("profiles.modals.groupsEditor.position.first"),
        ),
        (
            Section::Append,
            "group-last",
            t!("profiles.modals.groupsEditor.position.last"),
        ),
    ]
    .map(|(section, id, label)| {
        dialogs::segment(id, row.section == section, cx)
            .cursor_pointer()
            .child(div().truncate().child(label))
            .on_click(cx.listener(move |this, _, _, cx| {
                if row.section != section {
                    this.edit_groups(cx, |seq| seq.move_row_across(row));
                }
            }))
    });
    labeled_block(
        t!("profiles.modals.groupsEditor.position.label"),
        dialogs::segments(cx).children(segments),
        cx,
    )
}

fn interface(seq: &SequenceEditorState, cx: &Context<ProfilesPage>) -> Div {
    let label = FIELDS[INTERFACE].label();
    let (view, input, interfaces) = (
        cx.entity().downgrade(),
        seq.group.inputs[INTERFACE].clone(),
        seq.interfaces.clone(),
    );
    let choose = Button::new("group-interface-menu")
        .ghost()
        .xsmall()
        .dropdown_caret(true)
        .accessibility_label(label.clone())
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            interfaces
                .iter()
                .fold(menu.scrollable(true).max_h(px(240.)), |menu, name| {
                    let (view, input, name) = (view.clone(), input.clone(), name.clone());
                    menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, window, cx| {
                        input.update(cx, |input, cx| input.set_value(name.clone(), window, cx));
                        let _ = view.update(cx, |this, cx| {
                            this.edit_groups(cx, |seq| seq.edit_group_field(INTERFACE, &name));
                        });
                    }))
                })
        });
    labeled_block(
        label.clone(),
        Input::new(&seq.group.inputs[INTERFACE])
            .small()
            .aria_label(label)
            .disabled(seq.doc.session.save.busy())
            .suffix(choose),
        cx,
    )
    .min_w_0()
}

fn excluded_types(seq: &SequenceEditorState, group: &Mapping, cx: &Context<ProfilesPage>) -> Div {
    let excluded: Vec<String> = text(group, "exclude-type")
        .split('|')
        .filter(|kind| !kind.is_empty())
        .map(str::to_owned)
        .collect();
    let toggle = |seq: &mut SequenceEditorState, kind: &str| {
        seq.edit_selected(|group| {
            let mut kinds: Vec<&str> = text(group, "exclude-type")
                .split('|')
                .filter(|kind| !kind.is_empty())
                .collect();
            let count = kinds.len();
            kinds.retain(|excluded| !excluded.eq_ignore_ascii_case(kind));
            if kinds.len() == count {
                kinds.push(kind);
            }
            let kinds = kinds.join("|");
            set(group, "exclude-type", (!kinds.is_empty()).then(|| kinds.into()));
        });
    };
    let view = cx.entity().downgrade();
    let chosen = excluded.clone();
    let label = t!("profiles.modals.groupsEditor.fields.excludeType");
    let add = Button::new("group-exclude-type")
        .xsmall()
        .outline()
        .icon(IconName::Plus)
        .accessibility_label(label.clone())
        .disabled(seq.doc.session.save.busy())
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
            EXCLUDE_TYPES
                .into_iter()
                .fold(menu.scrollable(true).max_h(px(260.)), |menu, kind| {
                    let view = view.clone();
                    menu.item(
                        PopupMenuItem::new(kind)
                            .checked(chosen.iter().any(|chosen| chosen.eq_ignore_ascii_case(kind)))
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.edit_groups(cx, |seq| toggle(seq, kind));
                                });
                            }),
                    )
                })
        });
    let chips = excluded.into_iter().enumerate().map(|(index, kind)| {
        Button::new(("group-excluded", index))
            .xsmall()
            .outline()
            .selected(true)
            .icon(IconName::Close)
            .label(kind.clone())
            .on_click(cx.listener(move |this, _, _, cx| this.edit_groups(cx, |seq| toggle(seq, &kind))))
    });
    labeled_block(label, kit::row().flex_wrap().gap(px(6.)).children(chips).child(add), cx)
}
