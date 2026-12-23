use super::{Designer, geometry::roots, lookup, model::Node};
use crate::i18n::tr;
use egui::{Event, Key, Ui};
use serde_json::{Value, json};

pub(super) struct Clipboard {
    revision: String,
    ids: Vec<u64>,
}

#[derive(Clone, Copy)]
enum Command {
    Group,
    Ungroup,
    Wrap,
    Duplicate,
    Copy,
    Paste,
    Delete,
}

impl Command {
    const ALL: [Self; 7] = [Self::Group, Self::Ungroup, Self::Wrap, Self::Duplicate, Self::Copy, Self::Paste, Self::Delete];

    fn label(self) -> &'static str {
        match self {
            Self::Group => "Group",
            Self::Ungroup => "Ungroup",
            Self::Wrap => "Wrap",
            Self::Duplicate => "Duplicate",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::Delete => "Delete",
        }
    }

    fn shortcut(self) -> &'static str {
        match self {
            Self::Group => "Group contiguous sibling layers (Ctrl/Cmd G)",
            Self::Ungroup => "Remove a safe wrapper (Ctrl/Cmd Shift G)",
            Self::Wrap => "Wrap selected layers in a container (Ctrl/Cmd Alt G)",
            Self::Duplicate => "Duplicate selected layers (Ctrl/Cmd D)",
            Self::Copy => "Copy selected layers (Ctrl/Cmd C)",
            Self::Paste => "Paste copied layers at the selected destination (Ctrl/Cmd V)",
            Self::Delete => "Delete selected layers (Delete)",
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Ungroup => "ungroup",
            Self::Wrap => "wrap",
            Self::Duplicate => "duplicate",
            Self::Copy => "copy",
            Self::Paste => "paste",
            Self::Delete => "delete",
        }
    }
}

impl Designer {
    fn can_selection_command(&self, command: Command, nodes: &[Node], ids: &[u64]) -> bool {
        let selected: Vec<&Node> = ids.iter().filter_map(|id| lookup(nodes, *id)).collect();
        let Some(first) = selected.first() else { return false };
        let same_source = selected.iter().all(|node| node.source == first.source);
        let source_parent = |node: &Node| if self.react.unified { node.source_parent } else { node.parent };
        if matches!(command, Command::Group | Command::Wrap) {
            if !same_source
                || !selected.iter().all(|node| source_parent(node) == source_parent(first) && node.can_group)
                || (!self.react.unified && first.parent.is_none())
                || (self.react.unified && !first.sibling_target())
            {
                return false;
            }
            if matches!(command, Command::Group) && selected.len() < 2 {
                return false;
            }
            let siblings: Vec<&Node> =
                nodes.iter().filter(|node| source_parent(node) == source_parent(first) && node.source == first.source).collect();
            let positions: Vec<usize> = siblings.iter().enumerate().filter(|(_, node)| ids.contains(&node.id)).map(|(index, _)| index).collect();
            return positions.windows(2).all(|pair| pair[1] == pair[0] + 1);
        }
        let all = |check: fn(&Node) -> bool| same_source && selected.iter().all(|node| check(node));
        match command {
            Command::Group | Command::Wrap => false,
            Command::Ungroup => all(|node| node.can_ungroup),
            Command::Duplicate => all(|node| node.can_duplicate) && selected.iter().all(|node| source_parent(node) == source_parent(first)),
            Command::Copy => all(|node| node.can_copy),
            Command::Paste => self.paste_destination(nodes, ids).is_some(),
            Command::Delete => all(|node| node.can_delete),
        }
    }

