use std::collections::HashSet;
use std::io;

use proptest::prelude::*;

use super::*;

/// One step of a random session with the model.
#[derive(Debug, Clone)]
enum Op {
    /// Load the `dir`-th known folder with these children (`None`: fail).
    Load(usize, Option<Vec<(u8, bool)>>),
    Expand(usize),
    Collapse(usize),
    CollapseAll,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => (any::<usize>(), prop::option::weighted(0.9, prop::collection::vec((0u8..6, any::<bool>()), 0..6)))
            .prop_map(|(dir, children)| Op::Load(dir, children)),
        2 => any::<usize>().prop_map(Op::Expand),
        1 => any::<usize>().prop_map(Op::Collapse),
        1 => Just(Op::CollapseAll),
    ]
}

/// The folders in the tree, in path order, so an index picks one.
fn dirs(model: &FileTreeModel) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = model
        .index
        .iter()
        .filter(|(_, id)| model.get(**id).is_some_and(|slot| slot.entry.is_dir))
        .map(|(path, _)| path.clone())
        .collect();
    dirs.sort();
    dirs
}

fn apply(model: &mut FileTreeModel, op: Op) {
    let dirs = dirs(model);
    let pick = |ix: usize| dirs[ix % dirs.len()].clone();
    match op {
        Op::Load(ix, children) => {
            let dir = pick(ix);
            let result = children
                .map(|children| {
                    let mut seen = HashSet::new();
                    let mut entries: Vec<Entry> = children
                        .into_iter()
                        .filter(|(name, _)| seen.insert(*name))
                        .map(|(name, is_dir)| Entry {
                            path: dir.join(format!("n{name}")),
                            name: format!("n{name}"),
                            is_dir,
                            ignored: false,
                            modified: None,
                        })
                        .collect();
                    sort_entries(&mut entries);
                    entries
                })
                .ok_or_else(|| io::Error::other("unreadable"));
            model.start_load(&dir);
            let before = model.nodes();
            if !model.finish_load(dir, result) {
                assert_eq!(model.nodes(), before, "an unchanged load changes nothing");
            }
        }
        Op::Expand(ix) => {
            model.expand(pick(ix));
        }
        Op::Collapse(ix) => model.collapse(&pick(ix)),
        Op::CollapseAll => model.collapse_all(),
    }
}

fn check_invariants(model: &FileTreeModel) {
    // Every indexed path names a live node with that path.
    for (path, id) in &model.index {
        let slot = model.get(*id).expect("indexed node is live");
        assert_eq!(&slot.entry.path, path);
    }
    // Every live node is reachable from the root, once, through live
    // children whose parent link points back.
    let mut seen = HashSet::new();
    let mut stack = vec![model.root];
    while let Some(id) = stack.pop() {
        assert!(seen.insert(id), "{id:?} reached twice");
        let slot = model.get(id).expect("reachable node is live");
        assert_eq!(model.index.get(&slot.entry.path), Some(&id));
        for &child in slot.children.iter().flatten() {
            let child_slot = model.get(child).expect("child is live");
            assert_eq!(child_slot.parent, Some(id));
            stack.push(child);
        }
    }
    let live = model.slots.iter().filter(|slot| slot.is_some()).count();
    assert_eq!(seen.len(), live, "every live node is reachable");
    assert_eq!(model.index.len(), live);
    // Freed slots are empty and listed once.
    let free: HashSet<NodeId> = model.free.iter().copied().collect();
    assert_eq!(free.len(), model.free.len());
    for id in free {
        assert!(model.get(id).is_none(), "{id:?} is free but live");
    }
    assert_eq!(live + model.free.len(), model.slots.len());
}

proptest! {
    #[test]
    fn random_sessions_keep_the_arena_consistent(ops in prop::collection::vec(op(), 0..60)) {
        let mut model = FileTreeModel::new(PathBuf::from("/root"));
        for op in ops {
            apply(&mut model, op);
            check_invariants(&model);
        }
    }
}

#[test]
fn a_reloaded_folder_keeps_surviving_nodes() {
    let root = PathBuf::from("/root");
    let entry = |name: &str, is_dir| Entry {
        path: root.join(name),
        name: name.into(),
        is_dir,
        ignored: false,
        modified: None,
    };
    let mut model = FileTreeModel::new(root.clone());
    model.start_load(&root);
    model.finish_load(root.clone(), Ok(vec![entry("a", true), entry("b", false)]));
    let a = model.id(&root.join("a")).expect("a is in the tree");
    model.start_load(&root);
    model.finish_load(root.clone(), Ok(vec![entry("a", true), entry("c", false)]));
    assert_eq!(model.id(&root.join("a")), Some(a));
    assert_eq!(model.id(&root.join("b")), None);
    // A name that turns from file to folder is a new node.
    model.start_load(&root);
    model.finish_load(root.clone(), Ok(vec![entry("a", true), entry("c", true)]));
    assert!(
        model
            .entry(model.id(&root.join("c")).expect("c"))
            .is_some_and(|e| e.is_dir)
    );
    check_invariants(&model);
}

#[test]
fn a_load_says_whether_the_tree_changed() {
    let root = PathBuf::from("/root");
    let entry = |name: &str, is_dir| Entry {
        path: root.join(name),
        name: name.into(),
        is_dir,
        ignored: false,
        modified: None,
    };
    let mut model = FileTreeModel::new(root.clone());
    let load = |model: &mut FileTreeModel, result: io::Result<Vec<Entry>>| {
        model.start_load(&root);
        model.finish_load(root.clone(), result)
    };
    let listing = || Ok(vec![entry("a", true), entry("b", false)]);
    assert!(load(&mut model, listing()), "a first load");
    assert!(!load(&mut model, listing()), "the same listing again");
    // An unchanged reload still ends the load, so the next one can start.
    assert!(model.start_load(&root));
    assert!(load(&mut model, Ok(vec![entry("a", true)])), "one fewer");
    assert!(
        load(&mut model, Ok(vec![entry("a", false)])),
        "a changed kind"
    );
    assert!(
        load(&mut model, Err(io::Error::other("gone"))),
        "a failed read"
    );
    assert!(load(&mut model, listing()), "listed again after a failure");
}
