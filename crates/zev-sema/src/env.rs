use std::collections::{HashMap, HashSet};

use crate::types::{FnSig, Type};

#[derive(Debug, Clone)]
pub struct VarInfo {
    pub ty: Type,
    pub is_mut: bool,
    pub moved: bool,
    pub region_origin: Option<String>,
    pub scope_depth: usize,
}

#[derive(Debug, Clone)]
pub struct StructInfo {
    pub has_region_param: bool,
    pub fields: HashMap<String, Type>,
}

pub struct Env {
    pub functions: HashMap<String, FnSig>,
    pub methods: HashMap<(String, String), FnSig>,
    pub consts: HashMap<String, Type>,
    pub type_aliases: HashMap<String, Type>,
    pub structs: HashMap<String, StructInfo>,
    pub enums: HashSet<String>,
    pub imported_modules: HashSet<String>,
    scopes: Vec<HashMap<String, VarInfo>>,
    pub active_regions: Vec<(String, usize)>,
}

impl Env {
    pub fn new() -> Self {
        Self {
            functions: HashMap::new(),
            methods: HashMap::new(),
            consts: HashMap::new(),
            type_aliases: HashMap::new(),
            structs: HashMap::new(),
            enums: HashSet::new(),
            imported_modules: HashSet::new(),
            scopes: vec![HashMap::new()],
            active_regions: Vec::new(),
        }
    }

    pub fn scope_depth(&self) -> usize {
        self.scopes.len()
    }

    pub fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    pub fn pop_scope(&mut self) {
        self.scopes.pop();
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
            .find(|(r, _)| r == name)
            .map(|(_, d)| *d)
    }

    pub fn snapshot_moved(&self) -> Vec<HashMap<String, bool>> {
        self.scopes
            .iter()
            .map(|s| s.iter().map(|(k, v)| (k.clone(), v.moved)).collect())
            .collect()
    }

    pub fn restore_moved(&mut self, snap: &[HashMap<String, bool>]) {
        for (scope, saved) in self.scopes.iter_mut().zip(snap.iter()) {
            for (k, v) in scope.iter_mut() {
                if let Some(&m) = saved.get(k) {
                    v.moved = m;
                }
            }
        }
    }

    pub fn merge_moved_from(&mut self, other: &[HashMap<String, bool>]) {
        for (scope, saved) in self.scopes.iter_mut().zip(other.iter()) {
            for (k, v) in scope.iter_mut() {
                if saved.get(k).copied().unwrap_or(false) {
                    v.moved = true;
                }
            }
        }
    }
}
