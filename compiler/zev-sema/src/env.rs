use std::collections::{HashMap, HashSet};

use crate::types::{FnSig, Type};

#[derive(Debug, Clone)]
pub struct VarInfo {
    pub ty: Type,
    pub is_mut: bool,
    pub is_param: bool,
    pub moved: bool,
    pub moved_places: HashSet<String>,
    pub region_origins: Vec<String>,
    pub borrow_source: Option<String>,
    pub scope_depth: usize,
}

#[derive(Debug, Clone)]
pub struct StructInfo {
    pub has_region_param: bool,
    pub generics: Vec<String>,
    pub fields: HashMap<String, Type>,
}

#[derive(Debug, Clone)]
pub struct EnumInfo {
    pub generics: Vec<String>,
    pub variants: HashMap<String, Vec<Type>>,
    pub variant_order: Vec<String>,
}

pub type ActiveBorrowsMap = HashMap<(String, usize), Vec<(String, usize, bool)>>;

pub struct Env {
    pub functions: HashMap<String, FnSig>,
    pub module_functions: HashMap<(String, String), (FnSig, bool)>,
    pub methods: HashMap<(String, String), FnSig>,
    pub consts: HashMap<String, Type>,
    pub type_aliases: HashMap<String, Type>,
    pub structs: HashMap<String, StructInfo>,
    pub enums: HashMap<String, EnumInfo>,
    pub imported_modules: HashSet<String>,
    scopes: Vec<HashMap<String, VarInfo>>,
    pub active_regions: Vec<(String, usize)>,
    pub active_borrows: ActiveBorrowsMap,
}

impl Env {
    pub fn new() -> Self {
        let mut structs = HashMap::new();
        for builtin in ["Arena", "AllocError", "CastError", "DeviceError"] {
            structs.insert(
                builtin.to_string(),
                StructInfo {
                    has_region_param: false,
                    generics: Vec::new(),
                    fields: HashMap::new(),
                },
            );
        }
        Self {
            functions: HashMap::new(),
            module_functions: HashMap::new(),
            methods: HashMap::new(),
            consts: HashMap::new(),
            type_aliases: HashMap::new(),
            structs,
            enums: HashMap::new(),
            imported_modules: HashSet::new(),
            scopes: vec![HashMap::new()],
            active_regions: Vec::new(),
            active_borrows: HashMap::new(),
        }
    }

    pub fn scope_depth(&self) -> usize {
        self.scopes.len()
    }

    pub fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    pub fn pop_scope(&mut self) {
        let depth = self.scopes.len();
        self.scopes.pop();
        for list in self.active_borrows.values_mut() {
            list.retain(|(_, d, _)| *d < depth);
        }
        self.active_borrows.retain(|_, list| !list.is_empty());
    }

    pub fn add_borrow(
        &mut self,
        owner: String,
        owner_depth: usize,
        borrower: String,
        borrower_depth: usize,
        is_mut: bool,
    ) {
        self.active_borrows
            .entry((owner, owner_depth))
            .or_default()
            .push((borrower, borrower_depth, is_mut));
    }

    pub fn release_borrower(&mut self, borrower: &str) {
        for list in self.active_borrows.values_mut() {
            list.retain(|(b, _, _)| b != borrower);
        }
        self.active_borrows.retain(|_, list| !list.is_empty());
    }

    pub fn active_borrower(&self, owner: &str) -> Option<&str> {
        let owner_depth = self.lookup_var(owner)?.scope_depth;
        self.active_borrows
            .get(&(owner.to_string(), owner_depth))
            .and_then(|v| v.first().map(|(b, _, _)| b.as_str()))
    }

    pub fn active_mut_borrower(&self, owner: &str) -> Option<&str> {
        let owner_depth = self.lookup_var(owner)?.scope_depth;
        self.active_borrows
            .get(&(owner.to_string(), owner_depth))
            .and_then(|v| v.iter().find(|(_, _, m)| *m).map(|(b, _, _)| b.as_str()))
    }

    pub fn define_var(&mut self, name: String, info: VarInfo) {
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name, info);
        }
    }

    pub fn lookup_var(&self, name: &str) -> Option<&VarInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Some(v);
            }
        }
        None
    }

    pub fn lookup_var_mut(&mut self, name: &str) -> Option<&mut VarInfo> {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(v) = scope.get_mut(name) {
                return Some(v);
            }
        }
        None
    }

    pub fn is_region_active(&self, name: &str) -> bool {
        self.active_regions.iter().any(|(r, _)| r == name)
    }

    pub fn region_depth(&self, name: &str) -> Option<usize> {
        self.active_regions
            .iter()
            .rev()
            .find(|(r, _)| r == name)
            .map(|(_, d)| *d)
    }

    pub fn snapshot_moved(&self) -> Vec<HashMap<String, (bool, HashSet<String>)>> {
        self.scopes
            .iter()
            .map(|s| {
                s.iter()
                    .map(|(k, v)| (k.clone(), (v.moved, v.moved_places.clone())))
                    .collect()
            })
            .collect()
    }

    pub fn restore_moved(&mut self, snap: &[HashMap<String, (bool, HashSet<String>)>]) {
        for (scope, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            for (k, v) in scope.iter_mut() {
                if let Some((m, mp)) = saved.get(k) {
                    v.moved = *m;
                    v.moved_places = mp.clone();
                }
            }
        }
    }

    pub fn merge_moved_from(&mut self, other: &[HashMap<String, (bool, HashSet<String>)>]) {
        for (scope, saved) in self.scopes.iter_mut().zip(other.iter()) {
            for (k, v) in scope.iter_mut() {
                if let Some((m, mp)) = saved.get(k) {
                    if *m {
                        v.moved = true;
                    }
                    v.moved_places.extend(mp.iter().cloned());
                }
            }
        }
    }
}

impl Default for Env {
    fn default() -> Self {
        Self::new()
    }
}