    fn paste_destination<'a>(&self, nodes: &'a [Node], ids: &[u64]) -> Option<(&'a Node, &'static str)> {
        let clip = self.clipboard.as_ref().filter(|clip| clip.revision == self.revision)?;
        if !clip.ids.iter().all(|id| lookup(nodes, *id).is_some()) {
            return None;
        }
        if clip.ids == ids {
            let target = lookup(nodes, *clip.ids.last()?)?;
            if target.sibling_target() {
                return Some((target, "after"));
            }
        }
        if ids.len() != 1 {
            return None;
        }
        let target = lookup(nodes, ids[0])?;
        let position = self
            .insert_position
            .filter(|position| if *position == "inside" { target.container() } else { target.sibling_target() })
            .or_else(|| {
                if target.container() {
                    Some("inside")
                } else if target.sibling_target() {
                    Some("after")
                } else {
                    None
                }
            })?;
        Some((target, position))
    }

    fn selection_command(&mut self, command: Command, nodes: &[Node]) -> Option<Value> {
        let ids = roots(nodes, &self.selection);
        if !self.can_selection_command(command, nodes, &ids) {
            return None;
        }
        match command {
            Command::Copy => {
                self.clipboard = Some(Clipboard { revision: self.revision.clone(), ids });
                self.notice = Some("Selection copied. Select a destination and paste.");
                None
            }
            Command::Paste => {
                let (target, position) = self.paste_destination(nodes, &ids)?;
                let clip = self.clipboard.as_ref()?;
                Some(json!({"kind":"paste","id":clip.ids.first()?,"ids":clip.ids,"target":target.id,"position":position}))
            }
            _ => {
                let primary = self.selected.filter(|id| ids.contains(id)).or_else(|| ids.first().copied())?;
                Some(json!({"kind":command.kind(),"id":primary,"ids":ids}))
            }
        }
    }

    pub(super) fn selection_toolbar(&mut self, ui: &mut Ui, nodes: &[Node], editable: bool) -> Option<Value> {
        let mut action = None;
        let ids = roots(nodes, &self.selection);
        ui.horizontal(|ui| {
            if self.dev_mode {
                self.developer_header(ui);
            } else {
                self.design_header(ui);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let menu = crate::icons::button(ui, crate::icons::Icon::Dots, 26.0, false, tr("Layer actions"));
                egui::Popup::menu(&menu).width(180.0).show(|ui| {
                    ui.set_min_width(182.0);
                    for command in Command::ALL {
                        use egui::Modifiers as M;
                        let (mods, key) = match command {
                            Command::Group => (M::COMMAND, Key::G),
                            Command::Ungroup => (M::COMMAND | M::SHIFT, Key::G),
                            Command::Wrap => (M::COMMAND | M::ALT, Key::G),
                            Command::Duplicate => (M::COMMAND, Key::D),
                            Command::Copy => (M::COMMAND, Key::C),
                            Command::Paste => (M::COMMAND, Key::V),
                            Command::Delete => (M::NONE, Key::Delete),
                        };
                        let hint = ui.ctx().format_shortcut(&egui::KeyboardShortcut::new(mods, key));
                        if matches!(command, Command::Duplicate | Command::Delete) {
                            ui.separator();
                        }
                        let enabled = editable && self.can_selection_command(command, nodes, &ids);
                        if ui
                            .add_enabled(enabled, egui::Button::new(tr(command.label())).shortcut_text(hint))
                            .on_hover_text(tr(command.shortcut()))
                            .clicked()
                        {
                            action = self.selection_command(command, nodes);
                            ui.close();
                        }
                    }
                });
                if self.selection.len() > 1 && ui.available_width() >= 68.0 {
                    ui.small(format!("{} {}", self.selection.len(), tr("selected")));
                }
            });
        });
        action
    }

    pub(super) fn selection_keyboard(&mut self, ui: &mut Ui, nodes: &[Node]) -> Option<Value> {
        let command = ui.input(|i| {
            if i.modifiers.command && i.key_pressed(Key::G) {
                return Some(if i.modifiers.shift {
                    Command::Ungroup
                } else if i.modifiers.alt {
                    Command::Wrap
                } else {
                    Command::Group
                });
            }
            if i.modifiers.command && i.key_pressed(Key::D) {
                return Some(Command::Duplicate);
            }
            if i.events.iter().any(|event| matches!(event, Event::Copy)) || (i.modifiers.command && i.key_pressed(Key::C)) {
                return Some(Command::Copy);
            }
            if i.events.iter().any(|event| matches!(event, Event::Paste(_))) || (i.modifiers.command && i.key_pressed(Key::V)) {
                return Some(Command::Paste);
            }
            if i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace) {
                return Some(Command::Delete);
            }
            None
        })?;
        self.selection_command(command, nodes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn multiple_layers_copy_and_paste_after_selection_and_revision_guard() {
        let data = json!({"repository":true,"revision":"a","nodes":[
            {"id":1,"tag":"div","source":"src/App.tsx","canInsert":true},
            {"id":2,"tag":"div","parent":1,"source":"src/App.tsx","canCopy":true,"canGroup":true,"canPlaceSibling":true},
            {"id":3,"tag":"div","parent":1,"source":"src/App.tsx","canCopy":true,"canGroup":true,"canPlaceSibling":true},
            {"id":4,"tag":"div","parent":1,"source":"src/App.tsx","canGroup":true,"canInsert":true}
        ]});
        let nodes = Node::parse(&data);
        let mut designer = Designer { revision: "a".into(), ..Default::default() };
        designer.select(&nodes, Some(2));
        designer.select_with(&nodes, Some(3), true);
        assert!(designer.can_selection_command(Command::Group, &nodes, &[2, 3]));
        assert!(!designer.can_selection_command(Command::Group, &nodes, &[2, 4]));
        assert_eq!(designer.selection_command(Command::Group, &nodes).unwrap()["ids"], json!([2, 3]));
        assert!(designer.selection_command(Command::Copy, &nodes).is_none());
        let paste = designer.selection_command(Command::Paste, &nodes).unwrap();
        assert_eq!(paste["target"], 3);
        assert_eq!(paste["position"], "after");
        designer.select(&nodes, Some(4));
        let paste = designer.selection_command(Command::Paste, &nodes).unwrap();
        assert_eq!(paste["ids"], json!([2, 3]));
        assert_eq!(paste["position"], "inside");
        designer.revision = "b".into();
        assert!(designer.selection_command(Command::Paste, &nodes).is_none());
    }

    #[test]
    fn unified_top_level_layers_can_be_grouped_and_pasted() {
        let data = json!({"react":true,"unified":true,"revision":"a","nodes":[
            {"id":2,"tag":"div","sourceParent":1,"source":"src/pages/Board.tsx","canCopy":true,"canGroup":true,"canPlaceSibling":true},
            {"id":3,"tag":"div","sourceParent":1,"source":"src/pages/Board.tsx","canCopy":true,"canGroup":true,"canPlaceSibling":true},
            {"id":4,"tag":"div","sourceParent":7,"source":"src/pages/Board.tsx","canGroup":true,"canInsert":true}
        ]});
        let nodes = Node::parse(&data);
        let mut designer = Designer { revision: "a".into(), react: super::super::model::ReactData::parse(&data), ..Default::default() };
        designer.select(&nodes, Some(2));
        designer.select_with(&nodes, Some(3), true);
        assert!(designer.can_selection_command(Command::Group, &nodes, &[2, 3]));
        assert!(!designer.can_selection_command(Command::Group, &nodes, &[2, 4]));
        assert_eq!(designer.selection_command(Command::Group, &nodes).unwrap()["ids"], json!([2, 3]));
        designer.selection_command(Command::Copy, &nodes);
        designer.select(&nodes, Some(4));
        let paste = designer.selection_command(Command::Paste, &nodes).unwrap();
        assert_eq!(paste["ids"], json!([2, 3]));
        assert_eq!(paste["target"], 4);
        assert_eq!(paste["position"], "inside");
    }
}
