//! Fake menu elements for the menu and chord tests.
use super::MenuElement;

/// A menu tree of fake elements: (role, title, parent index).
#[derive(Clone)]
pub struct Fake {
    pub index: usize,
    pub nodes: std::rc::Rc<Vec<(&'static str, &'static str, Option<usize>)>>,
    /// (node index, AXMenuItemCmdChar, AXMenuItemCmdModifiers).
    pub keys: std::rc::Rc<Vec<(usize, &'static str, i64)>>,
}
impl Fake {
    pub fn new(index: usize, nodes: std::rc::Rc<Vec<(&'static str, &'static str, Option<usize>)>>) -> Self {
        Fake { index, nodes, keys: Default::default() }
    }
}
impl PartialEq for Fake {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}
impl MenuElement for Fake {
    fn role(&self) -> String {
        self.nodes[self.index].0.into()
    }
    fn title(&self) -> String {
        self.nodes[self.index].1.into()
    }
    fn identifier(&self) -> String {
        String::new()
    }
    fn parent(&self) -> Option<Self> {
        self.nodes[self.index].2.map(|index| Fake { index, ..self.clone() })
    }
    fn children(&self) -> Vec<Self> {
        (0..self.nodes.len()).filter(|i| self.nodes[*i].2 == Some(self.index)).map(|index| Fake { index, ..self.clone() }).collect()
    }
    fn shortcut(&self) -> (String, i64) {
        self.keys.iter().find(|(index, _, _)| *index == self.index).map_or((String::new(), 0), |(_, key, modifiers)| (key.to_string(), *modifiers))
    }
}
/// A menu bar: Apple (Log Out ⇧⌘Q, About), the application menu (Quit ⌘Q, Services >
/// Search ⇧⌘L), File (New ⌘N).
pub fn menu_bar() -> Fake {
    let nodes = std::rc::Rc::new(vec![
        ("AXMenuBar", "", None),
        ("AXMenuBarItem", "Apple", Some(0)),
        ("AXMenu", "", Some(1)),
        ("AXMenuItem", "Log Out", Some(2)),
        ("AXMenuItem", "About This Mac", Some(2)),
        ("AXMenuBarItem", "TextEdit", Some(0)),
        ("AXMenu", "", Some(5)),
        ("AXMenuItem", "Quit TextEdit", Some(6)),
        ("AXMenuItem", "Services", Some(6)),
        ("AXMenu", "", Some(8)),
        ("AXMenuItem", "Search With Google", Some(9)),
        ("AXMenuBarItem", "File", Some(0)),
        ("AXMenu", "", Some(11)),
        ("AXMenuItem", "New", Some(12)),
    ]);
    Fake { index: 0, nodes, keys: std::rc::Rc::new(vec![(3, "Q", 1), (7, "Q", 0), (10, "L", 1), (13, "N", 0)]) }
}

/// A menu bar whose Apple menu holds 600 items, every read taking `.1` ms (20: a slow app).
#[derive(Clone, PartialEq)]
pub struct Slow(pub usize, pub u64);
impl MenuElement for Slow {
    fn role(&self) -> String {
        std::thread::sleep(std::time::Duration::from_millis(self.1));
        match self.0 {
            0 => "AXMenuBar",
            1 | 2 => "AXMenuBarItem",
            3 => "AXMenu",
            _ => "AXMenuItem",
        }
        .into()
    }
    fn title(&self) -> String {
        std::thread::sleep(std::time::Duration::from_millis(self.1));
        format!("item {}", self.0)
    }
    fn identifier(&self) -> String {
        String::new()
    }
    fn parent(&self) -> Option<Self> {
        None
    }
    fn children(&self) -> Vec<Self> {
        std::thread::sleep(std::time::Duration::from_millis(self.1));
        match self.0 {
            0 => vec![Slow(1, self.1), Slow(2, self.1)],
            1 | 2 => vec![Slow(3, self.1)],
            3 => (100..700).map(|i| Slow(i, self.1)).collect(),
            _ => Vec::new(),
        }
    }
    fn shortcut(&self) -> (String, i64) {
        std::thread::sleep(std::time::Duration::from_millis(self.1));
        ("K".into(), 0)
    }
    /// One batched read, as a real element does it.
    fn title_and_shortcut(&self) -> (String, (String, i64)) {
        std::thread::sleep(std::time::Duration::from_millis(self.1));
        (format!("item {}", self.0), ("K".into(), 0))
    }
}
